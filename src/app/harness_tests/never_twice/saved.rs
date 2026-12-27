//! A tab's save says what it knew of its program (#1869, #1792): that it
//! runs, was told to end, or ended, or that a start was in flight, the jar
//! fields naming what that start replaces and the start's own jar not yet
//! confirmed. A restore of a save taken mid-restart takes the restart's
//! program back and never starts a copy beside it; one taken before a new
//! tab's jar welcomed spyc starts nothing unchecked; and a tab from a file
//! written before spyc saved this saves as this spyc's record once started.

use super::*;
use crate::app::pane_tabs::TabSlot;
use crate::state::sessions::SavedTab;

/// The active tab as a session saves it.
pub(super) fn saved_now(app: &mut App) -> SavedTab {
    let tabs = tabs(app);
    let i = tabs.active_index();
    let mut claims = std::collections::HashMap::default();
    crate::app::session::claimed_saved_tab(&tabs.tabs()[i], &mut claims, None)
}

/// #2680: a tab taken back from its jar keeps the conversation its save
/// names, one spyc can't resume by the tab's command too (claude hasn't
/// written it yet, codex was started with a prompt), so a save taken before
/// its agent reports again names it as well.
#[test]
fn a_tab_taken_back_keeps_the_conversation_its_save_names() {
    const SID: &str = "11111111-1111-4111-8111-111111111111";
    for (agent, args) in [("claude", ""), ("codex", " 'fix it'")] {
        let dir = short_dir();
        crate::state::with_state_root(dir.path(), || {
            let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
            let bin = dir.path().join("bin");
            std::fs::create_dir_all(&bin).unwrap();
            let body = format!(
                "echo $$ >> '{}'\nexec cat\n",
                dir.path().join("pid").display()
            );
            let program = super::super::jar_start::script(&bin, agent, &body);
            let command = format!("{}{args}", program.display());
            let (first, socket) = tab_noting_its_pid(&mut app, dir.path(), &command);
            let info = tabs(&mut app).active_info_mut();
            if agent == "codex" {
                info.codex_home = Some(dir.path().to_path_buf());
                info.codex_session_id = Some(SID.into());
            } else {
                info.live_session_id = Some(SID.into());
            }
            let mut saved = app.build_manifest();
            assert_eq!(
                saved.projects[0].tabs[0].agent_session_id.as_deref(),
                Some(SID),
                "premise: {agent}'s save names it"
            );
            left_by_a_gone_spyc(&mut saved);
            crate::state::sessions::save_session(&saved).unwrap();
            crash_away(&mut app, &socket);

            app.restore_session(&saved);
            land(&mut app);
            assert!(tabs(&mut app).active().adopted(), "premise: {agent}: back");
            let again = saved_now(&mut app).agent_session_id;
            assert_eq!(again.as_deref(), Some(SID), "{agent}'s was lost");
            assert_eq!(starts(dir.path()), [first], "{agent} started again");
            end(&mut app);
        });
    }
}

/// Restore `saved` as a new tab: what it shows once it has started a copy
/// past the `before` started already, or settled.
pub(super) fn restored(app: &mut App, dir: &Path, saved: &SavedTab, before: usize) -> String {
    assert!(app.spawn_pane_tab(
        &saved.command,
        dir,
        TabSlot::Append,
        None,
        Some(saved),
        None
    ));
    eventually("the restore to start or settle", || {
        started_or_settled(app, dir, before)
    });
    held_text(app).replace('\n', "")
}

/// Whether the active tab's start has started a copy past the `before`
/// started already, or settled: landed on a program that noted its start, or
/// on a stand-in that shows why it runs none.
pub(super) fn started_or_settled(app: &mut App, dir: &Path, before: usize) -> bool {
    app.apply_pane_starts();
    app.drain_pane_output();
    let all = starts(dir);
    let noted = |pid| i32::try_from(pid).is_ok_and(|pid| all.contains(&pid));
    let tab = tabs(app).active();
    let (starting, runs) = (tab.starting(), tab.process_id().is_some_and(noted));
    all.len() > before || (!starting && (runs || has_its_text(app)))
}

/// The pids of `all` that run.
fn running(all: &[i32]) -> Vec<i32> {
    all.iter().copied().filter(|p| runs(*p)).collect()
}

/// Notes the copies started in `dir`, and those of them running, whenever
/// more run at once than `most` holds.
fn note_running(dir: &Path, most: &mut (Vec<i32>, Vec<i32>)) {
    let all = starts(dir);
    let now = running(&all);
    if now.len() > most.1.len() {
        *most = (all, now);
    }
}

