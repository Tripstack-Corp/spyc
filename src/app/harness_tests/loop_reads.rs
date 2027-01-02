//! What the loop leaves to a worker: it reads neither the disk nor another
//! process for a delete's question, to look for agents in shell tabs, to offer
//! the wiring of one it found or for a debounced autosave, so none of them
//! holds up a key.

use std::path::Path;
use std::time::{Duration, Instant};

use super::*;
use crate::app::graveyard_ops::{GraveyardOp, GraveyardOutcome, run_graveyard_op};
use crate::reads_here::reads_of;
use crate::state::picks::walks_of;

fn in_a_folder(body: impl FnOnce(&mut App, &Path)) {
    let tmp = super::jar_start::short_dir();
    let root = std::fs::canonicalize(tmp.path()).unwrap();
    let dir = root.join("here");
    std::fs::create_dir(&dir).unwrap();
    crate::state::with_state_root(&root.join("state"), || {
        let mut app = App::test_app_in_jars(dir.clone(), &tmp);
        body(&mut app, &dir);
    });
}

/// What the question up says.
fn says(app: &App) -> String {
    match &app.state.mode {
        Mode::Prompting(asked) => asked.prefix.clone(),
        Mode::Normal => String::new(),
    }
}

#[test]
fn asking_to_remove_a_folder_reads_nothing_on_the_loop() {
    in_a_folder(|app, dir| {
        std::fs::create_dir(dir.join("deep")).unwrap();
        std::fs::write(dir.join("deep/a.txt"), "").unwrap();
        app.state.refresh_listing();
        let reads = reads_of(|| {
            app.apply(&Action::RemovePrompt(None)).unwrap();
        });
        assert!(matches!(app.state.mode, Mode::Prompting(_)), "it asks");
        assert_eq!(reads, 0, "read on the loop");
    });
}

/// `y` before the count is in, once a new file has taken the cursor's row: what
/// goes is all that was asked about and counted, and the count says nothing late.
#[test]
fn what_is_removed_is_what_was_counted() {
    in_a_folder(|app, dir| {
        let both = ["deep", "deeper"].map(|name| dir.join(name));
        for folder in &both {
            std::fs::create_dir(folder).unwrap();
            app.state.cur_mut().picks.insert(folder);
        }
        app.state.refresh_listing();
        let mut asked = app.apply(&Action::RemovePrompt(None)).unwrap();
        let Some(Effect::Graveyard(GraveyardOp::Count { ask, paths })) = asked.pop() else {
            panic!("nothing counts them");
        };
        assert!(paths.len() == 2 && both.iter().all(|folder| paths.contains(folder)));
        std::fs::write(dir.join("a.txt"), "").unwrap();
        app.state.refresh_listing();
        app.state.cur_mut().cursor.index = 0;
        let removed = app.handle_remove_confirm_key(key('y'));
        assert!(
            matches!(&removed[..], [Effect::Graveyard(GraveyardOp::Archive { paths: gone })]
                if *gone == *paths),
            "{removed:?}"
        );
        let said = app.flash_text().map(str::to_owned);
        app.file_graveyard_outcome(run_graveyard_op(GraveyardOp::Count { ask, paths }));
        assert!(!app.apply_graveyard_outcomes(), "a frame for nothing");
        assert!(matches!(app.state.mode, Mode::Normal), "it asks again");
        assert_eq!(app.flash_text().map(str::to_owned), said);
    });
}

/// `Rn` typed in one burst on a small folder, whose count is in before the
/// loop takes the `n`: the question is the one `R` raised, whatever it says by
/// then, so what was typed ahead still answers it. Red at 82976c9e77: the pass
/// takes the count's text for a new question and holds it until drawn, so the
/// `n` is lost and a later `y` deletes what was refused.
#[test]
fn a_count_that_lands_leaves_the_question_to_what_was_typed_ahead() {
    in_a_folder(|app, dir| {
        std::fs::create_dir(dir.join("deep")).unwrap();
        app.state.refresh_listing();
        app.runtime.inputs_handled = 1;
        let mut asked = app.apply(&Action::RemovePrompt(None)).unwrap();
        let Some(Effect::Graveyard(count)) = asked.pop() else {
            panic!("nothing counts it");
        };
        // The loop's next pass, as `drain_landed_work` and
        // `settle_before_recv` take it.
        let before = app.question_up();
        app.file_graveyard_outcome(run_graveyard_op(count));
        assert!(app.apply_graveyard_outcomes(), "premise: the count is said");
        app.hold_raised_question(before.as_ref());
        app.runtime.inputs_handled = 2;
        app.handle_key(key('n')).unwrap();
        assert!(matches!(app.state.mode, Mode::Normal), "the n was lost");
        assert_eq!(app.state.pending_delete_preview, None);
    });
}

