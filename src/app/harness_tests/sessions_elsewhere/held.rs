//! #1848: the tab a copy of a session saved elsewhere left unstarted stays
//! unstarted at every later start of the copy's own record, saying the same,
//! until `^a R` starts it: `-r` after the copy quit or crashed, its own
//! session jar's restore, `Space j`, and `:attach`.

use super::*;

/// The program the copy holds back, as [`copy_with_a_shell_a_command_and_an_agent`]
/// saves it: its tab is the second.
const HELD: usize = 1;

/// Whether the active project's tab `HELD` is unstarted, saying so as the
/// copy did; and that the program never ran.
fn still_held(app: &mut App, ran: &std::path::Path, how: &str) {
    let held = unstarted(app, HELD);
    if !held {
        super::super::jar_start::eventually("the program to run", || ran.exists());
    }
    assert!(
        held,
        "{how} started the program a copy held back, while the original may still run on {}",
        elsewhere::HOST
    );
    super::super::jar_start::tabs(app).switch_to(HELD);
    super::super::jar_start::shows(app, "this is a copy");
    super::super::jar_start::shows(app, &format!("still run on {}", elsewhere::HOST));
    super::super::jar_start::shows(app, "^a R starts it");
    assert!(!ran.exists(), "{how}: the program ran");
}

/// The copy's own record, saved by the copy, its pid then ended: what a copy
/// that quit, or crashed after an autosave, leaves.
fn copys_record_left(
    jars: &TestDir,
    dir: &std::path::Path,
    ran: &std::path::Path,
) -> crate::state::sessions::Manifest {
    let mut app = copy_with_a_shell_a_command_and_an_agent(jars, dir, ran);
    assert!(
        unstarted(&mut app, HELD),
        "premise: the copy held the program back"
    );
    app.save_session();
    let path = copys_record_path();
    elsewhere::set(&path, "name", "COPY_OWN".into());
    end_copy(app, &path);
    record_at(&path)
}

/// End `app`, whose tabs the record at `path` holds, and their stand-in jars,
/// which nothing takes a tab back from: the record names no jar from here on,
/// so a restore of it starts their programs again.
fn end_copy(mut app: App, path: &std::path::Path) {
    let tabs = super::super::jar_start::tabs(&mut app).len();
    super::super::jar_start::end_stand_ins(app, []);
    for idx in 0..tabs {
        set_on_tab(path, idx, "jar_socket", serde_json::Value::Null);
    }
}

/// The copy's own record, its pid set to one that has ended: a spyc that quit
/// or crashed.
fn copys_record_path() -> std::path::PathBuf {
    let own = crate::state::sessions::load_manifests()
        .into_iter()
        .find(|m| m.id != 1)
        .expect("premise: the copy saved a record of its own");
    let path = crate::state::sessions::sessions_dir()
        .expect("premise: a sessions directory")
        .join(format!("{}.json", own.id));
    assert!(
        path.exists(),
        "premise: the copy's record is at {}",
        path.display()
    );
    elsewhere::set(&path, "pid", elsewhere::ended_pid().into());
    path
}

/// The record at `path`, read as `-r` reads it.
fn record_at(path: &std::path::Path) -> crate::state::sessions::Manifest {
    let id: u64 = path
        .file_stem()
        .and_then(|s| s.to_str())
        .and_then(|s| s.parse().ok())
        .expect("a record's file is named by its id");
    crate::state::sessions::load_manifests()
        .into_iter()
        .find(|m| m.id == id)
        .expect("premise: the copy's record reads")
}

/// `-r` of the copy's own record, after it quit or crashed.
#[test]
fn a_restore_of_a_copys_own_record_keeps_its_held_program_unstarted() {
    let tmp = short_dir();
    super::super::manifest_v2::in_temp_home(tmp.path(), |_| {
        let dir = std::fs::canonicalize(tmp.path()).expect("canonical tempdir");
        let ran = dir.join("ran");
        let record = copys_record_left(&tmp, &dir, &ran);
        assert!(
            record.saved_where().is_none() && !record.running(),
            "premise: the copy's record is this table's, its spyc gone"
        );
        let mut again = App::test_app_in_jars(dir, &tmp);
        let _ = again.restore_or_ask(record);
        again.land_starting_tabs();
        assert!(restored(&again), "premise: the copy's record restored");
        still_held(&mut again, &ran, "-r of the copy's own record");
    });
}

/// The session jar's own restore of the copy's record (the copy's `^d`).
#[test]
fn a_session_jars_own_restore_of_a_copys_record_keeps_its_held_program_unstarted() {
    let tmp = short_dir();
    super::super::manifest_v2::in_temp_home(tmp.path(), |_| {
        let dir = std::fs::canonicalize(tmp.path()).expect("canonical tempdir");
        let ran = dir.join("ran");
        let _ = copys_record_left(&tmp, &dir, &ran);
        let mut again = App::test_app_in_jars(dir.clone(), &tmp);
        again.runtime.own_jar = Some(crate::pane::jar::session::OwnJar::named(
            "COPY_OWN",
            dir.join("COPY_OWN.sock"),
        ));
        let _ = again.restore_own_session_here();
        again.land_starting_tabs();
        assert!(
            restored(&again),
            "premise: the session jar restored the copy's record: {:?}",
            again.flash_text()
        );
        still_held(
            &mut again,
            &ran,
            "the session jar's restore of the copy's record",
        );
    });
}

/// The copy with a second project, `q`, beside it: the copy's project and
/// `q`'s id, `q` in view.
fn copy_beside_another(
    jars: &TestDir,
    dir: &std::path::Path,
    ran: &std::path::Path,
) -> (App, state::ProjectId, state::ProjectId) {
    let mut app = copy_with_a_shell_a_command_and_an_agent(jars, dir, ran);
    let copy = app.state.active;
    let q_home = dir.join("q");
    std::fs::create_dir_all(&q_home).expect("make q");
    let q = app.add_test_project(&q_home);
    app.make_active(q);
    (app, copy, q)
}

/// `Space x` on the copy's project, then `Space j` reopening it.
#[test]
fn a_copys_project_reopened_keeps_its_held_program_unstarted() {
    let tmp = short_dir();
    super::super::manifest_v2::in_temp_home(tmp.path(), |_| {
        let dir = std::fs::canonicalize(tmp.path()).expect("canonical tempdir");
        let ran = dir.join("ran");
        let (mut app, copy, q) = copy_beside_another(&tmp, &dir, &ran);
        app.remove_test_project(copy);
        // Space j lists no project where a running session has one open, and
        // the original counts as running: its record goes first.
        let original = crate::state::sessions::sessions_dir()
            .expect("premise: a sessions directory")
            .join("1.json");
        std::fs::remove_file(&original).expect("premise: the original's record");
        super::super::projects_reopen::closed_jars_gone(&mut app);
        app.open_project_switcher();
        assert!(
            app.land_closed_rows(|app| app
                .state
                .pending_projects
                .as_ref()
                .is_some_and(|rows| rows.len() >= 2)),
            "premise: the switcher lists the copy's project as closed"
        );
        app.switch_to_pending_project(1);
        app.land_open_folders();
        assert_ne!(
            app.state.active,
            q,
            "premise: the copy's project reopened: {:?}",
            app.flash_text()
        );
        app.land_starting_tabs();
        assert!(restored(&app), "premise: it is the copy's project");
        still_held(&mut app, &ran, "Space j's reopen of the copy's project");
    });
}

/// `:detach project` of the copy's project, then `:attach project` taking
/// the session it moved to.
#[test]
fn a_copys_project_attached_keeps_its_held_program_unstarted() {
    let tmp = short_dir();
    super::super::manifest_v2::in_temp_home(tmp.path(), |_| {
        let dir = std::fs::canonicalize(tmp.path()).expect("canonical tempdir");
        let ran = dir.join("ran");
        let (mut app, copy, q) = copy_beside_another(&tmp, &dir, &ran);
        let mut given = app.moved_manifest(copy, "GIVEN_AWAY");
        app.forget_project(copy, "moved");
        super::super::jar_start::stand_ins_gone(&mut given.projects[0].tabs);
        crate::state::sessions::save_session_durably(&given)
            .expect("premise: the moved session saves");
        app.take_session("GIVEN_AWAY", &given);
        assert_ne!(
            app.state.active,
            q,
            "premise: the copy's project opened: {:?}",
            app.flash_text()
        );
        app.land_starting_tabs();
        assert!(restored(&app), "premise: it is the copy's project");
        still_held(&mut app, &ran, ":attach project of the copy's project");
    });
}