/// An autosave taken while a tab restarts, the restart then landing, and spyc
/// ending as a crash leaves it: the restore takes the restart's program back,
/// starting nothing, and `^a R` on it never has two copies running at once.
#[test]
fn a_restore_of_a_save_taken_mid_restart_runs_one_copy() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let (first, _) = marked_tab(&mut app, dir.path());
        let _ends = Ends(vec![first]);
        app.restart_active_tab();
        assert!(restart_asked(&app), "premise: ^a R asks");
        app.handle_key(key('y')).unwrap();
        assert!(tabs(&mut app).active().starting(), "premise: mid-restart");
        let mid = saved_now(&mut app);
        eventually("the restart to land", || {
            app.apply_pane_starts();
            starts(dir.path()).len() > 1 && !tabs(&mut app).active().starting()
        });
        let second = starts(dir.path())[1];
        let _second = Ends(vec![second]);
        let socket = tabs(&mut app).active().jar_socket().unwrap().to_path_buf();
        crash_away(&mut app, &socket);
        assert!(
            runs(second),
            "premise: the restart's program runs on in its jar"
        );
        let shown = restored(&mut app, dir.path(), &mid, 2);
        assert_eq!(
            starts(dir.path()).len(),
            2,
            "the restore started a copy: {shown}"
        );
        app.state.flash = None;
        app.restart_active_tab();
        if restart_asked(&app) {
            app.handle_key(key('y')).unwrap();
        }
        let mut most = (Vec::new(), Vec::new());
        eventually("the restart to start or say why it didn't", || {
            note_running(dir.path(), &mut most);
            app.apply_pane_starts();
            starts(dir.path()).len() > 2
                || format!(
                    "{}{}",
                    held_text(&mut app),
                    app.flash_text().unwrap_or_default()
                )
                .replace('\n', "")
                .contains("nothing was started")
        });
        for _ in 0..20 {
            std::thread::sleep(Duration::from_millis(100));
            app.apply_pane_starts();
            note_running(dir.path(), &mut most);
        }
        let _started = Ends(starts(dir.path()));
        let (started, running) = most;
        assert!(
            running.len() <= 1,
            "two copies at once: started {started:?}, running {running:?}; the restore \
             showed {shown}"
        );
    });
}

/// A save taken while a new tab's jar has started its program but not yet
/// welcomed spyc, then a crash: the restore doesn't start the tab unchecked,
/// since the program that jar started may run on.
#[test]
fn a_save_taken_before_a_new_jars_welcome_restores_checked() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let began = dir.path().join("began");
        let jar = crate::app::harness_tests::jar_start::script(
            dir.path(),
            "unwelcoming-jar",
            &format!(
                "echo $$ >> '{began}'\n{program} &\nexec tail -f /dev/null\n",
                began = began.display(),
                program = hup_ignoring(dir.path()),
            ),
        );
        let jars = || -> Vec<i32> {
            std::fs::read_to_string(&began)
                .unwrap_or_default()
                .lines()
                .filter_map(|l| l.trim().parse().ok())
                .collect()
        };
        let mut app = jar_app(dir.path(), jar, Duration::from_secs(3));
        assert!(app.open_pane_tab_in("sh -c 'exec cat'", dir.path()));
        eventually("the jar and its program began", || {
            !jars().is_empty() && !starts(dir.path()).is_empty()
        });
        let _jars = Ends(jars());
        let first = starts(dir.path())[0];
        let _ends = Ends(vec![first]);
        assert!(
            tabs(&mut app).active().starting(),
            "premise: no welcome yet"
        );
        let saved = saved_now(&mut app);
        // A crash: the tab goes with spyc, the jar dies, its program runs on.
        std::mem::forget(app.runtime.project_mut().pane_tabs.take());
        let pid = rustix::process::Pid::from_raw(jars()[0]).unwrap();
        rustix::process::kill_process(pid, rustix::process::Signal::KILL).unwrap();
        assert!(alive(first), "premise: the program outlived its jar");
        let shown = restored(&mut app, dir.path(), &saved, 1);
        let all = starts(dir.path());
        let _started = Ends(all.clone());
        let _later_jars = Ends(jars());
        assert_eq!(all, vec![first], "the restore started unchecked: {shown}");
        assert!(shown.contains("nothing was started"), "{shown}");
    });
}