/// `n` ends the count, which may have 50,000 files to go: here it had yet to
/// look at the first (#2704).
#[test]
fn a_count_stops_when_its_question_closes() {
    in_a_folder(|app, dir| {
        let deep = dir.join("deep");
        std::fs::create_dir(&deep).unwrap();
        app.state.refresh_listing();
        for closes in ['n', 'y', '\u{1b}'] {
            let held = crate::app::state::removal::held::hold(&deep);
            let mut asked = app.apply(&Action::RemovePrompt(None)).unwrap();
            let Some(Effect::Graveyard(count)) = asked.pop() else {
                panic!("nothing counts it");
            };
            app.spawn_graveyard_op(count);
            app.handle_key(match closes {
                '\u{1b}' => KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
                answer => key(answer),
            })
            .unwrap();
            app.apply_graveyard_outcomes();
            drop(held);
            let results = &mut app.runtime.graveyard.results;
            results.wait_for_one();
            let whole = |(_, outcome): &(_, GraveyardOutcome)| matches!(outcome, GraveyardOutcome::Counted { removal, .. } if removal.is_some());
            assert!(!results.any(whole), "it went on after {closes:?}");
            app.apply_graveyard_outcomes();
        }
    });
}

/// `R` and `n` over and over on a folder whose disk doesn't answer: a count
/// stops only once the disk does, so each would leave a thread. The question
/// asked last is still told, once the disk answers.
#[test]
fn a_disk_that_never_answers_holds_one_count() {
    in_a_folder(|app, dir| {
        let dead = dir.join("dead");
        std::fs::create_dir(&dead).unwrap();
        std::fs::write(dead.join("a"), "").unwrap();
        app.state.refresh_listing();
        let held = crate::app::state::removal::held::hold(&dead);
        let ask = |app: &mut App| {
            let mut asked = app.apply(&Action::RemovePrompt(None)).unwrap();
            let Some(Effect::Graveyard(count)) = asked.pop() else {
                panic!("nothing counts it");
            };
            app.spawn_graveyard_op(count);
        };
        let before = app.runtime.cooking.count();
        for _ in 0..40 {
            ask(app);
            app.handle_key(key('n')).unwrap();
        }
        ask(app);
        let out = app.runtime.cooking.count() - before;
        assert_eq!(out, 1, "counts that wait on the disk");
        drop(held);
        let mut patience = crate::patience::Patience::new("the count of the question up");
        while !says(app).contains("1 file(s)") {
            patience.tick(|| says(app));
            app.apply_graveyard_outcomes();
            std::thread::sleep(Duration::from_millis(5));
        }
    });
}

/// A disk that doesn't answer keeps no other disk's files from being counted.
/// A count that stopped on a panic gives up its place, and a question it was
/// for says that its files aren't counted.
#[test]
fn a_question_about_another_disk_is_counted_while_one_does_not_answer() {
    in_a_folder(|app, dir| {
        let folders = ["dead", "here"].map(|name| dir.join(name));
        for folder in &folders {
            std::fs::create_dir(folder).unwrap();
        }
        let held = crate::app::state::removal::held::hold(&folders[0]);
        app.state.refresh_listing();
        // As if each were a mount.
        for (disk, entry) in (1..).zip(&mut app.state.cur_mut().listing.entries) {
            entry.disk = Some(disk);
        }
        let ask = |app: &mut App, row: usize| {
            app.state.cur_mut().cursor.index = row;
            let mut asked = app.apply(&Action::RemovePrompt(None)).unwrap();
            let Some(Effect::Graveyard(count)) = asked.pop() else {
                panic!("nothing counts it");
            };
            app.spawn_graveyard_op(count);
        };
        ask(app, 0);
        app.handle_key(key('n')).unwrap();
        ask(app, 1);
        let mut patience = crate::patience::Patience::new("the count on the disk that answers");
        while !says(app).contains("0 file(s)") {
            patience.tick(|| says(app));
            app.apply_graveyard_outcomes();
            std::thread::sleep(Duration::from_millis(5));
        }
        app.handle_key(key('n')).unwrap();
        ask(app, 0);
        let up = app.state.removal_up().unwrap();
        app.file_graveyard_outcome(GraveyardOutcome::Counted {
            ask: up,
            removal: None,
        });
        assert!(app.apply_graveyard_outcomes());
        assert!(says(app).contains("its files not counted"), "{}", says(app));
        drop(held);
    });
}