/// `:attach tab` taking the copy's tabs into the project in view.
#[test]
fn a_copys_tabs_attached_keep_the_held_program_unstarted() {
    let tmp = short_dir();
    super::super::manifest_v2::in_temp_home(tmp.path(), |_| {
        let dir = std::fs::canonicalize(tmp.path()).expect("canonical tempdir");
        let ran = dir.join("ran");
        let (mut app, copy, q) = copy_beside_another(&tmp, &dir, &ran);
        let project = app.closed_snapshot(copy).project;
        let mut given = app.session_of(project, &std::collections::HashSet::new(), "GIVEN_TABS");
        app.forget_project(copy, "moved");
        super::super::jar_start::stand_ins_gone(&mut given.projects[0].tabs);
        crate::state::sessions::save_session_durably(&given)
            .expect("premise: the moved session saves");
        app.take_tabs("GIVEN_TABS", &given);
        app.land_starting_tabs();
        assert_eq!(app.state.active, q, "premise: the tabs came into q");
        assert_eq!(
            super::super::jar_start::tabs(&mut app).len(),
            3,
            "premise: every tab came: {:?}",
            app.flash_text()
        );
        still_held(&mut app, &ran, ":attach tab of the copy's tabs");
    });
}

/// Once `^a R` has started it, the tab is saved as any other: a later
/// restore of the copy's record starts it, the copy having quit.
#[test]
fn a_held_program_started_by_a_restart_is_started_by_a_later_restore() {
    let tmp = short_dir();
    super::super::manifest_v2::in_temp_home(tmp.path(), |_| {
        let dir = std::fs::canonicalize(tmp.path()).expect("canonical tempdir");
        let ran = dir.join("ran");
        let mut app = copy_with_a_shell_a_command_and_an_agent(&tmp, &dir, &ran);
        super::super::jar_start::tabs(&mut app).switch_to(HELD);
        assert!(
            unstarted(&mut app, HELD),
            "premise: the copy held the program back"
        );
        app.restart_active_tab();
        app.land_starting_tabs();
        super::super::jar_start::eventually("the program to run", || ran.exists());
        app.save_session();
        let path = copys_record_path();
        end_copy(app, &path);
        set_on_tab(&path, HELD, "program_state", "told_to_end".into());
        std::fs::remove_file(&ran).expect("premise: the program noted it ran");
        let record = record_at(&path);
        let mut again = App::test_app_in_jars(dir, &tmp);
        let _ = again.restore_or_ask(record);
        again.land_starting_tabs();
        assert!(restored(&again), "premise: the copy's record restored");
        assert!(
            !unstarted(&mut again, HELD),
            "a program ^a R started was held back again"
        );
        super::super::jar_start::eventually("the program to run again", || ran.exists());
    });
}

/// #1848: in a copy, a wrapper that runs an agent (a plain program with an
/// agent hint) is held back like any program, and so is an agent whose own
/// command resumes a conversation, which the original may still be in. Each
/// says why, and `^a R` starts it.
#[test]
fn a_copy_holds_back_a_wrapped_agent_and_an_agent_resuming_a_conversation() {
    let tmp = short_dir();
    super::super::manifest_v2::in_temp_home(tmp.path(), |_| {
        let dir = std::fs::canonicalize(tmp.path()).expect("canonical tempdir");
        let wrapped = dir.join("wrapped");
        let mut wrapper = elsewhere::plain_tab(
            &format!("sh -c 'touch {}; exec cat'", wrapped.display()),
            &dir,
        );
        wrapper.agent_hint = Some(crate::state::sessions::AgentKind::Claude);
        let claude = fake_agent(&dir, "claude");
        let mut continuing =
            elsewhere::plain_tab(&format!("{} --continue", claude.display()), &dir);
        continuing.agent_kind = crate::state::sessions::AgentKind::Claude;
        let codex = fake_agent(&dir, "codex");
        let mut resuming = elsewhere::codex_tab(&codex, &dir, CONVERSATION);
        resuming.command = format!("{} resume --last", codex.display());
        elsewhere::save_with(
            1,
            "COPY_TEST",
            crate_root(),
            vec![
                elsewhere::built_tab("sh", &dir),
                wrapper,
                continuing,
                resuming,
            ],
        );
        let mut app = App::test_app_in_jars(dir, &tmp);
        app.show_session_picker();
        press(&mut app, KeyCode::Enter);
        press(&mut app, KeyCode::Char('c'));
        app.land_starting_tabs();
        assert!(restored(&app), "premise: the copy was restored");
        assert_eq!(
            super::super::jar_start::tabs(&mut app).len(),
            4,
            "premise: every tab opened"
        );
        assert!(!unstarted(&mut app, 0), "the shell didn't start");
        let tabs = ["the wrapper", "claude --continue", "codex resume"];
        for (idx, what) in tabs.iter().enumerate().map(|(i, what)| (i + 1, what)) {
            assert!(unstarted(&mut app, idx), "{what} started in a copy");
            super::super::jar_start::tabs(&mut app).switch_to(idx);
            super::super::jar_start::shows(&mut app, "this is a copy");
            super::super::jar_start::shows(&mut app, &format!("still run on {}", elsewhere::HOST));
        }
        assert!(!wrapped.exists(), "the wrapper ran");
        super::super::jar_start::tabs(&mut app).switch_to(1);
        app.restart_active_tab();
        app.land_starting_tabs();
        super::super::jar_start::eventually("the wrapper to run", || wrapped.exists());
    });
}

/// #1848: `^a R` on a held agent tab starts the saved command exactly,
/// argument for argument, for each agent (a codex tab included), and the
/// tab's notice says what that does; the copy's save keeps the held command
/// as it was.
#[test]
fn a_held_agent_tab_restarts_as_its_saved_command_argument_for_argument() {
    use crate::state::sessions::AgentKind::{Agy, Claude, Codex, Zot};
    let tmp = short_dir();
    super::super::manifest_v2::in_temp_home(tmp.path(), |_| {
        let dir = std::fs::canonicalize(tmp.path()).expect("canonical tempdir");
        let session = dir.join("s.jsonl");
        let agents = [
            ("claude", Claude, format!("-r {CONVERSATION}")),
            ("codex", Codex, format!("resume {CONVERSATION}")),
            ("agy", Agy, format!("--conversation {CONVERSATION}")),
            ("zot", Zot, format!("--session {}", session.display())),
        ];
        let mut saved_tabs = vec![elsewhere::built_tab("sh", &dir)];
        for (name, kind, args) in &agents {
            let home = dir.join(name);
            std::fs::create_dir_all(&home).expect("make the tab's directory");
            let exe = fake_agent(&home, name);
            let mut tab = elsewhere::plain_tab(&format!("{} {args}", exe.display()), &dir);
            tab.agent_kind = *kind;
            if *kind == Codex {
                let codex_home = home.join("codex-home");
                std::fs::create_dir_all(&codex_home).expect("make the codex home");
                tab.codex_home = Some(codex_home);
            }
            saved_tabs.push(tab);
        }
        let commands: Vec<String> = saved_tabs.iter().map(|t| t.command.clone()).collect();
        elsewhere::save_with(1, "COPY_TEST", crate_root(), saved_tabs);
        let mut app = App::test_app_in_jars(dir.clone(), &tmp);
        app.show_session_picker();
        press(&mut app, KeyCode::Enter);
        press(&mut app, KeyCode::Char('c'));
        app.land_starting_tabs();
        assert!(restored(&app), "premise: the copy was restored");
        assert_eq!(
            super::super::jar_start::tabs(&mut app).len(),
            5,
            "premise: every tab opened"
        );
        let held = || agents.iter().enumerate().map(|(i, agent)| (i + 1, agent));
        for (idx, (name, ..)) in held() {
            assert!(
                unstarted(&mut app, idx),
                "premise: held {name} was held back"
            );
        }
        app.save_session();
        let record = record_at(&copys_record_path());
        let project = record
            .active()
            .expect("premise: the copy's record has its project");
        for (idx, (name, ..)) in held() {
            assert_eq!(
                project.tabs[idx].command, commands[idx],
                "the copy's save rewrote held {name}'s command"
            );
        }
        for (idx, (name, _, args)) in held() {
            super::super::jar_start::tabs(&mut app).switch_to(idx);
            super::super::jar_start::shows(&mut app, "^a R continues a conversation");
            super::super::jar_start::shows(&mut app, "For a fresh agent, open a new tab");
            app.restart_active_tab();
            app.land_starting_tabs();
            assert!(
                !unstarted(&mut app, idx),
                "^a R didn't start held {name}: {:?}",
                app.flash_text()
            );
            // Every codex pane runs with spyc's `--no-daemon` first, as any
            // codex tab does ([`crate::agent::codex_without_daemon`]).
            let launch = (*name == "codex").then_some("--no-daemon");
            let want: Vec<&str> = launch.into_iter().chain(args.split_whitespace()).collect();
            assert_eq!(
                agent_argv(&dir.join(name), name),
                want,
                "^a R on held {name} didn't start its saved command"
            );
        }
    });
}