/// A tab from a file written before spyc saved what its tabs ran restores
/// and starts, and once it runs, saves as this spyc's record, so its next
/// restore is checked.
#[test]
fn a_tab_saved_before_jars_saves_as_this_spycs_record() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let older: SavedTab = serde_json::from_value(serde_json::json!({
            "command": marking(dir.path()),
            "label": "sh",
            "cwd": dir.path(),
            "pane_id": "saved-before-jars",
        }))
        .unwrap();
        assert!(app.spawn_pane_tab(
            &older.command,
            dir.path(),
            TabSlot::Append,
            None,
            Some(&older),
            None,
        ));
        land(&mut app);
        eventually("the restored tab started", || starts(dir.path()).len() == 1);
        let _ends = Ends(starts(dir.path()));
        let json = serde_json::to_value(saved_now(&mut app)).unwrap();
        assert!(
            json.get("program_state")
                .is_some_and(|s| s != "written_before"),
            "{json}"
        );
    });
}

/// A save taken while a new tab's jar has started its program and not yet
/// welcomed spyc, then spyc killed before the welcome, the jar and its
/// program running on: the restore starts nothing, and `^a R` on the
/// restored tab refuses, starting no copy beside the program.
#[test]
fn a_restart_of_a_tab_restored_from_a_save_before_its_welcome_refuses() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let began = dir.path().join("began");
        let jar = crate::app::harness_tests::jar_start::script(
            dir.path(),
            "unwelcoming-jar",
            &format!(
                "echo $$ >> '{began}'\n{program} &\nexec tail -f /dev/null\n",
                began = began.display(),
                program = hup_ignoring(dir.path()),
            ),
        );
        let jars = || -> Vec<i32> {
            std::fs::read_to_string(&began)
                .unwrap_or_default()
                .lines()
                .filter_map(|l| l.trim().parse().ok())
                .collect()
        };
        let mut app = jar_app(dir.path(), jar, Duration::from_secs(3));
        assert!(app.open_pane_tab_in("sh -c 'exec cat'", dir.path()));
        eventually("the jar and its program to begin", || {
            !jars().is_empty() && !starts(dir.path()).is_empty()
        });
        let _jars = Ends(jars());
        let first = starts(dir.path())[0];
        let _ends = Ends(vec![first]);
        assert!(
            tabs(&mut app).active().starting(),
            "premise: no welcome yet"
        );
        let id = tabs(&mut app).active_info().id.clone();
        let asked = app.runtime.jar_place.as_ref().unwrap().socket(&id);
        let saved = saved_now(&mut app);
        // spyc killed: the tab goes with it; the jar and its program run on.
        std::mem::forget(app.runtime.project_mut().pane_tabs.take());
        let shown = restored(&mut app, dir.path(), &saved, 1);
        assert_eq!(
            starts(dir.path()),
            vec![first],
            "premise: the restore started nothing: {shown}"
        );
        app.state.flash = None;
        app.restart_active_tab();
        if restart_asked(&app) {
            app.handle_key(key('y')).unwrap();
        }
        let mut most = (Vec::new(), Vec::new());
        eventually("the restart to start or say why it didn't", || {
            note_running(dir.path(), &mut most);
            app.apply_pane_starts();
            starts(dir.path()).len() > 1
                || format!(
                    "{}{}",
                    held_text(&mut app),
                    app.flash_text().unwrap_or_default()
                )
                .replace('\n', "")
                .contains("nothing was started")
        });
        for _ in 0..20 {
            std::thread::sleep(Duration::from_millis(100));
            app.apply_pane_starts();
            note_running(dir.path(), &mut most);
        }
        let _started = Ends(starts(dir.path()));
        let _later_jars = Ends(jars());
        let (started, running) = most;
        assert!(
            running.len() <= 1 && starts(dir.path()).len() == 1,
            "two copies at once: started {started:?}, running {running:?}; the restore \
             showed {shown}"
        );
        assert_eq!(
            saved.jar_socket.as_deref(),
            Some(asked.as_path()),
            "the save names not the jar the start in flight asked for"
        );
        let said = format!(
            "{}{}",
            held_text(&mut app),
            app.flash_text().unwrap_or_default()
        )
        .replace('\n', "");
        assert!(
            said.contains("restart: nothing was started;")
                && said.contains(&asked.display().to_string())
                && said.contains("^a x"),
            "the refusal names neither the jar the start asked for ({}) nor the way out: {said}",
            asked.display()
        );
    });
}