/// `R` again on the same folder, the first question never answered: the same
/// words, but another question, which a pass of the loop raised here and no
/// frame has shown.
#[test]
fn another_delete_in_the_same_words_is_another_question() {
    in_a_folder(|app, dir| {
        std::fs::create_dir(dir.join("deep")).unwrap();
        app.state.refresh_listing();
        app.runtime.inputs_handled = 1;
        app.apply(&Action::RemovePrompt(None)).unwrap();
        let before = app.question_up();
        app.apply(&Action::RemovePrompt(None)).unwrap();
        app.hold_raised_question(before.as_ref());
        app.handle_key(key('y')).unwrap();
        assert!(
            matches!(app.state.mode, Mode::Prompting(_)),
            "a key typed before it was drawn answered it"
        );
    });
}

#[test]
fn a_look_for_an_agent_reads_nothing_on_the_loop() {
    in_a_folder(|app, dir| {
        // A loop to wake: without one, looks are taken where they are due.
        let (wake, _woken) = std::sync::mpsc::channel();
        app.runtime.pane_wake_tx = Some(wake);
        assert!(app.open_landed_tab_in("sh -ic 'tail -f /dev/null; :'", dir));
        let mut patience = crate::patience::Patience::new("the shell's job in front");
        let front = |app: &App| {
            let tabs = app.runtime.project().pane_tabs.as_ref().unwrap();
            let pane = tabs.active();
            (pane.process_id(), pane.foreground_pgrp())
        };
        while !matches!(front(app), (Some(shell), Some(job)) if shell != job) {
            patience.tick(|| format!("{:?}", front(app)));
            std::thread::sleep(Duration::from_millis(10));
        }
        let due = app.view.started_at;
        let tabs = app.runtime.project_mut().pane_tabs.as_mut().unwrap();
        tabs.active_info_mut().fg_check_due = Some(due);
        let reads = reads_of(|| {
            app.settle_shell_agents(due, &mut RunCtx::for_test());
        });
        let tabs = app.runtime.project().pane_tabs.as_ref().unwrap();
        assert_eq!(tabs.active_info().fg_checked_at, Some(due), "it looks");
        assert_eq!(reads, 0, "read on the loop");
    });
}

/// Whether an agent just found in a shell tab is wired, or is to be asked
/// about, is in files (#2704).
#[test]
fn an_agent_found_in_a_shell_tab_is_asked_about_with_no_read_on_the_loop() {
    use crate::state::sessions::AgentKind;
    in_a_folder(|app, dir| {
        crate::wiring::with_env(super::shell_agents::wiring_env(dir), || {
            let (wake, woken) = std::sync::mpsc::channel();
            assert!(app.open_landed_tab_in("sh", dir));
            app.runtime.pane_wake_tx = Some(wake);
            app.view.mcp_running = true;
            let found = crate::pane::RunningAgent {
                kind: AgentKind::Claude,
                pid: 1,
                started_epoch_secs: 1,
                backgrounded: false,
                on_shared_daemon: false,
            };
            let reads = reads_of(|| {
                let change = crate::app::shell_agents::Change::Started(found);
                app.apply_shell_agent_change(0, change);
            });
            assert_eq!(reads, 0, "read on the loop");
            let mut patience = crate::patience::Patience::new("the question about the agent");
            while !app.apply_wiring_outcomes() {
                patience.tick(|| says(app));
                std::thread::sleep(Duration::from_millis(5));
            }
            // Others wake it too.
            let wakes = |woke| matches!(woke, crate::app::Message::Wake(Wake::Wiring));
            assert!(woken.iter().any(wakes), "the loop sleeps on");
            let asks = |app: &App| match &app.state.mode {
                Mode::Prompting(asked) => match asked.kind {
                    PromptKind::HookConsent { agent } => Some(agent),
                    _ => None,
                },
                Mode::Normal => None,
            };
            assert_eq!(asks(app), Some(AgentKind::Claude));
        });
    });
}