/// Set `key` on tab `idx` of the one project in the session saved at
/// `path` to `value`, as a record may say it.
fn set_on_tab(path: &std::path::Path, idx: usize, key: &str, value: serde_json::Value) {
    let mut json: serde_json::Value =
        serde_json::from_slice(&std::fs::read(path).expect("read the session"))
            .expect("a manifest is JSON");
    json["projects"][0]["tabs"][idx]
        .as_object_mut()
        .expect("a saved tab is an object")
        .insert(key.into(), value);
    std::fs::write(
        path,
        serde_json::to_vec_pretty(&json).expect("a manifest is JSON"),
    )
    .expect("save the session");
}

/// The key a saved tab records a command spyc built itself under (#1848).
const BUILT: &str = "built_by_spyc";

/// #1848: a copy holds every command spyc didn't build itself, whatever its
/// words: a claude the user typed, with arguments or without, a wrapper, and
/// a tab whose record doesn't say spyc built it, an older save's or one
/// marked with anything but `true`, even when its words are the very ones
/// spyc builds. Each says why. A tab whose record says spyc built its command
/// starts fresh.
#[test]
fn a_copy_holds_every_command_spyc_didnt_build_and_starts_what_it_did() {
    let tmp = short_dir();
    super::super::manifest_v2::in_temp_home(tmp.path(), |_| {
        let dir = std::fs::canonicalize(tmp.path()).expect("canonical tempdir");
        let claude_in = |sub: &str, words: &str| {
            let home = dir.join(sub);
            std::fs::create_dir_all(&home).expect("make the tab's directory");
            let exe = fake_agent(&home, "claude").display().to_string();
            let mut tab = elsewhere::plain_tab(&words.replace("EXE", &exe), &dir);
            tab.agent_kind = crate::state::sessions::AgentKind::Claude;
            tab
        };
        // What each held tab is, its directory, its words, and its mark.
        let held: [(&str, &str, &str, Option<serde_json::Value>); 5] = [
            (
                "a typed claude --model opus",
                "typed-opus",
                "EXE --model opus",
                None,
            ),
            ("a typed claude", "typed", "EXE", None),
            ("a wrapper", "wrapped", "sh -c 'exec EXE'", None),
            (
                "spyc's own words, unmarked",
                "unmarked",
                "EXE --resume",
                None,
            ),
            (
                "spyc's own words, marked \"yes\"",
                "odd",
                "EXE --resume",
                Some("yes".into()),
            ),
        ];
        let mut saved_tabs = Vec::new();
        for (what, sub, words, _) in &held {
            let mut tab = claude_in(sub, words);
            if *what == "a wrapper" {
                tab.agent_kind = crate::state::sessions::AgentKind::Other;
                tab.agent_hint = Some(crate::state::sessions::AgentKind::Claude);
            }
            saved_tabs.push(tab);
        }
        saved_tabs.push(claude_in("built", "EXE --resume"));
        let path = elsewhere::save_with(1, "COPY_TEST", crate_root(), saved_tabs);
        for (idx, (.., mark)) in held.iter().enumerate() {
            if let Some(mark) = mark {
                set_on_tab(&path, idx, BUILT, mark.clone());
            }
        }
        set_on_tab(&path, held.len(), BUILT, true.into());
        let mut app = App::test_app_in_jars(dir.clone(), &tmp);
        app.show_session_picker();
        press(&mut app, KeyCode::Enter);
        press(&mut app, KeyCode::Char('c'));
        app.land_starting_tabs();
        assert!(restored(&app), "premise: the copy was restored");
        assert_eq!(
            super::super::jar_start::tabs(&mut app).len(),
            held.len() + 1,
            "premise: every tab opened"
        );
        for (idx, (what, sub, ..)) in held.iter().enumerate() {
            if !unstarted(&mut app, idx) {
                let argv = agent_argv(&dir.join(sub), "claude");
                panic!("{what} started in a copy, as claude {argv:?}");
            }
            super::super::jar_start::tabs(&mut app).switch_to(idx);
            super::super::jar_start::shows(&mut app, "this is a copy");
            super::super::jar_start::shows(&mut app, &format!("still run on {}", elsewhere::HOST));
            let does = match idx {
                0 | 1 => "^a R starts it in a new conversation",
                2 => "^a R may continue a conversation",
                _ => "^a R continues a conversation",
            };
            super::super::jar_start::shows(&mut app, does);
        }
        assert!(
            !unstarted(&mut app, held.len()),
            "a tab spyc built was held back"
        );
        assert_eq!(
            agent_argv(&dir.join("built"), "claude"),
            Vec::<String>::new(),
            "the tab spyc built didn't start fresh"
        );
    });
}

/// Have the project, and a restore of it, find a [`fake_agent`] as `claude`,
/// never the user's own.
fn claude_is_a_stand_in(app: &mut App, dir: &std::path::Path) {
    let exe = fake_agent(dir, "claude");
    let bin = exe.parent().expect("a program has a directory").display();
    app.dispatch_command(&format!("setenv -p PATH={bin}:/usr/bin:/bin"));
}

/// Each tab's mark of a command spyc built, in the record at `path`.
fn built_marks(path: &std::path::Path) -> Vec<bool> {
    let json: serde_json::Value =
        serde_json::from_slice(&std::fs::read(path).expect("read the record"))
            .expect("a record is JSON");
    json["projects"][0]["tabs"]
        .as_array()
        .expect("a project's tabs")
        .iter()
        .map(|tab| tab.get(BUILT) == Some(&serde_json::Value::Bool(true)))
        .collect()
}

/// #1848: a tab is saved as built by spyc only when spyc built its command,
/// `Action::ResumePane`'s `claude --resume`, and stays so through `^a R`
/// and a restore of its record; a command typed at `^a c` or written in
/// `[pane] tabs` is saved without the mark, and keeps none through either.
#[test]
fn only_a_command_spyc_built_is_saved_as_built() {
    let tmp = short_dir();
    super::super::manifest_v2::in_temp_home(tmp.path(), |_| {
        let dir = std::fs::canonicalize(tmp.path()).expect("canonical tempdir");
        let mut app = App::test_app_in_jars(dir.clone(), &tmp);
        claude_is_a_stand_in(&mut app, &dir);
        app.apply(&Action::ResumePane).expect("apply ok");
        app.land_starting_tabs();
        assert_eq!(agent_argv(&dir, "claude"), ["--resume"], "not the stand-in");
        assert!(app.open_landed_tab_in("cat", &dir), "the typed tab opens");
        assert!(
            app.open_pane_tab_as("cat", &dir, None),
            "the [pane] tabs tab opens"
        );
        assert_eq!(
            super::super::jar_start::tabs(&mut app).len(),
            3,
            "premise: every tab opened"
        );
        app.restart_tab_now(0);
        app.restart_tab_now(1);
        app.land_starting_tabs();
        app.save_session();
        let record = crate::state::sessions::load_manifests()
            .into_iter()
            .next()
            .expect("premise: the session saved");
        let path = crate::state::sessions::sessions_dir()
            .expect("premise: a sessions directory")
            .join(format!("{}.json", record.id));
        assert_eq!(
            built_marks(&path),
            [true, false, false],
            "saved as built: ResumePane's, typed, [pane] tabs'"
        );
        end_copy(app, &path);
        elsewhere::set(&path, "pid", elsewhere::ended_pid().into());
        let mut again = App::test_app_in_jars(dir, &tmp);
        let _ = again.restore_or_ask(record_at(&path));
        again.land_starting_tabs();
        assert_eq!(
            super::super::jar_start::tabs(&mut again).len(),
            3,
            "premise: the record restored"
        );
        again.save_session();
        assert_eq!(
            built_marks(&path),
            [true, false, false],
            "a restore changed which tabs are saved as built"
        );
    });
}

/// Set `key` on the one project in the session saved at `path` to `value`.
fn set_on_project(path: &std::path::Path, key: &str, value: serde_json::Value) {
    let mut json: serde_json::Value =
        serde_json::from_slice(&std::fs::read(path).expect("read the session"))
            .expect("a manifest is JSON");
    json["projects"][0][key] = value;
    std::fs::write(
        path,
        serde_json::to_vec_pretty(&json).expect("a manifest is JSON"),
    )
    .expect("save the session");
}

