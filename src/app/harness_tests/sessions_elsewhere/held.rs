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
    super::super::jar_start::shows(app, &format!("may still run on {}", elsewhere::HOST));
    super::super::jar_start::shows(app, "^a R starts it");
    assert!(!ran.exists(), "{how}: the program ran");
}

/// The copy's own record, saved by the copy, its pid then ended: what a copy
/// that quit, or crashed after an autosave, leaves.
fn copys_record_left(
    dir: &std::path::Path,
    ran: &std::path::Path,
) -> crate::state::sessions::Manifest {
    let mut app = copy_with_a_shell_a_command_and_an_agent(dir, ran);
    assert!(
        unstarted(&mut app, HELD),
        "premise: the copy held the program back"
    );
    app.save_session();
    let path = copys_record_path();
    elsewhere::set(&path, "name", "COPY_OWN".into());
    drop(app);
    record_at(&path)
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
    let tmp = tempfile::tempdir().expect("tempdir");
    super::super::manifest_v2::in_temp_home(tmp.path(), |_| {
        let dir = std::fs::canonicalize(tmp.path()).expect("canonical tempdir");
        let ran = dir.join("ran");
        let record = copys_record_left(&dir, &ran);
        assert!(
            record.saved_where().is_none() && !record.running(),
            "premise: the copy's record is this table's, its spyc gone"
        );
        let mut again = App::test_app(dir);
        let _ = again.restore_or_ask(record);
        assert!(restored(&again), "premise: the copy's record restored");
        still_held(&mut again, &ran, "-r of the copy's own record");
    });
}