/// The agent strip says whether the hooks of an agent just found are in place.
/// A look that asks nothing, the user having answered, has it drawn all the
/// same.
#[test]
fn hooks_found_in_place_by_a_look_are_drawn() {
    use crate::state::sessions::AgentKind;
    in_a_folder(|app, dir| {
        let env = super::shell_agents::wiring_env(dir);
        crate::wiring::with_env(env.clone(), || {
            for wired in [true, false] {
                crate::state::wiring_consent::set(AgentKind::Agy, Some(wired));
                crate::wiring::install(AgentKind::Agy, &env).expect("agy is wired here");
                app.runtime.pane_wake_tx = None;
                assert!(app.open_landed_tab_in("sh", dir));
                let (wake, woken) = std::sync::mpsc::channel();
                app.runtime.pane_wake_tx = Some(wake);
                let found = crate::pane::RunningAgent {
                    kind: AgentKind::Agy,
                    pid: 1,
                    started_epoch_secs: 1,
                    backgrounded: false,
                    on_shared_daemon: false,
                };
                let tabs = app.runtime.project_mut().pane_tabs.as_ref().unwrap();
                let newest = tabs.tabs().len() - 1;
                app.apply_shell_agent_change(
                    newest,
                    crate::app::shell_agents::Change::Started(found),
                );
                let wakes = |woke| matches!(woke, crate::app::Message::Wake(Wake::Wiring));
                assert!(woken.iter().any(wakes), "the look lands");
                let draws = app.apply_wiring_outcomes();
                let tabs = app.runtime.project_mut().pane_tabs.as_ref().unwrap();
                let info = &tabs.tabs()[newest].info;
                assert_eq!(info.status_hooks_at_spawn, wired, "premise");
                assert_eq!(draws, wired, "drawn when it changed, and only then");
            }
        });
    });
}

/// The agent a look was of has ended, and another runs in its tab by the time
/// it lands: what it read is not of that one.
#[test]
fn a_look_says_nothing_of_the_agent_started_since() {
    use crate::state::sessions::AgentKind;
    in_a_folder(|app, dir| {
        let env = super::shell_agents::wiring_env(dir);
        crate::wiring::with_env(env.clone(), || {
            crate::state::wiring_consent::set(AgentKind::Agy, Some(true));
            crate::wiring::install(AgentKind::Agy, &env).expect("agy is wired here");
            assert!(app.open_landed_tab_in("sh", dir));
            let (wake, woken) = std::sync::mpsc::channel();
            app.runtime.pane_wake_tx = Some(wake);
            let agent = |pid| crate::pane::RunningAgent {
                kind: AgentKind::Agy,
                pid,
                started_epoch_secs: 1,
                backgrounded: false,
                on_shared_daemon: false,
            };
            app.apply_shell_agent_change(0, crate::app::shell_agents::Change::Started(agent(1)));
            let wakes = |woke| matches!(woke, crate::app::Message::Wake(Wake::Wiring));
            assert!(woken.iter().any(wakes), "the look lands");
            let tabs = app.runtime.project_mut().pane_tabs.as_mut().unwrap();
            tabs.tabs_mut()[0].info.running = Some(agent(2));
            assert!(!app.apply_wiring_outcomes(), "a frame for nothing");
            let tabs = app.runtime.project_mut().pane_tabs.as_ref().unwrap();
            assert!(!tabs.tabs()[0].info.status_hooks_at_spawn);
        });
    });
}

