//! #2680: codex and zot tabs whose conversation spyc never learned start
//! fresh by every way in, and say so: `codex resume --last` and `zot
//! --continue` go on in the last conversation of their directory, which can be
//! another tab's. `:attach` is pressed in `project_move.rs` and `Space j` in
//! `projects_reopen.rs`. Every agent here is a fake.

use super::jar_orphans::crash;
use super::jar_start::{built_jar, end, end_stand_ins, jar_app, land, short_dir, tabs};
use super::restore_prompts::{agent_tab, saved_at, session_of};
use super::*;
use crate::pane::jar::test_dir::TestDir;
use crate::state::sessions::SavedTab;
use std::path::Path;

/// Each agent, what spyc itself starts it with, how it goes on in its last
/// conversation, and how a person in it goes back to one.
const AGENTS: [(&str, &[&str], &str, &str); 2] = [
    ("codex", &["--no-daemon"], "resume --last", "/resume"),
    ("zot", &[], "--continue", "/sessions"),
];

/// Run `test` in a state directory of its own, with a folder for stand-in jars.
fn in_a_directory(test: impl FnOnce(&TestDir, &Path)) {
    let tmp = short_dir();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        test(&tmp, &std::fs::canonicalize(tmp.path()).unwrap());
    });
}

/// The arguments the fake `agent` started with, forgotten so the next start's
/// are the next read.
fn started_with(dir: &Path, agent: &str) -> Vec<String> {
    let argv = agent_argv(dir, agent);
    std::fs::remove_file(dir.join(format!("{agent}.argv"))).unwrap();
    argv
}

fn flash(app: &App) -> String {
    app.flash_text().unwrap_or_default().to_owned()
}

/// What `:events` was told since it was last asked, but for what was flashed.
fn events(app: &mut App) -> Vec<String> {
    let flashed = flash(app);
    let noted = app.state.events.take_pending();
    let texts = noted.into_iter().map(|event| event.text);
    texts.filter(|text| *text != flashed).collect()
}

/// Name the active tab's Codex home if its launch didn't, as `codex_pin` does
/// for a tab that has run a while: `^a R` on a codex waits for that.
fn its_home_is_known(app: &mut App, dir: &Path) {
    let home = &mut tabs(app).active_info_mut().codex_home;
    home.get_or_insert_with(|| dir.join("codex-home"));
}

/// `agent`'s tab in `dir`, labelled `label`, no conversation of it known.
fn unknown(dir: &Path, agent: &str, label: &str) -> SavedTab {
    let program = fake_agent(dir, agent).display().to_string();
    SavedTab {
        label: label.into(),
        ..agent_tab(dir, agent, &program)
    }
}

/// `spyc -r`: the agent starts fresh, and the restore's one line says so and
/// how to go back to a conversation. `:events` names the tab.
#[test]
fn a_restore_starts_an_agent_whose_conversation_isnt_known_fresh_and_says_so() {
    for (agent, own, _, back) in AGENTS {
        in_a_directory(|jars, dir| {
            let mut app = App::test_app_in_jars(dir.to_path_buf(), jars);
            app.restore_session(&session_of(&[unknown(dir, agent, "mine")]));
            app.land_starting_tabs();
            assert_eq!(agent_argv(dir, agent), own, "{agent}");
            let said = flash(&app);
            assert!(said.contains("1 tab(s) start fresh"), "{said}");
            assert!(said.contains(back) && !said.contains('\n'), "{said}");
            let noted = events(&mut app);
            assert!(
                (noted.iter()).any(|e| e.starts_with("mine: started fresh") && e.contains(back)),
                "{noted:?}"
            );
        });
    }
}

/// Several such tabs are one message, which hides nothing else the restore
/// came to, and an event each.
#[test]
fn several_tabs_started_fresh_are_said_at_once() {
    in_a_directory(|jars, dir| {
        let [one, two, three] = ["one", "two", "three"].map(|sub| dir.join(sub));
        let held = fake_agent(&three, "zot").display().to_string();
        let mut app = App::test_app_in_jars(dir.to_path_buf(), jars);
        app.restore_session(&session_of(&[
            unknown(&one, "codex", "first"),
            unknown(&two, "codex", "second"),
            unknown(&one, "zot", "third"),
            agent_tab(dir, "zot", &format!("{held} 'fix the tests'")),
        ]));
        app.land_starting_tabs();
        let said = flash(&app);
        for part in [
            "3 tab(s) start fresh",
            "/resume",
            "/sessions",
            "1 tab(s) not started",
        ] {
            assert!(said.contains(part), "{part}: {said}");
        }
        let noted = events(&mut app);
        for label in ["first", "second", "third"] {
            let start = format!("{label}: started fresh");
            assert!(noted.iter().any(|e| e.starts_with(&start)), "{noted:?}");
        }
    });
}