/// The session jar's own restore of the copy's record (the copy's `^d`).
#[test]
fn a_session_jars_own_restore_of_a_copys_record_keeps_its_held_program_unstarted() {
    let tmp = tempfile::tempdir().expect("tempdir");
    super::super::manifest_v2::in_temp_home(tmp.path(), |_| {
        let dir = std::fs::canonicalize(tmp.path()).expect("canonical tempdir");
        let ran = dir.join("ran");
        let _ = copys_record_left(&dir, &ran);
        let mut again = App::test_app(dir.clone());
        again.runtime.own_jar = Some(crate::pane::jar::session::OwnJar::named(
            "COPY_OWN",
            dir.join("COPY_OWN.sock"),
        ));
        let _ = again.restore_own_session_here();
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
    dir: &std::path::Path,
    ran: &std::path::Path,
) -> (App, state::ProjectId, state::ProjectId) {
    let mut app = copy_with_a_shell_a_command_and_an_agent(dir, ran);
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
    let tmp = tempfile::tempdir().expect("tempdir");
    super::super::manifest_v2::in_temp_home(tmp.path(), |_| {
        let dir = std::fs::canonicalize(tmp.path()).expect("canonical tempdir");
        let ran = dir.join("ran");
        let (mut app, copy, q) = copy_beside_another(&dir, &ran);
        app.remove_test_project(copy);
        // Space j lists no project where a running session has one open, and
        // the original counts as running: its record goes first.
        let original = crate::state::sessions::sessions_dir()
            .expect("premise: a sessions directory")
            .join("1.json");
        std::fs::remove_file(&original).expect("premise: the original's record");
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
        assert_ne!(
            app.state.active,
            q,
            "premise: the copy's project reopened: {:?}",
            app.flash_text()
        );
        assert!(restored(&app), "premise: it is the copy's project");
        still_held(&mut app, &ran, "Space j's reopen of the copy's project");
    });
}

/// `:detach project` of the copy's project, then `:attach project` taking
/// the session it moved to.
#[test]
fn a_copys_project_attached_keeps_its_held_program_unstarted() {
    let tmp = tempfile::tempdir().expect("tempdir");
    super::super::manifest_v2::in_temp_home(tmp.path(), |_| {
        let dir = std::fs::canonicalize(tmp.path()).expect("canonical tempdir");
        let ran = dir.join("ran");
        let (mut app, copy, q) = copy_beside_another(&dir, &ran);
        let given = app.moved_manifest(copy, "GIVEN_AWAY");
        app.forget_project(copy, "moved");
        crate::state::sessions::save_session_durably(&given)
            .expect("premise: the moved session saves");
        app.take_session("GIVEN_AWAY", &given);
        assert_ne!(
            app.state.active,
            q,
            "premise: the copy's project opened: {:?}",
            app.flash_text()
        );
        assert!(restored(&app), "premise: it is the copy's project");
        still_held(&mut app, &ran, ":attach project of the copy's project");
    });
}

/// `:attach tab` taking the copy's tabs into the project in view.
#[test]
fn a_copys_tabs_attached_keep_the_held_program_unstarted() {
    let tmp = tempfile::tempdir().expect("tempdir");
    super::super::manifest_v2::in_temp_home(tmp.path(), |_| {
        let dir = std::fs::canonicalize(tmp.path()).expect("canonical tempdir");
        let ran = dir.join("ran");
        let (mut app, copy, q) = copy_beside_another(&dir, &ran);
        let project = app.closed_snapshot(copy).project;
        let given = app.session_of(project, &std::collections::HashSet::new(), "GIVEN_TABS");
        app.forget_project(copy, "moved");
        crate::state::sessions::save_session_durably(&given)
            .expect("premise: the moved session saves");
        app.take_tabs("GIVEN_TABS", &given);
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
/// restore of the copy's record starts it.
#[test]
fn a_held_program_started_by_a_restart_is_started_by_a_later_restore() {
    let tmp = tempfile::tempdir().expect("tempdir");
    super::super::manifest_v2::in_temp_home(tmp.path(), |_| {
        let dir = std::fs::canonicalize(tmp.path()).expect("canonical tempdir");
        let ran = dir.join("ran");
        let mut app = copy_with_a_shell_a_command_and_an_agent(&dir, &ran);
        super::super::jar_start::tabs(&mut app).switch_to(HELD);
        assert!(
            unstarted(&mut app, HELD),
            "premise: the copy held the program back"
        );
        app.restart_active_tab();
        super::super::jar_start::eventually("the program to run", || ran.exists());
        app.save_session();
        let path = copys_record_path();
        drop(app);
        std::fs::remove_file(&ran).expect("premise: the program noted it ran");
        let record = record_at(&path);
        let mut again = App::test_app(dir);
        let _ = again.restore_or_ask(record);
        assert!(restored(&again), "premise: the copy's record restored");
        assert!(
            !unstarted(&mut again, HELD),
            "a program ^a R started was held back again"
        );
        super::super::jar_start::eventually("the program to run again", || ran.exists());
    });
}

/// The owner's ruling of the night of 2026-12-13 on #1848: in a copy, a
/// wrapper that runs an agent (a plain program with an agent hint) is held
/// back like any program, and so is an agent whose own command resumes a
/// conversation, which the original may still be in. Each says why, and
/// `^a R` starts it.
#[test]
fn a_copy_holds_back_a_wrapped_agent_and_an_agent_resuming_a_conversation() {
    let tmp = tempfile::tempdir().expect("tempdir");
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
                elsewhere::plain_tab("sh", &dir),
                wrapper,
                continuing,
                resuming,
            ],
        );
        let mut app = App::test_app(dir);
        app.show_session_picker();
        press(&mut app, KeyCode::Enter);
        press(&mut app, KeyCode::Char('c'));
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
            super::super::jar_start::shows(
                &mut app,
                &format!("may still run on {}", elsewhere::HOST),
            );
        }
        assert!(!wrapped.exists(), "the wrapper ran");
        super::super::jar_start::tabs(&mut app).switch_to(1);
        app.restart_active_tab();
        super::super::jar_start::eventually("the wrapper to run", || wrapped.exists());
    });
}