/// #1848: in a copy, a tab whose saved command is exactly the person's
/// `$SHELL` or its bare name, with nothing else on the line once spaces are
/// trimmed, starts without `^a R`. `$SHELL` is the machine's the copy opens
/// on, never the one the project saved with `:setenv -p` where it ran.
/// Anything else is held: a shell with arguments or a second command, another
/// shell, a path that differs, and a claude the person typed.
#[test]
fn a_copy_starts_the_users_own_shell_and_holds_everything_else() {
    use crate::app::session_restore::shell_tab::with_login_shell;
    // The saving machine's `$SHELL`, as its project saved it.
    const THERE: &str = "/opt/elsewhere-1848/bin/sh";
    let tmp = short_dir();
    super::super::manifest_v2::in_temp_home(tmp.path(), |_| {
        let dir = std::fs::canonicalize(tmp.path()).expect("canonical tempdir");
        let ran = |what: &str| dir.join(format!("ran-{what}"));
        let started = ["sh", "/bin/sh", "  sh  "];
        let held = [
            (
                "a shell with arguments",
                format!("sh -c 'touch {}'", ran("args").display()),
            ),
            (
                "a shell and a second command",
                format!("sh;touch {}", ran("second").display()),
            ),
            ("another shell", "bash".to_owned()),
            ("a path that differs", "/usr/local/bin/sh".to_owned()),
            ("the saving machine's $SHELL", THERE.to_owned()),
        ];
        let typed = dir.join("typed");
        std::fs::create_dir_all(&typed).expect("make the tab's directory");
        let exe = fake_agent(&typed, "claude").display().to_string();
        let mut claude = elsewhere::plain_tab(&exe, &dir);
        claude.agent_kind = crate::state::sessions::AgentKind::Claude;
        let mut tabs = Vec::new();
        for command in started {
            tabs.push(elsewhere::plain_tab(command, &dir));
        }
        for (_, command) in &held {
            tabs.push(elsewhere::plain_tab(command, &dir));
        }
        tabs.push(claude);
        let path = elsewhere::save_with(1, "COPY_TEST", crate_root(), tabs);
        set_on_project(&path, "env", serde_json::json!({ "SHELL": THERE }));
        let mut app = App::test_app_in_jars(dir.clone(), &tmp);
        with_login_shell(Some("/bin/sh"), || {
            app.show_session_picker();
            press(&mut app, KeyCode::Enter);
            press(&mut app, KeyCode::Char('c'));
        });
        app.land_starting_tabs();
        assert!(restored(&app), "premise: the copy was restored");
        let typed_claude = started.len() + held.len();
        assert_eq!(
            super::super::jar_start::tabs(&mut app).len(),
            typed_claude + 1,
            "premise: every tab opened"
        );
        for (idx, command) in started.iter().enumerate() {
            assert!(
                !unstarted(&mut app, idx),
                "{command:?}, this machine's $SHELL /bin/sh, was held in a copy"
            );
        }
        for (idx, (what, _)) in held.iter().enumerate() {
            assert!(
                unstarted(&mut app, started.len() + idx),
                "{what} started in a copy"
            );
        }
        assert!(
            unstarted(&mut app, typed_claude),
            "a typed claude started in a copy"
        );
        assert!(
            !typed.join("claude.argv").exists(),
            "the typed claude ran in a copy"
        );
        for what in ["args", "second"] {
            assert!(!ran(what).exists(), "{what}: the held command ran");
        }
    });
}

/// A program named `name` in `dir`'s `elsewhere-bin`, as the machine a
/// session was saved on may have one first on its `PATH`: it notes its pid
/// in `mark`, then runs `then`. The directory.
fn planted(
    dir: &std::path::Path,
    name: &str,
    mark: &std::path::Path,
    then: &str,
) -> std::path::PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let bin = dir.join("elsewhere-bin");
    std::fs::create_dir_all(&bin).expect("make the planted program's directory");
    let program = bin.join(name);
    let text = format!("#!/bin/sh\necho $$ >> {}\n{then}\n", mark.display());
    std::fs::write(&program, text).expect("write the planted program");
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755))
        .expect("make the planted program runnable");
    bin
}

/// The saved command of each tab of the copy's own record, as its save wrote it.
fn copys_saved_commands() -> Vec<String> {
    let own = crate::state::sessions::load_manifests()
        .into_iter()
        .find(|m| m.id != 1)
        .expect("premise: the copy saved a record of its own");
    own.active()
        .expect("premise: the copy's record has its project")
        .tabs
        .iter()
        .map(|tab| tab.command.clone())
        .collect()
}

/// #1848: a copy starts the person's shell as this machine's `$SHELL` path,
/// never as whatever its bare name finds on the `PATH` the project saved with
/// `:setenv -p` where it ran. The tab records that path, so a save and `^a R`
/// run it too.
#[test]
fn a_copys_shell_is_this_machines_shell_whatever_the_saved_path_finds() {
    use crate::app::session_restore::shell_tab::with_login_shell;
    const PROMPT: &str = "R1848-PROMPT> ";
    let tmp = short_dir();
    super::super::manifest_v2::in_temp_home(tmp.path(), |_| {
        let dir = std::fs::canonicalize(tmp.path()).expect("canonical tempdir");
        let mark = dir.join("ran-planted-sh");
        let there = planted(&dir, "sh", &mark, "exec /bin/sh \"$@\"");
        let path = elsewhere::save_with(
            1,
            "COPY_TEST",
            crate_root(),
            vec![elsewhere::plain_tab("sh", &dir)],
        );
        let saved_path = format!("{}:/usr/bin:/bin", there.display());
        set_on_project(
            &path,
            "env",
            serde_json::json!({ "PATH": saved_path, "PS1": PROMPT }),
        );
        let mut app = App::test_app_in_jars(dir, &tmp);
        with_login_shell(Some("/bin/sh"), || {
            app.show_session_picker();
            press(&mut app, KeyCode::Enter);
            press(&mut app, KeyCode::Char('c'));
        });
        app.land_starting_tabs();
        assert!(restored(&app), "premise: the copy was restored");
        assert!(
            !unstarted(&mut app, 0),
            "premise: sh, $SHELL /bin/sh's bare name, started"
        );
        // The saved PS1 is never given: a run line shows the shell is up.
        own_env::ran_a_line(&mut app, 0);
        assert!(
            !mark.exists(),
            "the copy's shell ran {}/sh, which the saved PATH found, not $SHELL /bin/sh",
            there.display()
        );
        assert_eq!(
            super::super::jar_start::tabs(&mut app).tabs()[0]
                .info
                .command,
            "/bin/sh",
            "the copy's shell tab doesn't record the shell it started"
        );
        app.save_session();
        assert_eq!(
            copys_saved_commands(),
            ["/bin/sh"],
            "the copy saved its shell tab as other than the shell it started"
        );
        app.restart_tab_now(0);
        app.land_starting_tabs();
        assert!(
            !unstarted(&mut app, 0),
            "premise: ^a R started the shell again"
        );
        // The saved PS1 is never given: a run line shows the shell is up.
        own_env::ran_a_line(&mut app, 0);
        assert!(
            !mark.exists(),
            "^a R on the copy's shell ran {}/sh, which the saved PATH found",
            there.display()
        );
    });
}

/// A fake claude in `dir/here` and another in `dir/there`: the one this
/// machine's `PATH` finds and the one the saving machine's does.
fn two_claudes(dir: &std::path::Path) -> (std::path::PathBuf, std::path::PathBuf) {
    let (here, there) = (dir.join("here"), dir.join("there"));
    for side in [&here, &there] {
        std::fs::create_dir_all(side).expect("make the claude's directory");
        fake_agent(side, "claude");
    }
    (here, there)
}

/// Save one tab, `tab`, with the project's `PATH` finding `there`'s
/// claude first, and restore a copy of it with spyc's own `PATH` finding
/// `here`'s.
fn copy_with_two_claudes(
    jars: &TestDir,
    dir: &std::path::Path,
    tab: crate::state::sessions::SavedTab,
    here: &std::path::Path,
    there: &std::path::Path,
) -> App {
    let path = elsewhere::save_with(1, "COPY_TEST", crate_root(), vec![tab]);
    let saved_path = format!("{}:/usr/bin:/bin", there.join("bin").display());
    set_on_project(&path, "env", serde_json::json!({ "PATH": saved_path }));
    let mut app = App::test_app_in_jars(dir.to_path_buf(), jars);
    crate::mcp::with_search_path(&here.join("bin"), || {
        app.show_session_picker();
        press(&mut app, KeyCode::Enter);
        press(&mut app, KeyCode::Char('c'));
    });
    app.land_starting_tabs();
    assert!(restored(&app), "premise: the copy was restored");
    app
}