#[test]
fn an_autosave_reads_nothing_on_the_loop() {
    in_a_folder(|app, dir| {
        let claude = dir.join("claude");
        std::fs::create_dir_all(claude.join("sessions")).unwrap();
        app.state.active_project_mut().pane.agent_hud.claude_home = Some(claude);
        assert!(app.open_landed_tab_in("cat", dir));
        assert!(app.open_landed_tab_in("cat", dir));
        let tabs = app.runtime.project_mut().pane_tabs.as_mut().unwrap();
        // A claude no hook has named, whose conversation is looked for; the
        // other tab is a shell's, saved where its shell is.
        tabs.tabs_mut()[0].info.command = "claude".into();
        let at: Instant = app.view.started_at;
        let mut ctx = RunCtx::for_test();
        let reads = reads_of(|| {
            app.settle_autosave(at, &mut ctx);
            app.settle_autosave(at + Duration::from_secs(3), &mut ctx);
        });
        assert_eq!(app.runtime.autosaves.awaited(), 1, "it saves");
        assert_eq!(reads, 0, "read on the loop");
        app.finish_autosave();
    });
}

/// A start's mark that stays as another session's file names the tab has each
/// autosave look in those files: how many there are is nothing to the loop.
#[test]
fn an_autosave_reads_no_other_session_on_the_loop() {
    let reads_beside = |others: u64| {
        let mut reads = 0;
        in_a_folder(|app, dir| {
            assert!(app.open_landed_tab_in("cat", dir));
            app.state.session_id = Some(1);
            let sessions = crate::state::sessions::sessions_dir().unwrap();
            let tokens = sessions.with_file_name("jar-tokens");
            app.runtime.jar_place.as_mut().unwrap().tokens = tokens.clone();
            crate::state::private::make_dir(&sessions).unwrap();
            crate::state::private::make_dir(&tokens).unwrap();
            for id in 2..2 + others {
                let other = sessions.join(format!("{id}.json"));
                crate::state::private::write(&other, br#"{"pane_id":"old"}"#).unwrap();
            }
            let tab = app.runtime.project().pane_tabs.as_ref().unwrap();
            let tab = tab.active_info().id.clone();
            let marks = || {
                let files = crate::state::private::list(&tokens).unwrap().into_iter();
                files
                    .filter(|f| f.name.to_string_lossy().ends_with(".starting"))
                    .count()
            };
            crate::pane::jar::start_mark::before_3_1::mark_outside_a_jar(
                &tab,
                vec!["old".into()],
                None,
            );
            let marked = marks();
            assert!(marked > 0, "premise");
            let at: Instant = app.view.started_at;
            let mut ctx = RunCtx::for_test();
            reads = reads_of(|| {
                app.settle_autosave(at, &mut ctx);
                app.settle_autosave(at + Duration::from_secs(3), &mut ctx);
                app.finish_autosave();
            });
            assert!(crate::state::sessions::session_exists(1), "it saves");
            assert_eq!(marks(), marked, "premise: the mark stays");
        });
        reads
    };
    assert_eq!(reads_beside(6), reads_beside(1));
}

/// A column may hold 100,000 picks, and every pass asks whether the session
/// changed: neither that nor a save's draft goes through them on the loop.
#[test]
fn neither_a_pass_nor_an_autosave_goes_through_the_picks_on_the_loop() {
    in_a_folder(|app, dir| {
        let picks = ["b", "a", "c"].map(|name| dir.join(name));
        for pick in &picks {
            app.state.cur_mut().picks.insert(pick);
        }
        assert!(app.open_landed_tab_in("cat", dir));
        app.state.session_id = Some(1);
        let at: Instant = app.view.started_at;
        let mut ctx = RunCtx::for_test();
        let walks = walks_of(|| {
            app.settle_autosave(at, &mut ctx);
            app.settle_autosave(at + Duration::from_secs(3), &mut ctx);
        });
        assert_eq!(app.runtime.autosaves.awaited(), 1, "it saves");
        // One more, that the save in flight doesn't have and the next one does.
        app.state.cur_mut().picks.insert(&dir.join("d"));
        app.finish_autosave();
        let saved = || {
            let saved = crate::state::sessions::load_manifests().remove(0);
            let picks = saved.projects[0].left_column.clone().unwrap().picks;
            let names = picks.iter().filter_map(|pick| pick.file_name()?.to_str());
            names.collect::<String>()
        };
        assert_eq!(saved(), "abc");
        app.settle_autosave(at + Duration::from_secs(10), &mut ctx);
        app.settle_autosave(at + Duration::from_secs(13), &mut ctx);
        app.finish_autosave();
        assert_eq!(saved(), "abcd");
        assert_eq!(walks, 0, "went through them on the loop");
    });
}