/// #1848, failing closed, by run: in a copy, a claude whose resume flag only
/// the shell's expansion shows (the refuter's `claude $R1848_FLAGS`, the flag
/// here the variable's default so the test needs no environment), and one
/// spelling it in a form the strippers don't know (`claude --resume=ID`),
/// are held back, saying why. A fresh claude beside them still starts.
#[test]
fn a_copy_holds_back_an_agent_resuming_through_an_expansion_or_another_spelling() {
    let tmp = tempfile::tempdir().expect("tempdir");
    super::super::manifest_v2::in_temp_home(tmp.path(), |_| {
        let dir = std::fs::canonicalize(tmp.path()).expect("canonical tempdir");
        let claude_in = |sub: &str, args: &str| {
            let home = dir.join(sub);
            std::fs::create_dir_all(&home).expect("make the tab's directory");
            let exe = fake_agent(&home, "claude");
            let mut tab = elsewhere::plain_tab(&format!("{} {args}", exe.display()), &dir);
            tab.agent_kind = crate::state::sessions::AgentKind::Claude;
            tab
        };
        let held = [
            ("claude ${R1848_FLAGS:---continue}", "expanded"),
            ("claude --resume=ID", "spelled"),
        ];
        let expanded = claude_in(held[0].1, "${R1848_FLAGS:---continue}");
        let spelled = claude_in(held[1].1, &format!("--resume={CONVERSATION}"));
        let fresh = claude_in("fresh", "--model opus");
        elsewhere::save_with(
            1,
            "COPY_TEST",
            crate_root(),
            vec![elsewhere::plain_tab("sh", &dir), expanded, spelled, fresh],
        );
        let mut app = App::test_app(dir.clone());
        app.show_session_picker();
        press(&mut app, KeyCode::Enter);
        press(&mut app, KeyCode::Char('c'));
        assert!(restored(&app), "premise: the copy was restored");
        assert_eq!(
            super::super::jar_start::tabs(&mut app).len(),
            4,
            "premise: every tab opened"
        );
        assert!(!unstarted(&mut app, 0), "the shell didn't start");
        assert!(!unstarted(&mut app, 3), "a fresh claude was held back");
        assert_eq!(
            agent_argv(&dir.join("fresh"), "claude"),
            ["--model", "opus"],
            "premise: the fresh claude started as written"
        );
        for (idx, (what, sub)) in held.iter().enumerate().map(|(i, case)| (i + 1, case)) {
            if !unstarted(&mut app, idx) {
                let argv = agent_argv(&dir.join(sub), "claude");
                panic!(
                    "{what} started in a copy, as claude {argv:?}, in the conversation the original may still be in"
                );
            }
            super::super::jar_start::tabs(&mut app).switch_to(idx);
            super::super::jar_start::shows(&mut app, "this is a copy");
            super::super::jar_start::shows(
                &mut app,
                &format!("may still run on {}", elsewhere::HOST),
            );
            super::super::jar_start::shows(&mut app, "^a R starts it");
        }
    });
}

/// #1848, the refuter's third round, by run: in a copy, an agent given a
/// first prompt (`claude /resume`, `claude /resume ID`, `claude -- /resume`,
/// `agy /resume`, `zot /resume`), `claude --teleport ID`, and a claude
/// behind a leading assignment are held back, saying why. A fresh claude
/// whose flags take values still starts as written.
#[test]
fn a_copy_holds_back_an_agent_given_a_prompt_a_teleport_or_an_assignment() {
    use crate::state::sessions::AgentKind::{self, Agy, Claude, Zot};
    let tmp = tempfile::tempdir().expect("tempdir");
    super::super::manifest_v2::in_temp_home(tmp.path(), |_| {
        let dir = std::fs::canonicalize(tmp.path()).expect("canonical tempdir");
        let agent_in = |sub: &str, name: &str, kind: AgentKind, words: &str| {
            let home = dir.join(sub);
            std::fs::create_dir_all(&home).expect("make the tab's directory");
            let exe = fake_agent(&home, name).display().to_string();
            let mut tab = elsewhere::plain_tab(&words.replace("EXE", &exe), &dir);
            tab.agent_kind = kind;
            tab
        };
        let teleport = format!("EXE --teleport {CONVERSATION}");
        let resume_id = format!("EXE /resume {CONVERSATION}");
        let held = [
            (
                "claude /resume",
                "resume",
                "claude",
                Claude,
                "EXE /resume",
            ),
            (
                "claude /resume ID",
                "resume-id",
                "claude",
                Claude,
                resume_id.as_str(),
            ),
            (
                "claude --teleport ID",
                "teleport",
                "claude",
                Claude,
                teleport.as_str(),
            ),
            (
                "claude -- /resume",
                "after-dashes",
                "claude",
                Claude,
                "EXE -- /resume",
            ),
            ("agy /resume", "agy", "agy", Agy, "EXE /resume"),
            ("zot /resume", "zot", "zot", Zot, "EXE /resume"),
            (
                "R1848=1 claude",
                "assigned",
                "claude",
                Claude,
                "R1848=1 EXE",
            ),
        ];
        let mut saved_tabs = vec![elsewhere::plain_tab("sh", &dir)];
        for (_, sub, name, kind, words) in held {
            saved_tabs.push(agent_in(sub, name, kind, words));
        }
        let fresh = "EXE --model opus --permission-mode plan";
        saved_tabs.push(agent_in("fresh", "claude", Claude, fresh));
        elsewhere::save_with(1, "COPY_TEST", crate_root(), saved_tabs);
        let mut app = App::test_app(dir.clone());
        app.show_session_picker();
        press(&mut app, KeyCode::Enter);
        press(&mut app, KeyCode::Char('c'));
        assert!(restored(&app), "premise: the copy was restored");
        assert_eq!(
            super::super::jar_start::tabs(&mut app).len(),
            held.len() + 2,
            "premise: every tab opened"
        );
        assert!(!unstarted(&mut app, 0), "the shell didn't start");
        assert!(
            !unstarted(&mut app, held.len() + 1),
            "a fresh claude was held back"
        );
        assert_eq!(
            agent_argv(&dir.join("fresh"), "claude"),
            ["--model", "opus", "--permission-mode", "plan"],
            "premise: the fresh claude started as written"
        );
        for (idx, (what, sub, name, ..)) in held.iter().enumerate().map(|(i, case)| (i + 1, case)) {
            if !unstarted(&mut app, idx) {
                let argv = agent_argv(&dir.join(sub), name);
                panic!(
                    "{what} started in a copy, as {name} {argv:?}, in a conversation the original may still be in"
                );
            }
            super::super::jar_start::tabs(&mut app).switch_to(idx);
            super::super::jar_start::shows(&mut app, "this is a copy");
            super::super::jar_start::shows(
                &mut app,
                &format!("may still run on {}", elsewhere::HOST),
            );
            super::super::jar_start::shows(&mut app, "^a R starts it");
        }
    });
}