/// In a jar the tab is noted once its program has started, and that start
/// takes nothing from the restore's line.
#[test]
fn a_tab_started_fresh_in_a_jar_is_said_in_the_restores_line() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        app.restore_session(&session_of(&[unknown(dir.path(), "zot", "mine")]));
        let said = flash(&app);
        assert!(said.contains("1 tab(s) start fresh"), "{said}");
        let noted = events(&mut app);
        assert!(noted.iter().all(|e| !e.contains("fresh")), "{noted:?}");
        land(&mut app);
        assert_eq!(agent_argv(dir.path(), "zot"), Vec::<String>::new());
        assert_eq!(flash(&app), said, "its landing hid the restore's line");
        let noted = events(&mut app);
        assert!(
            noted.iter().any(|e| e.starts_with("mine: started fresh")),
            "{noted:?}"
        );
        end(&mut app);
    });
}

/// A program that still runs in its jar is taken back from it, never started
/// again, and nothing says it started fresh.
#[test]
fn a_running_agent_is_taken_back_and_not_said_to_start_fresh() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut first = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let program = fake_agent(dir.path(), "zot").display().to_string();
        assert!(first.open_pane_tab_in(&program, dir.path()));
        land(&mut first);
        started_with(dir.path(), "zot");
        let pid = tabs(&mut first).active().process_id();
        let saved = saved_at(&mut first, 0);
        crash(first);
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        app.restore_session(&session_of(&[saved]));
        let said = flash(&app);
        land(&mut app);
        assert_eq!(tabs(&mut app).active().process_id(), pid, "taken back");
        assert!(!dir.path().join("zot.argv").exists(), "a second one ran");
        let after = flash(&app);
        let noted = events(&mut app);
        assert!(
            !format!("{said} {after} {noted:?}").contains("fresh"),
            "{said} / {after} / {noted:?}"
        );
        end(&mut app);
    });
}

/// A tab a copy held back, never started, is held again and said to start
/// nothing.
#[test]
fn a_tab_a_copy_holds_is_not_said_to_start_fresh() {
    in_a_directory(|jars, dir| {
        let mut app = App::test_app_in_jars(dir.to_path_buf(), jars);
        app.restore_session(&session_of(&[SavedTab {
            copy_of: Some("here".into()),
            ..unknown(dir, "zot", "mine")
        }]));
        assert!(!flash(&app).contains("fresh"), "{}", flash(&app));
        assert!(tabs(&mut app).active_info().copy_of.is_some(), "held");
        assert!(!dir.join("zot.argv").exists(), "it was started");
    });
}

/// A command the person typed with `--last` or `--continue` runs as written
/// the first time. A restart and a restore of the tab start fresh: by then the
/// last conversation may be another tab's.
#[test]
fn a_typed_last_conversation_is_the_first_starts_alone() {
    for (agent, own, last, back) in AGENTS {
        in_a_directory(|jars, dir| {
            let mut app = App::test_app_in_jars(dir.to_path_buf(), jars);
            let program = fake_agent(dir, agent).display().to_string();
            assert!(app.open_landed_tab_in(&format!("{program} {last}"), dir));
            let typed: Vec<&str> = own.iter().copied().chain(last.split(' ')).collect();
            assert_eq!(started_with(dir, agent), typed, "{agent}: as typed");
            its_home_is_known(&mut app, dir);
            let mut saved = saved_at(&mut app, 0);

            assert!(!app.restart_question(agent).contains("resume"), "{agent}");
            app.restart_active_tab_now();
            app.land_starting_tabs();
            assert_eq!(started_with(dir, agent), own, "{agent}: `^a R`");
            let said = flash(&app);
            assert!(said.contains("fresh") && said.contains(back), "{said}");
            assert!(said.contains("know its conversation"), "{said}");

            end_stand_ins(app, [&mut saved]);
            let mut app = App::test_app_in_jars(dir.to_path_buf(), jars);
            app.restore_session(&session_of(&[saved]));
            app.land_starting_tabs();
            assert_eq!(started_with(dir, agent), own, "{agent}: a restore");
        });
    }
}