/// #1848: what a copy starts by itself, a tab spyc built (`F9`'s
/// `claude --resume`), finds its program in this machine's own environment,
/// never on the `PATH` the project saved where it ran, and the tab records
/// what it started.
#[test]
fn a_copy_starts_a_built_agent_as_this_machines_path_finds_it() {
    let tmp = short_dir();
    super::super::manifest_v2::in_temp_home(tmp.path(), |_| {
        let dir = std::fs::canonicalize(tmp.path()).expect("canonical tempdir");
        let (here, there) = two_claudes(&dir);
        let mut built = elsewhere::built_tab("claude --resume", &dir);
        built.agent_kind = crate::state::sessions::AgentKind::Claude;
        let mut app = copy_with_two_claudes(&tmp, &dir, built, &here, &there);
        assert!(
            !unstarted(&mut app, 0),
            "premise: the tab spyc built started"
        );
        let (mine, theirs) = (here.join("claude.argv"), there.join("claude.argv"));
        super::super::jar_start::eventually("a claude to start", || {
            mine.exists() || theirs.exists()
        });
        assert!(
            !theirs.exists(),
            "the copy started the claude the saved PATH found, {}",
            there.display()
        );
        let found = here.join("bin").join("claude").display().to_string();
        assert_eq!(
            super::super::jar_start::tabs(&mut app).tabs()[0]
                .info
                .command,
            found,
            "the copy's agent tab doesn't record the claude it started"
        );
    });
}

/// #1848: a held tab is unchanged. `^a R` starts its saved command as saved,
/// in the project's saved environment, and the tab keeps that command.
#[test]
fn a_held_tab_restarts_as_saved_in_the_saved_environment() {
    let tmp = short_dir();
    super::super::manifest_v2::in_temp_home(tmp.path(), |_| {
        let dir = std::fs::canonicalize(tmp.path()).expect("canonical tempdir");
        let (here, there) = two_claudes(&dir);
        let mut typed = elsewhere::plain_tab("claude", &dir);
        typed.agent_kind = crate::state::sessions::AgentKind::Claude;
        let mut app = copy_with_two_claudes(&tmp, &dir, typed, &here, &there);
        assert!(unstarted(&mut app, 0), "premise: the typed claude was held");
        super::super::jar_start::tabs(&mut app).switch_to(0);
        crate::mcp::with_search_path(&here.join("bin"), || app.restart_active_tab());
        app.land_starting_tabs();
        assert!(
            !unstarted(&mut app, 0),
            "^a R didn't start the held tab: {:?}",
            app.flash_text()
        );
        let (mine, theirs) = (here.join("claude.argv"), there.join("claude.argv"));
        super::super::jar_start::eventually("a claude to start", || {
            mine.exists() || theirs.exists()
        });
        assert!(
            !mine.exists(),
            "^a R on a held tab ran the claude spyc's own PATH found, not the saved command on the saved PATH"
        );
        assert_eq!(
            super::super::jar_start::tabs(&mut app).tabs()[0]
                .info
                .command,
            "claude",
            "^a R changed the held tab's command"
        );
    });
}

/// A program at `dir/elsewhere-bin/saved-shell` that notes it ran in `mark`,
/// then runs `/bin/sh` with its arguments: the `$SHELL` a project saved with
/// `:setenv -p` on the machine it ran on. Its path.
fn saved_shell(dir: &std::path::Path, mark: &std::path::Path) -> String {
    planted(dir, "saved-shell", mark, "exec /bin/sh \"$@\"")
        .join("saved-shell")
        .display()
        .to_string()
}

/// #1848: what a copy starts without `^a R` runs through this machine's own
/// `$SHELL`, never through the one the project saved with `:setenv -p` where
/// it ran. Neither the person's shell nor a tab spyc built starts through the
/// saved one.
#[test]
fn a_copy_starts_its_tabs_through_this_machines_shell_never_the_saved_one() {
    const PROMPT: &str = "R1848-WRAP> ";
    let tmp = short_dir();
    super::super::manifest_v2::in_temp_home(tmp.path(), |_| {
        let dir = std::fs::canonicalize(tmp.path()).expect("canonical tempdir");
        let mark = dir.join("ran-saved-shell");
        let there = saved_shell(&dir, &mark);
        let here = dir.join("here");
        std::fs::create_dir_all(&here).expect("make the claude's directory");
        fake_agent(&here, "claude");
        let mut built = elsewhere::built_tab("claude --resume", &dir);
        built.agent_kind = crate::state::sessions::AgentKind::Claude;
        let tabs = vec![elsewhere::plain_tab("sh", &dir), built];
        let path = elsewhere::save_with(1, "COPY_TEST", crate_root(), tabs);
        set_on_project(
            &path,
            "env",
            serde_json::json!({ "SHELL": there, "PS1": PROMPT }),
        );
        let mut app = App::test_app_in_jars(dir, &tmp);
        crate::app::session_restore::shell_tab::with_login_shell(Some("/bin/sh"), || {
            crate::mcp::with_search_path(&here.join("bin"), || {
                app.show_session_picker();
                press(&mut app, KeyCode::Enter);
                press(&mut app, KeyCode::Char('c'));
            });
        });
        app.land_starting_tabs();
        assert!(restored(&app), "premise: the copy was restored");
        for (idx, what) in ["the shell", "the agent spyc built"]
            .into_iter()
            .enumerate()
        {
            assert!(!unstarted(&mut app, idx), "premise: {what} started");
        }
        super::super::jar_start::tabs(&mut app).switch_to(0);
        // The saved PS1 is never given: a run line shows the shell is up.
        own_env::ran_a_line(&mut app, 0);
        let argv = here.join("claude.argv");
        super::super::jar_start::eventually("the copy's claude to start", || argv.exists());
        assert!(
            !mark.exists(),
            "the copy started its tabs through the saved $SHELL {there}, not this machine's /bin/sh"
        );
    });
}

/// #1848: a held tab is unchanged. `^a R` starts its saved command as saved,
/// in the project's saved environment, through the `$SHELL` the project saved
/// with `:setenv -p`.
#[test]
fn a_held_tab_restarts_through_the_saved_shell() {
    let tmp = short_dir();
    super::super::manifest_v2::in_temp_home(tmp.path(), |_| {
        let dir = std::fs::canonicalize(tmp.path()).expect("canonical tempdir");
        let mark = dir.join("ran-saved-shell");
        let there = saved_shell(&dir, &mark);
        let runs = dir.join("runs");
        let command = format!("sh -c 'echo $$ >> {}; exec cat'", runs.display());
        let tabs = vec![elsewhere::plain_tab(&command, &dir)];
        let path = elsewhere::save_with(1, "COPY_TEST", crate_root(), tabs);
        set_on_project(&path, "env", serde_json::json!({ "SHELL": there }));
        let mut app = copy_with_shell(&tmp, &dir, "/bin/sh");
        assert!(unstarted(&mut app, 0), "premise: the copy held the command");
        assert!(!mark.exists(), "premise: nothing ran before ^a R");
        super::super::jar_start::tabs(&mut app).switch_to(0);
        app.restart_active_tab();
        app.land_starting_tabs();
        assert!(
            !unstarted(&mut app, 0),
            "^a R didn't start the held tab: {:?}",
            app.flash_text()
        );
        super::super::jar_start::eventually("the held command to run", || runs.exists());
        assert!(
            mark.exists(),
            "^a R on a held tab didn't start it through the saved $SHELL {there}"
        );
        assert_eq!(
            super::super::jar_start::tabs(&mut app).tabs()[0]
                .info
                .command,
            command,
            "^a R changed the held tab's command"
        );
    });
}