/// The owner's ruling of late night 2026-12-13 on #1848: `^a R` on a held
/// agent tab starts the saved command exactly, argument for argument, for
/// each agent (a codex tab included), and the tab's notice says what that
/// does; the copy's save keeps the held command as it was.
#[test]
fn a_held_agent_tab_restarts_as_its_saved_command_argument_for_argument() {
    use crate::state::sessions::AgentKind::{Agy, Claude, Codex, Zot};
    let tmp = tempfile::tempdir().expect("tempdir");
    super::super::manifest_v2::in_temp_home(tmp.path(), |_| {
        let dir = std::fs::canonicalize(tmp.path()).expect("canonical tempdir");
        let session = dir.join("s.jsonl");
        let agents = [
            ("claude", Claude, format!("-r {CONVERSATION}")),
            ("codex", Codex, format!("resume {CONVERSATION}")),
            ("agy", Agy, format!("--conversation {CONVERSATION}")),
            ("zot", Zot, format!("--session {}", session.display())),
        ];
        let mut saved_tabs = vec![elsewhere::plain_tab("sh", &dir)];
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
        let mut app = App::test_app(dir.clone());
        app.show_session_picker();
        press(&mut app, KeyCode::Enter);
        press(&mut app, KeyCode::Char('c'));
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
            super::super::jar_start::shows(&mut app, "continues a conversation");
            super::super::jar_start::shows(&mut app, "A fresh agent is a new tab");
            app.restart_active_tab();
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

/// The owner's ruling of 2026-12-14 on #1848: a copy holds every command
/// spyc didn't build itself, whatever its words: a claude the user typed,
/// with arguments or without, a wrapper, and a tab whose record doesn't say
/// spyc built it, an older save's or one marked with anything but `true`,
/// even when its words are the very ones spyc builds. Each says why. A tab
/// whose record says spyc built its command starts fresh.
#[test]
fn a_copy_holds_every_command_spyc_didnt_build_and_starts_what_it_did() {
    let tmp = tempfile::tempdir().expect("tempdir");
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
        let mut app = App::test_app(dir.clone());
        app.show_session_picker();
        press(&mut app, KeyCode::Enter);
        press(&mut app, KeyCode::Char('c'));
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
            super::super::jar_start::shows(
                &mut app,
                &format!("may still run on {}", elsewhere::HOST),
            );
            super::super::jar_start::shows(&mut app, "^a R starts it");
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
    let tmp = tempfile::tempdir().expect("tempdir");
    super::super::manifest_v2::in_temp_home(tmp.path(), |_| {
        let dir = std::fs::canonicalize(tmp.path()).expect("canonical tempdir");
        let mut app = App::test_app(dir.clone());
        app.apply(&Action::ResumePane).expect("apply ok");
        assert!(app.open_pane_tab_in("cat", &dir), "the typed tab opens");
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
        drop(app);
        elsewhere::set(&path, "pid", elsewhere::ended_pid().into());
        let mut again = App::test_app(dir);
        let _ = again.restore_or_ask(record_at(&path));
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