/// So does one from `[pane] tabs`, whose commands the person wrote.
#[test]
fn a_startup_tabs_last_conversation_is_the_first_starts_alone() {
    for (agent, own, last, _) in AGENTS {
        in_a_directory(|jars, dir| {
            let mut app = App::test_app_in_jars(dir.to_path_buf(), jars);
            let tab = crate::config::PaneTabConfig {
                host: None,
                command: format!("{} {last}", fake_agent(dir, agent).display()),
                cwd: Some(dir.to_path_buf()),
                label: None,
                agent: None,
            };
            app.seed_startup_tabs(&[tab], None);
            app.land_starting_tabs();
            let typed: Vec<&str> = own.iter().copied().chain(last.split(' ')).collect();
            assert_eq!(started_with(dir, agent), typed, "{agent}: as written");
            its_home_is_known(&mut app, dir);
            let mut saved = saved_at(&mut app, 0);
            app.restart_active_tab_now();
            app.land_starting_tabs();
            assert_eq!(started_with(dir, agent), own, "{agent}: `^a R`");
            end_stand_ins(app, [&mut saved]);
            let mut app = App::test_app_in_jars(dir.to_path_buf(), jars);
            app.restore_session(&session_of(&[saved]));
            app.land_starting_tabs();
            assert_eq!(started_with(dir, agent), own, "{agent}: a restore");
        });
    }
}

/// A background task made a tab restarts as any agent's tab does.
#[test]
fn a_task_made_a_tab_restarts_fresh() {
    for (agent, own, last, back) in AGENTS {
        in_a_directory(|jars, dir| {
            let mut app = App::test_app_in_jars(dir.to_path_buf(), jars);
            let command = format!("{} {last}", fake_agent(dir, agent).display());
            app.start_landed_capture(&command, &command, &command);
            started_with(dir, agent);
            app.background_capture();
            app.promote_task_to_pane(None);
            its_home_is_known(&mut app, dir);
            app.restart_active_tab_now();
            app.land_starting_tabs();
            assert_eq!(started_with(dir, agent), own, "{agent}");
            let said = flash(&app);
            assert!(said.contains("fresh") && said.contains(back), "{said}");
        });
    }
}

/// A zot tab whose command names its session, by name or by file, goes back to
/// that one: spyc knows it. zot refuses `-s` beside `--continue`.
#[test]
fn a_zot_tab_that_names_its_session_goes_back_to_it() {
    for named in ["-s chatty-lake", "--session a/s.jsonl"] {
        in_a_directory(|jars, dir| {
            let mut app = App::test_app_in_jars(dir.to_path_buf(), jars);
            let program = fake_agent(dir, "zot").display().to_string();
            assert!(app.open_landed_tab_in(&format!("{program} {named}"), dir));
            started_with(dir, "zot");
            let mut saved = saved_at(&mut app, 0);
            app.restart_active_tab_now();
            app.land_starting_tabs();
            let want: Vec<&str> = named.split(' ').collect();
            assert_eq!(started_with(dir, "zot"), want, "`^a R`");
            assert!(!flash(&app).contains("fresh"), "{}", flash(&app));

            end_stand_ins(app, [&mut saved]);
            let mut app = App::test_app_in_jars(dir.to_path_buf(), jars);
            app.restore_session(&session_of(&[saved]));
            app.land_starting_tabs();
            assert_eq!(started_with(dir, "zot"), want, "a restore");
            assert_eq!(flash(&app), "session restored");
        });
    }
}

/// A prompt that reads `--last` is no last conversation: `^a R` starts the
/// command again, as it does any with a prompt.
#[test]
fn a_prompt_that_reads_last_is_restarted() {
    in_a_directory(|jars, dir| {
        let mut app = App::test_app_in_jars(dir.to_path_buf(), jars);
        let program = fake_agent(dir, "codex").display().to_string();
        assert!(app.open_landed_tab_in(&format!("{program} -- --last"), dir));
        let typed = started_with(dir, "codex");
        its_home_is_known(&mut app, dir);
        app.restart_active_tab_now();
        app.land_starting_tabs();
        let said = flash(&app);
        assert!(!said.contains("last conversation"), "{said}");
        assert_eq!(started_with(dir, "codex"), typed, "{said}");
    });
}

/// `^a R` starts nothing for a codex command that goes on in the last
/// conversation and that spyc can't write without it: its program is left be.
#[test]
fn a_codex_command_that_must_go_on_in_the_last_conversation_isnt_restarted() {
    in_a_directory(|jars, dir| {
        let mut app = App::test_app_in_jars(dir.to_path_buf(), jars);
        let program = fake_agent(dir, "codex").display().to_string();
        assert!(app.open_landed_tab_in(&format!("{program} resume --last --new-option"), dir));
        let typed = ["--no-daemon", "resume", "--last", "--new-option"];
        assert_eq!(started_with(dir, "codex"), typed);
        its_home_is_known(&mut app, dir);
        app.restart_active_tab_now();
        app.land_starting_tabs();
        let said = flash(&app);
        assert!(said.contains("another tab's"), "{said}");
        assert!(!dir.join("codex.argv").exists(), "it was started again");
    });
}