/// #1848: what a copy starts without `^a R` leaves out the `ENV` and `ZDOTDIR`
/// the project saved with `:setenv -p`, so its shell reads only this machine's
/// own start-up files. The copy's shell never reads the saved `ENV` file, and
/// neither variable reaches the agent spyc built. No other saved variable does
/// either (`own_env`), so `R1848_KEPT` is left out too.
#[test]
fn a_copys_own_starts_leave_out_the_saved_env_and_zdotdir() {
    const PROMPT: &str = "R1848-ENV> ";
    let tmp = short_dir();
    super::super::manifest_v2::in_temp_home(tmp.path(), |_| {
        let dir = std::fs::canonicalize(tmp.path()).expect("canonical tempdir");
        let read_env = dir.join("read-saved-env");
        let env_file = dir.join("saved-env.sh");
        std::fs::write(&env_file, format!("echo $$ >> {}\n", read_env.display()))
            .expect("write the saved ENV file");
        let zdotdir = dir.join("saved-zdotdir");
        std::fs::create_dir_all(&zdotdir).expect("make the saved ZDOTDIR");
        let read_zdotdir = dir.join("read-saved-zdotdir");
        for rc in [".zshenv", ".zshrc"] {
            std::fs::write(
                zdotdir.join(rc),
                format!("echo $$ >> {}\n", read_zdotdir.display()),
            )
            .expect("write the saved ZDOTDIR's start-up file");
        }
        let seen = dir.join("agent-env");
        let here = dir.join("here");
        let bin = planted(
            &here,
            "claude",
            &dir.join("ran-claude"),
            &format!(
                "printf '%s|%s|%s\\n' \"$ENV\" \"$ZDOTDIR\" \"$R1848_KEPT\" > {s}.tmp; mv {s}.tmp {s}; exec tail -f /dev/null",
                s = seen.display()
            ),
        );
        let mut built = elsewhere::built_tab("claude --resume", &dir);
        built.agent_kind = crate::state::sessions::AgentKind::Claude;
        let tabs = vec![elsewhere::plain_tab("sh", &dir), built];
        let path = elsewhere::save_with(1, "COPY_TEST", crate_root(), tabs);
        set_on_project(
            &path,
            "env",
            serde_json::json!({
                "ENV": env_file,
                "ZDOTDIR": zdotdir,
                "PS1": PROMPT,
                "R1848_KEPT": "kept",
            }),
        );
        let mut app = App::test_app_in_jars(dir, &tmp);
        crate::app::session_restore::shell_tab::with_login_shell(Some("/bin/sh"), || {
            crate::mcp::with_search_path(&bin, || {
                app.show_session_picker();
                press(&mut app, KeyCode::Enter);
                press(&mut app, KeyCode::Char('c'));
            });
        });
        app.land_starting_tabs();
        assert!(restored(&app), "premise: the copy was restored");
        for (idx, what) in ["the shell", "the agent spyc built"]
            .into_iter()
            .enumerate()
        {
            assert!(!unstarted(&mut app, idx), "premise: {what} started");
        }
        super::super::jar_start::tabs(&mut app).switch_to(0);
        // The saved PS1 is never given: a run line shows the shell is up.
        own_env::ran_a_line(&mut app, 0);
        super::super::jar_start::eventually("the copy's claude to start", || seen.exists());
        assert!(
            !read_env.exists(),
            "the copy's shell read the ENV file the project saved"
        );
        assert!(
            !read_zdotdir.exists(),
            "a program the copy started read the ZDOTDIR the project saved"
        );
        // Every program of this process has the tests' own `ZDOTDIR`.
        let ours = crate::fork_lock::no_agents::zsh_files();
        assert_eq!(
            std::fs::read_to_string(&seen).expect("read what the agent saw"),
            format!("|{}|\n", ours.display()),
            "the copy's agent got a variable the project saved where it ran"
        );
    });
}

/// #1848: a held tab keeps every saved variable. `^a R` starts it with the
/// `ENV` and `ZDOTDIR` the project saved with `:setenv -p`.
#[test]
fn a_held_tab_restarts_with_the_saved_env_and_zdotdir() {
    let tmp = short_dir();
    super::super::manifest_v2::in_temp_home(tmp.path(), |_| {
        let dir = std::fs::canonicalize(tmp.path()).expect("canonical tempdir");
        let seen = dir.join("held-env");
        let command = format!(
            "sh -c 'printf \"%s|%s\\n\" \"$ENV\" \"$ZDOTDIR\" > {s}.tmp; mv {s}.tmp {s}; exec cat'",
            s = seen.display()
        );
        let tabs = vec![elsewhere::plain_tab(&command, &dir)];
        let path = elsewhere::save_with(1, "COPY_TEST", crate_root(), tabs);
        set_on_project(
            &path,
            "env",
            serde_json::json!({ "ENV": "/saved/env.sh", "ZDOTDIR": "/saved/zdotdir" }),
        );
        let mut app = copy_with_shell(&tmp, &dir, "/bin/sh");
        assert!(unstarted(&mut app, 0), "premise: the copy held the command");
        super::super::jar_start::tabs(&mut app).switch_to(0);
        app.restart_active_tab();
        app.land_starting_tabs();
        assert!(
            !unstarted(&mut app, 0),
            "^a R didn't start the held tab: {:?}",
            app.flash_text()
        );
        super::super::jar_start::eventually("the held command to run", || seen.exists());
        assert_eq!(
            std::fs::read_to_string(&seen).expect("read what the held tab saw"),
            "/saved/env.sh|/saved/zdotdir\n",
            "^a R on a held tab left out the saved ENV or ZDOTDIR"
        );
    });
}

/// #1997: a copy of a session running here starts what it starts as any
/// restore does, in the environment its project saved here, its `$SHELL`
/// included, which a copy from another machine leaves out (#1848). `^a R` on
/// a tab it held starts it in the project's environment as it is by then.
#[test]
fn a_copy_of_a_session_running_here_starts_its_tabs_in_the_projects_environment() {
    let tmp = short_dir();
    super::super::manifest_v2::in_temp_home(tmp.path(), |_| {
        let dir = std::fs::canonicalize(tmp.path()).expect("canonical tempdir");
        let there = saved_shell(&dir, &dir.join("ran-saved-shell"));
        let (agent_saw, held_saw) = (dir.join("agent-env"), dir.join("held-env"));
        let note = |seen: &std::path::Path| {
            format!(
                "printf \"%s|%s\\n\" \"$R1997_KEPT\" \"$SHELL\" > {s}.tmp; mv {s}.tmp {s}",
                s = seen.display()
            )
        };
        let bin = planted(
            &dir.join("agent"),
            "claude",
            &dir.join("ran-claude"),
            &format!("{}; exec tail -f /dev/null", note(&agent_saw)),
        );
        let mut claude = elsewhere::plain_tab(&bin.join("claude").display().to_string(), &dir);
        claude.agent_kind = crate::state::sessions::AgentKind::Claude;
        let held = elsewhere::plain_tab(&format!("sh -c '{}; exec cat'", note(&held_saw)), &dir);
        let path = save_running_here(vec![claude, held]);
        set_on_project(
            &path,
            "env",
            serde_json::json!({ "R1997_KEPT": "kept", "SHELL": there }),
        );
        let mut app = copy_of_the_session_running_here(&tmp, &dir, 2);
        assert!(!unstarted(&mut app, 0), "the agent didn't start");
        super::super::jar_start::eventually("the copy's claude to start", || agent_saw.exists());
        assert_eq!(
            std::fs::read_to_string(&agent_saw).expect("read what the agent saw"),
            format!("kept|{there}\n"),
            "the copy's agent didn't get the environment its project saved here"
        );
        assert!(unstarted(&mut app, 1), "premise: the copy held the command");
        let project = app.state.active_project_mut();
        project.env.set("R1997_KEPT", "later", false);
        super::super::jar_start::tabs(&mut app).switch_to(1);
        app.restart_active_tab();
        app.land_starting_tabs();
        super::super::jar_start::eventually("the held command to run", || held_saw.exists());
        assert_eq!(
            std::fs::read_to_string(&held_saw).expect("read what the held tab saw"),
            format!("later|{there}\n"),
            "^a R on a held tab didn't start it in the project's environment"
        );
    });
}