/// A landing from a tab's start before a crash never lands on the tab a
/// restore puts in its place under the same id (#1792, the storm's run 14
/// of this test's neighbour above). A test's crash forgets its tabs, but
/// their starts run on in the same spyc: here the earlier start's landing,
/// its jar killed, is held until the restore's start is in flight, itself
/// held before it does anything, and lands first. The restored tab still
/// says what its own start found.
#[test]
fn a_landing_from_before_a_crash_never_lands_on_the_restored_tab() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let began = dir.path().join("began");
        let jar = crate::app::harness_tests::jar_start::script(
            dir.path(),
            "unwelcoming-jar",
            &format!(
                "echo $$ >> '{began}'\n{program} &\nexec tail -f /dev/null\n",
                began = began.display(),
                program = hup_ignoring(dir.path()),
            ),
        );
        let jars = || -> Vec<i32> {
            std::fs::read_to_string(&began)
                .unwrap_or_default()
                .lines()
                .filter_map(|l| l.trim().parse().ok())
                .collect()
        };
        let mut app = jar_app(dir.path(), jar, Duration::from_secs(3));
        assert!(app.open_pane_tab_in("sh -c 'exec cat'", dir.path()));
        eventually("the jar and its program began", || {
            !jars().is_empty() && !starts(dir.path()).is_empty()
        });
        let _jars = Ends(jars());
        let first = starts(dir.path())[0];
        let _ends = Ends(vec![first]);
        assert!(
            tabs(&mut app).active().starting(),
            "premise: no welcome yet"
        );
        let saved = saved_now(&mut app);
        // A crash: the tab goes with spyc, the jar dies, its program runs on.
        std::mem::forget(app.runtime.project_mut().pane_tabs.take());
        let pid = rustix::process::Pid::from_raw(jars()[0]).unwrap();
        rustix::process::kill_process(pid, rustix::process::Signal::KILL).unwrap();
        assert!(alive(first), "premise: the program outlived its jar");
        // The earlier start's landing, kept for the next drain.
        let mut patience = crate::patience::Patience::new("the earlier start's landing");
        while !app.runtime.pane_starts.wait(Duration::from_millis(50)) {
            patience.tick(|| "nothing has landed".to_string());
        }
        // The restore's start, held before it does anything.
        let (go, held) = std::sync::mpsc::channel::<()>();
        let hold = move || {
            let _ = held.recv();
        };
        crate::app::pane_starts::BEFORE_LAUNCH
            .lock()
            .unwrap()
            .push((saved.pane_id.clone(), Box::new(hold)));
        assert!(app.spawn_pane_tab(
            &saved.command,
            dir.path(),
            TabSlot::Append,
            None,
            Some(&saved),
            None
        ));
        assert!(
            tabs(&mut app).active().starting(),
            "premise: the restore's start is in flight"
        );
        app.apply_pane_starts();
        drop(go);
        eventually("the restored tab to say what was found", || {
            app.apply_pane_starts();
            let shown = held_text(&mut app).replace('\n', "");
            starts(dir.path()).len() > 1
                || shown.contains("nothing was started")
                || shown.contains("starts it again")
        });
        let shown = held_text(&mut app).replace('\n', "");
        let all = starts(dir.path());
        let _started = Ends(all.clone());
        let _later_jars = Ends(jars());
        assert_eq!(all, vec![first], "the restore started unchecked: {shown}");
        assert!(shown.contains("nothing was started"), "{shown}");
    });
}

/// A save taken mid-start names no program once that start has gone ahead: a
/// restore of it, the program before and its jar gone, starts nothing
/// unchecked, since what the start began may run on (#1869).
#[test]
fn a_mid_start_save_naming_no_program_restores_checked() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let (first, socket) = marked_tab(&mut app, dir.path());
        let _ends = Ends(vec![first]);
        let jar: i32 = jar_says(&socket, "pid").unwrap().parse().unwrap();
        let mut saved = saved_now(&mut app);
        saved.program_state = crate::state::sessions::SavedProgramState::Starting;
        assert!(
            saved.jar_program.take().is_some(),
            "premise: a save names a program that runs"
        );
        crash_away(&mut app, &socket);
        killed(&socket, rustix::process::Pid::from_raw(jar).unwrap());
        let _ = rustix::process::kill_process(
            rustix::process::Pid::from_raw(first).unwrap(),
            rustix::process::Signal::KILL,
        );
        eventually("the program and its jar to have gone", || {
            !runs(first) && !runs(jar) && crate::pane::jar::held(Some(&socket), None).is_none()
        });
        let shown = restored(&mut app, dir.path(), &saved, 1);
        let _started = Ends(starts(dir.path()));
        assert_eq!(
            starts(dir.path()),
            vec![first],
            "a restore of a mid-start save that names nothing started a copy: {shown}"
        );
        assert!(shown.contains("nothing was started"), "{shown}");
    });
}