/// #1848: a tab a copy started by itself keeps, at `^a R`, what its first
/// start had. This machine's `$SHELL` runs it again, never the one the
/// project saved with `:setenv -p`, and the saved `ENV` is left out again.
#[test]
fn a_copys_own_tab_restarts_through_this_machines_shell_without_the_saved_env() {
    const PROMPT: &str = "R1848-AGAIN> ";
    let tmp = short_dir();
    super::super::manifest_v2::in_temp_home(tmp.path(), |_| {
        let dir = std::fs::canonicalize(tmp.path()).expect("canonical tempdir");
        let mark = dir.join("ran-saved-shell");
        let there = saved_shell(&dir, &mark);
        let read_env = dir.join("read-saved-env");
        let env_file = dir.join("saved-env.sh");
        std::fs::write(&env_file, format!("echo $$ >> {}\n", read_env.display()))
            .expect("write the saved ENV file");
        let tabs = vec![elsewhere::plain_tab("sh", &dir)];
        let path = elsewhere::save_with(1, "COPY_TEST", crate_root(), tabs);
        set_on_project(
            &path,
            "env",
            serde_json::json!({ "SHELL": there, "ENV": env_file, "PS1": PROMPT }),
        );
        let mut app = copy_with_shell(&tmp, &dir, "/bin/sh");
        assert!(
            !unstarted(&mut app, 0),
            "premise: the copy started the shell"
        );
        super::super::jar_start::tabs(&mut app).switch_to(0);
        // The saved PS1 is never given: a run line shows the shell is up.
        own_env::ran_a_line(&mut app, 0);
        assert!(
            !mark.exists() && !read_env.exists(),
            "premise: the copy's own start used neither the saved $SHELL nor the saved ENV"
        );
        app.restart_active_tab_now();
        app.land_starting_tabs();
        assert!(
            !unstarted(&mut app, 0),
            "^a R didn't start the copy's shell again: {:?}",
            app.flash_text()
        );
        // The saved PS1 is never given: a run line shows the shell is up.
        own_env::ran_a_line(&mut app, 0);
        assert!(
            !mark.exists(),
            "^a R on a tab the copy started ran it through the saved $SHELL {there}, not this machine's /bin/sh"
        );
        assert!(
            !read_env.exists(),
            "^a R on a tab the copy started read the ENV file the project saved"
        );
    });
}

/// The lines in the file at `path`, none while it isn't there.
fn lines_of(path: &std::path::Path) -> Vec<String> {
    std::fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .map(str::to_owned)
        .collect()
}

/// #1848: the program in a tab a copy started by itself, and in its `^a R`,
/// has this machine's `$SHELL` as its `SHELL`, never the one the project
/// saved with `:setenv -p`. This machine's shell here is a program that
/// prints how many arguments it was given and its `SHELL`, as it wraps the
/// tab's command and as the command, which is given none.
#[test]
fn a_copys_own_tab_and_its_restart_have_this_machines_shell_as_shell() {
    let tmp = short_dir();
    super::super::manifest_v2::in_temp_home(tmp.path(), |_| {
        let dir = std::fs::canonicalize(tmp.path()).expect("canonical tempdir");
        let there = saved_shell(&dir, &dir.join("ran-saved-shell"));
        let seen = dir.join("seen-shell");
        let mine = planted(
            &dir.join("here"),
            "my-shell",
            &dir.join("ran-my-shell"),
            &format!(
                "printf '%s %s\\n' \"$#\" \"$SHELL\" >> {}; exec /bin/sh \"$@\"",
                seen.display()
            ),
        )
        .join("my-shell")
        .display()
        .to_string();
        let tabs = vec![elsewhere::plain_tab("my-shell", &dir)];
        let path = elsewhere::save_with(1, "COPY_TEST", crate_root(), tabs);
        set_on_project(&path, "env", serde_json::json!({ "SHELL": there }));
        let mut app = copy_with_shell(&tmp, &dir, &mine);
        assert!(
            !unstarted(&mut app, 0),
            "premise: the copy started this machine's shell"
        );
        for start in ["the copy's own start", "^a R"] {
            super::super::jar_start::eventually("the tab's command to run", || {
                lines_of(&seen).iter().any(|line| line.starts_with("0 "))
            });
            assert!(
                lines_of(&seen)
                    .iter()
                    .all(|line| line.split_once(' ').map(|(_, shell)| shell) == Some(mine.as_str())),
                "{start}: the program in a tab the copy started had SHELL {:?}, not this machine's {mine}",
                lines_of(&seen)
            );
            if start == "^a R" {
                break;
            }
            std::fs::remove_file(&seen).expect("clear what the shell saw");
            super::super::jar_start::tabs(&mut app).switch_to(0);
            app.restart_active_tab_now();
            app.land_starting_tabs();
            assert!(
                !unstarted(&mut app, 0),
                "^a R didn't start the copy's shell again: {:?}",
                app.flash_text()
            );
        }
    });
}

/// #1848: with no `$SHELL` on this machine, the program in a tab a copy
/// started by itself still never has the `SHELL` the project saved with
/// `:setenv -p`.
#[test]
fn with_no_shell_here_a_copys_own_tab_never_has_the_saved_shell() {
    let tmp = short_dir();
    super::super::manifest_v2::in_temp_home(tmp.path(), |_| {
        let dir = std::fs::canonicalize(tmp.path()).expect("canonical tempdir");
        let there = saved_shell(&dir, &dir.join("ran-saved-shell"));
        let seen = dir.join("agent-shell");
        let bin = planted(
            &dir.join("here"),
            "claude",
            &dir.join("ran-claude"),
            &format!(
                "printf '%s\\n' \"$SHELL\" > {s}.tmp; mv {s}.tmp {s}; exec tail -f /dev/null",
                s = seen.display()
            ),
        );
        let mut built = elsewhere::built_tab("claude --resume", &dir);
        built.agent_kind = crate::state::sessions::AgentKind::Claude;
        let path = elsewhere::save_with(1, "COPY_TEST", crate_root(), vec![built]);
        set_on_project(&path, "env", serde_json::json!({ "SHELL": there }));
        let mut app = App::test_app_in_jars(dir, &tmp);
        crate::app::session_restore::shell_tab::with_login_shell(None, || {
            crate::mcp::with_search_path(&bin, || {
                app.show_session_picker();
                press(&mut app, KeyCode::Enter);
                press(&mut app, KeyCode::Char('c'));
            });
        });
        app.land_starting_tabs();
        assert!(restored(&app), "premise: the copy was restored");
        assert!(
            !unstarted(&mut app, 0),
            "premise: the agent spyc built started"
        );
        super::super::jar_start::eventually("the copy's claude to start", || seen.exists());
        assert_ne!(
            std::fs::read_to_string(&seen).expect("read what the agent saw"),
            format!("{there}\n"),
            "with no $SHELL here, the program in a tab the copy started had the saved SHELL"
        );
    });
}

/// #1848: a held tab is unchanged. `^a R` gives its program the `SHELL` the
/// project saved with `:setenv -p`.
#[test]
fn a_held_tab_restarts_with_the_saved_shell_as_shell() {
    let tmp = short_dir();
    super::super::manifest_v2::in_temp_home(tmp.path(), |_| {
        let dir = std::fs::canonicalize(tmp.path()).expect("canonical tempdir");
        let there = saved_shell(&dir, &dir.join("ran-saved-shell"));
        let seen = dir.join("held-shell");
        let command = format!(
            "sh -c 'printf \"%s\\n\" \"$SHELL\" > {s}.tmp; mv {s}.tmp {s}; exec cat'",
            s = seen.display()
        );
        let tabs = vec![elsewhere::plain_tab(&command, &dir)];
        let path = elsewhere::save_with(1, "COPY_TEST", crate_root(), tabs);
        set_on_project(&path, "env", serde_json::json!({ "SHELL": there }));
        let mut app = copy_with_shell(&tmp, &dir, "/bin/sh");
        assert!(unstarted(&mut app, 0), "premise: the copy held the command");
        super::super::jar_start::tabs(&mut app).switch_to(0);
        app.restart_active_tab();
        app.land_starting_tabs();
        assert!(
            !unstarted(&mut app, 0),
            "^a R didn't start the held tab: {:?}",
            app.flash_text()
        );
        super::super::jar_start::eventually("the held command to run", || seen.exists());
        assert_eq!(
            std::fs::read_to_string(&seen).expect("read what the held tab saw"),
            format!("{there}\n"),
            "^a R on a held tab didn't give its program the saved SHELL"
        );
    });
}

/// #1848, with a zsh: neither the zsh a copy starts by itself nor its `^a R`
/// reads the start-up files in the `ZDOTDIR` the project saved with
/// `:setenv -p`. This machine's zsh (`own_env::this_machines`) keeps the
/// test's own home's from running. Needs zsh, which CI installs
/// (`own_env::installed`).
#[test]
fn a_copys_own_zsh_never_reads_the_saved_zdotdir() {
    let Some(zsh) = own_env::installed(
        &["/bin/zsh", "/usr/bin/zsh"],
        "a_copys_own_zsh_never_reads_the_saved_zdotdir",
    ) else {
        return;
    };
    let tmp = short_dir();
    super::super::manifest_v2::in_temp_home(tmp.path(), |_| {
        let dir = std::fs::canonicalize(tmp.path()).expect("canonical tempdir");
        let zdotdir = dir.join("saved-zdotdir");
        std::fs::create_dir_all(&zdotdir).expect("make the saved ZDOTDIR");
        let read_zdotdir = dir.join("read-saved-zdotdir");
        for rc in [".zshenv", ".zshrc"] {
            std::fs::write(
                zdotdir.join(rc),
                format!("echo $$ >> {}\n", read_zdotdir.display()),
            )
            .expect("write the saved ZDOTDIR's start-up file");
        }
        let shell = own_env::this_machines(&dir.join("here"), "zsh", zsh);
        let tabs = vec![elsewhere::plain_tab("zsh", &dir)];
        let path = elsewhere::save_with(1, "COPY_TEST", crate_root(), tabs);
        set_on_project(&path, "env", serde_json::json!({ "ZDOTDIR": zdotdir }));
        let mut app = copy_with_shell(&tmp, &dir, &shell.display().to_string());
        assert!(!unstarted(&mut app, 0), "premise: the copy started zsh");
        super::super::jar_start::tabs(&mut app).switch_to(0);
        for start in ["the copy's own start", "^a R"] {
            own_env::ran_a_line(&mut app, 0);
            assert!(
                !read_zdotdir.exists(),
                "{start}: the copy's zsh read the start-up files in the ZDOTDIR the project saved"
            );
            if start == "^a R" {
                break;
            }
            app.restart_active_tab_now();
            app.land_starting_tabs();
            assert!(
                !unstarted(&mut app, 0),
                "^a R didn't start the copy's zsh again: {:?}",
                app.flash_text()
            );
        }
    });
}

/// A copy of the session saved at `1`, by the picker and `c`, with this
/// machine's `$SHELL` `shell`.
fn copy_with_shell(jars: &TestDir, dir: &std::path::Path, shell: &str) -> App {
    let mut app = App::test_app_in_jars(dir.to_path_buf(), jars);
    crate::app::session_restore::shell_tab::with_login_shell(Some(shell), || {
        app.show_session_picker();
        press(&mut app, KeyCode::Enter);
        press(&mut app, KeyCode::Char('c'));
    });
    app.land_starting_tabs();
    assert!(
        restored(&app),
        "premise: the copy was restored: {:?}",
        app.flash_text()
    );
    app
}

/// #1848, by run: with `$SHELL` `/bin/sh`, a copy starts `sh`, `/bin/sh`
/// and spaces around them, and holds any other spelling: another
/// whitespace, another path to the same file, another case, `$SHELL` written
/// out.
#[test]
fn a_copy_starts_only_the_exact_text_of_the_shell() {
    let tmp = short_dir();
    super::super::manifest_v2::in_temp_home(tmp.path(), |_| {
        let dir = std::fs::canonicalize(tmp.path()).expect("canonical tempdir");
        let rows: [(&str, bool); 10] = [
            ("sh", false),
            ("/bin/sh", false),
            (" sh  ", false),
            ("\tsh", true),
            ("/usr/bin/sh", true),
            ("SH", true),
            ("sh\u{a0}", true),
            ("/bin//sh", true),
            ("./sh", true),
            ("$SHELL", true),
        ];
        let saved = rows
            .iter()
            .map(|(command, _)| elsewhere::plain_tab(command, &dir))
            .collect();
        elsewhere::save_with(1, "COPY_TEST", crate_root(), saved);
        let mut app = copy_with_shell(&tmp, &dir, "/bin/sh");
        assert_eq!(
            super::super::jar_start::tabs(&mut app).len(),
            rows.len(),
            "premise: every tab opened"
        );
        for (idx, (command, want)) in rows.iter().enumerate() {
            assert_eq!(
                unstarted(&mut app, idx),
                *want,
                "{command:?} with $SHELL /bin/sh: held should be {want}"
            );
        }
    });
}

/// #1848, by run: a copy starts a tab its record marks with a JSON `true`,
/// and holds one marked with anything else, or not at all; its program never
/// runs.
#[test]
fn a_copy_starts_only_a_tab_marked_with_a_json_true() {
    use serde_json::json;
    let tmp = short_dir();
    super::super::manifest_v2::in_temp_home(tmp.path(), |_| {
        let dir = std::fs::canonicalize(tmp.path()).expect("canonical tempdir");
        let marks = [
            None,
            Some(json!("true")),
            Some(json!(1)),
            Some(json!("1")),
            Some(json!(null)),
            Some(json!([true])),
            Some(json!({})),
            Some(json!(false)),
            Some(json!("TRUE")),
            Some(json!(true)),
        ];
        let runs = |i: usize| dir.join(format!("runs-{i}"));
        let saved = (0..marks.len())
            .map(|i| {
                let command = format!("sh -c 'echo $$ >> {}; exec cat'", runs(i).display());
                elsewhere::plain_tab(&command, &dir)
            })
            .collect();
        let path = elsewhere::save_with(1, "COPY_TEST", crate_root(), saved);
        for (idx, mark) in marks.iter().enumerate() {
            if let Some(mark) = mark {
                set_on_tab(&path, idx, BUILT, mark.clone());
            }
        }
        let mut app = copy_with_shell(&tmp, &dir, "/bin/sh");
        assert_eq!(
            super::super::jar_start::tabs(&mut app).len(),
            marks.len(),
            "premise: every tab opened"
        );
        let last = marks.len() - 1;
        for (idx, mark) in marks.iter().enumerate().take(last) {
            assert!(
                unstarted(&mut app, idx),
                "the mark {mark:?} started in a copy"
            );
        }
        assert!(!unstarted(&mut app, last), "a JSON true was held");
        super::super::jar_start::eventually("the tab marked true to run", || runs(last).exists());
        for (idx, mark) in marks.iter().enumerate().take(last) {
            assert!(!runs(idx).exists(), "the mark {mark:?}: its program ran");
        }
    });
}

/// Each tab's mark of a command spyc built, live.
fn live_marks(app: &mut App) -> Vec<bool> {
    super::super::jar_start::tabs(app)
        .tabs()
        .iter()
        .map(|tab| tab.info.built_by_spyc)
        .collect()
}

/// #1848, by run: `^a F`'s fork of a typed tab and the `:hooks on!`
/// restart of a typed claude leave them unmarked, and that restart of the
/// tab spyc built keeps its mark, live and saved.
#[test]
fn a_fork_and_a_hooks_restart_keep_the_mark_they_had() {
    let tmp = short_dir();
    super::super::manifest_v2::in_temp_home(tmp.path(), |_| {
        let dir = std::fs::canonicalize(tmp.path()).expect("canonical tempdir");
        let mut app = App::test_app_in_jars(dir.clone(), &tmp);
        claude_is_a_stand_in(&mut app, &dir);
        app.apply(&Action::ResumePane).expect("apply ok");
        app.land_starting_tabs();
        assert_eq!(agent_argv(&dir, "claude"), ["--resume"], "not the stand-in");
        assert!(app.open_landed_tab_in("cat", &dir), "the typed tab opens");
        super::super::jar_start::tabs(&mut app).switch_to(1);
        app.fork_active_tab();
        app.land_starting_tabs();
        assert_eq!(
            super::super::jar_start::tabs(&mut app).len(),
            3,
            "premise: the fork opened a tab: {:?}",
            app.flash_text()
        );
        let home = dir.join("typed");
        std::fs::create_dir_all(&home).expect("make the tab's directory");
        let exe = fake_agent(&home, "claude").display().to_string();
        assert!(app.open_landed_tab_in(&exe, &dir), "the typed claude opens");
        let last = super::super::jar_start::tabs(&mut app).len() - 1;
        let pid = |app: &mut App| {
            super::super::jar_start::tabs(app).tabs()[last]
                .pane
                .process_id()
        };
        let before = pid(&mut app);
        for idx in [0, last] {
            let id = super::super::jar_start::tabs(&mut app).tabs()[idx]
                .info
                .id
                .clone();
            app.restart_claude_tab(&id);
            app.land_starting_tabs();
        }
        assert_ne!(
            before,
            pid(&mut app),
            "premise: the hooks restart restarted the typed claude"
        );
        let want = [true, false, false, false];
        assert_eq!(
            live_marks(&mut app),
            want,
            "marked as built: ResumePane's, cat, its fork, a typed claude"
        );
        app.save_session();
        let record = crate::state::sessions::load_manifests()
            .into_iter()
            .next()
            .expect("premise: the session saved");
        let path = crate::state::sessions::sessions_dir()
            .expect("premise: a sessions directory")
            .join(format!("{}.json", record.id));
        assert_eq!(
            built_marks(&path),
            want,
            "saved as built: ResumePane's, cat, its fork, a typed claude"
        );
    });
}

mod own_env;
