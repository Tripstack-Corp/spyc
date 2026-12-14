//! #1848: a session saved on another process table sharing this home (a
//! container beside this one on the same kernel, or another machine), at
//! `spyc -r` and at a session jar's own restore.

use super::*;
use crate::state::sessions::elsewhere;

/// Where the saved project was: the crate root, where the test process runs,
/// since a restore `chdir`s the whole process (#576).
fn crate_root() -> &'static std::path::Path {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
}

fn press(app: &mut App, code: KeyCode) {
    let _ = app.handle_key(KeyEvent::new(code, KeyModifiers::empty()));
}

/// The text of the line under the open picker's cursor.
fn cursored_line(app: &App) -> String {
    let view = app
        .view
        .project()
        .pager
        .as_ref()
        .expect("the picker is open");
    let cursor = view.picker_cursor.expect("a picker has a cursor");
    view.lines[cursor].to_string()
}

/// Whether the session saved elsewhere came back: its project's pane height.
fn restored(app: &App) -> bool {
    app.state.active_project().pane.pane_height_pct == elsewhere::PANE_PCT
}

/// The `-r` picker's row for a session saved elsewhere names the host it
/// last ran on.
#[test]
fn the_picker_names_where_a_session_saved_elsewhere_ran() {
    let tmp = tempfile::tempdir().expect("tempdir");
    crate::state::with_state_root(tmp.path(), || {
        elsewhere::save(1, "ELSEWHERE_TEST", crate_root());
        let mut app = App::test_app(tmp.path().to_path_buf());
        app.show_session_picker();
        let row = cursored_line(&app);
        assert!(
            row.contains("ELSEWHERE_TEST"),
            "premise: the cursor is on its row: {row}"
        );
        assert!(
            row.contains(elsewhere::HOST),
            "its row doesn't say where it ran: {row}"
        );
    });
}

/// `spyc -r` restores a session saved elsewhere only on a choice: `Enter`
/// or its number asks, `c` restores a copy, and an answer that is neither
/// that nor `t`, `y` too, restores nothing.
#[test]
fn a_session_saved_elsewhere_is_restored_only_on_a_choice() {
    let tmp = tempfile::tempdir().expect("tempdir");
    crate::state::with_state_root(tmp.path(), || {
        elsewhere::save(1, "ELSEWHERE_TEST", crate_root());
        let answers: [&[KeyCode]; 5] = [
            &[KeyCode::Enter, KeyCode::Enter],
            &[KeyCode::Enter, KeyCode::Char('n')],
            &[KeyCode::Enter, KeyCode::Esc],
            &[KeyCode::Enter, KeyCode::Char('y')],
            &[KeyCode::Char('1'), KeyCode::Enter],
        ];
        for keys in answers {
            let mut app = App::test_app(tmp.path().to_path_buf());
            assert!(!restored(&app), "premise: a new spyc's pane height differs");
            app.show_session_picker();
            for &code in keys {
                press(&mut app, code);
            }
            assert!(!restored(&app), "restored without a choice, after {keys:?}");
        }
        let mut app = App::test_app(tmp.path().to_path_buf());
        app.show_session_picker();
        press(&mut app, KeyCode::Enter);
        press(&mut app, KeyCode::Char('c'));
        assert!(restored(&app), "choosing a copy didn't restore it");
    });
}

/// A session jar's own restore has no one to ask: it refuses a session
/// saved elsewhere, and says where it ran.
#[test]
fn a_session_jars_own_restore_refuses_a_session_saved_elsewhere() {
    let tmp = tempfile::tempdir().expect("tempdir");
    crate::state::with_state_root(tmp.path(), || {
        elsewhere::save(1, "ELSEWHERE_TEST", crate_root());
        let mut app = App::test_app(tmp.path().to_path_buf());
        app.runtime.own_jar = Some(crate::pane::jar::session::OwnJar::named(
            "ELSEWHERE_TEST",
            tmp.path().join("ELSEWHERE_TEST.sock"),
        ));
        let _ = app.restore_own_session_here();
        assert!(!restored(&app), "restored with no one there to say yes");
        let said = app.flash_text().unwrap_or_default();
        assert!(
            said.contains(elsewhere::HOST),
            "the refusal doesn't say where it ran: {said:?}"
        );
    });
}

/// A restore of a session saved elsewhere makes this spyc's own copy: the
/// other spyc's saved file and its token stay as it wrote them.
#[test]
fn a_restore_of_a_session_saved_elsewhere_is_this_spycs_own_copy() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = tempfile::tempdir().expect("tempdir");
    crate::state::with_state_root(tmp.path(), || {
        let saved = elsewhere::save(1, "ELSEWHERE_TEST", crate_root());
        let before = std::fs::read(&saved).expect("read the saved session");
        let tokens = tmp.path().join("jar-tokens");
        std::fs::create_dir(&tokens).expect("make jar-tokens");
        std::fs::set_permissions(&tokens, std::fs::Permissions::from_mode(0o700))
            .expect("close jar-tokens");
        let token = tokens.join("ELSEWHERE_TEST");
        std::fs::write(&token, b"the other spyc's token").expect("write its token");
        let manifest = crate::state::sessions::load_manifests()
            .into_iter()
            .find(|m| m.id == 1)
            .expect("premise: `-r` reads the session");
        let mut app = App::test_app(tmp.path().to_path_buf());
        let _ = app.restore_session(&manifest);
        assert!(restored(&app), "premise: the session was restored");
        assert_ne!(
            app.state.session_id,
            Some(1),
            "the restore took the other spyc's session file for its own"
        );
        app.save_session();
        assert_eq!(
            std::fs::read(&saved).expect("read the saved session"),
            before,
            "the other spyc's saved session was rewritten"
        );
        assert_eq!(
            std::fs::read(&token).expect("read its token"),
            b"the other spyc's token",
            "the other spyc's token was rewritten"
        );
    });
}

/// A restore of a session saved elsewhere starts its tabs as this spyc's
/// own, a program's once `^a R` starts it: the jar token the other spyc
/// keeps for a tab, by the tab's id, stays as it wrote it.
#[test]
fn a_restore_of_a_session_saved_elsewhere_leaves_its_tabs_jar_token() {
    let dir = super::jar_start::short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = super::jar_start::jar_app(
            dir.path(),
            super::jar_start::built_jar(),
            std::time::Duration::from_secs(5),
        );
        let place = app.runtime.jar_place.clone().expect("jars are on");
        let id = "0190f000-1848-7000-8000-000000001848";
        let socket = place.socket(id);
        elsewhere::save_with(
            1,
            "ELSEWHERE_TEST",
            crate_root(),
            vec![elsewhere::tab("cat", crate_root(), id, &socket)],
        );
        let token = elsewhere::token(&place.tokens, &socket, b"the other spyc's token");
        let manifest = crate::state::sessions::load_manifests()
            .into_iter()
            .find(|m| m.id == 1)
            .expect("premise: `-r` reads the session");
        let _ = app.restore_session(&manifest);
        assert!(restored(&app), "premise: the session was restored");
        assert!(unstarted(&mut app, 0), "premise: a copy starts no program");
        app.restart_active_tab();
        super::jar_start::land(&mut app);
        assert!(
            super::jar_start::tabs(&mut app)
                .active()
                .jar_socket()
                .is_some(),
            "premise: the tab runs in a jar"
        );
        assert_eq!(
            std::fs::read(&token).expect("read its token"),
            b"the other spyc's token",
            "the other spyc's tab jar token was rewritten"
        );
    });
}

/// Whether the active project's tab at `idx` has no program: a stand-in,
/// ended as never started. Read off its exit at once, which a tab whose
/// program runs has none of.
fn unstarted(app: &mut App, idx: usize) -> bool {
    let pane = &mut super::jar_start::tabs(app).tabs_mut()[idx].pane;
    pane.try_harvest_exit_status();
    let status = pane.exit_status();
    status.is_some_and(|status| status.signal() == Some("not started"))
}

/// A copy of a session saved elsewhere holding a shell tab, a tab running
/// a program that notes it ran in `ran`, and a codex tab, in that order,
/// restored by its `c`. spyc built the shell's and the codex's commands
/// (#1848), not the program's.
fn copy_with_a_shell_a_command_and_an_agent(dir: &std::path::Path, ran: &std::path::Path) -> App {
    let codex = fake_agent(dir, "codex");
    elsewhere::save_with(
        1,
        "COPY_TEST",
        crate_root(),
        vec![
            elsewhere::built_tab("sh", dir),
            elsewhere::plain_tab(&format!("sh -c 'touch {}; exec cat'", ran.display()), dir),
            crate::state::sessions::SavedTab {
                built_by_spyc: true,
                ..elsewhere::codex_tab(&codex, dir, CONVERSATION)
            },
        ],
    );
    let mut app = App::test_app(dir.to_path_buf());
    app.show_session_picker();
    press(&mut app, KeyCode::Enter);
    press(&mut app, KeyCode::Char('c'));
    assert!(restored(&app), "premise: the copy was restored");
    assert_eq!(
        super::jar_start::tabs(&mut app).len(),
        3,
        "premise: every tab opened"
    );
    app
}

/// The owner's ruling of 2026-12-13 on #1848: a copy of a session saved
/// elsewhere starts the user's shell, and its agents fresh, but no tab's own
/// program, which may still run where the session was saved. That tab says
/// so, and that `^a R` starts it.
#[test]
fn a_copy_of_a_session_saved_elsewhere_starts_its_shell_and_agent_but_no_command() {
    let tmp = tempfile::tempdir().expect("tempdir");
    super::manifest_v2::in_temp_home(tmp.path(), |_| {
        let dir = std::fs::canonicalize(tmp.path()).expect("canonical tempdir");
        let ran = dir.join("ran");
        let mut app = copy_with_a_shell_a_command_and_an_agent(&dir, &ran);
        assert!(!unstarted(&mut app, 0), "the shell didn't start");
        assert!(unstarted(&mut app, 1), "the command started");
        assert!(!unstarted(&mut app, 2), "the agent didn't start");
        assert!(
            !agent_argv(&dir, "codex")
                .iter()
                .any(|arg| arg == CONVERSATION),
            "the agent resumed the conversation the original may still be in"
        );
        super::jar_start::tabs(&mut app).switch_to(1);
        super::jar_start::shows(&mut app, "this is a copy");
        super::jar_start::shows(&mut app, &format!("may still run on {}", elsewhere::HOST));
        super::jar_start::shows(&mut app, "^a R starts it");
    });
}

/// `^a R` starts the program a copy of a session saved elsewhere left
/// unstarted (#1848), in its own tab, asking nothing first: no program runs
/// there to lose.
#[test]
fn a_restart_starts_the_program_a_copy_left_unstarted() {
    let tmp = tempfile::tempdir().expect("tempdir");
    super::manifest_v2::in_temp_home(tmp.path(), |_| {
        let dir = std::fs::canonicalize(tmp.path()).expect("canonical tempdir");
        let ran = dir.join("ran");
        let mut app = copy_with_a_shell_a_command_and_an_agent(&dir, &ran);
        super::jar_start::tabs(&mut app).switch_to(1);
        assert!(
            unstarted(&mut app, 1),
            "premise: the copy left it unstarted"
        );
        app.restart_active_tab();
        assert!(
            matches!(app.state.mode, Mode::Normal),
            "^a R asked before starting a tab with no program"
        );
        super::jar_start::eventually("the program to run", || ran.exists());
        assert!(!unstarted(&mut app, 1), "the tab is still a stand-in");
        assert_eq!(
            super::jar_start::tabs(&mut app).len(),
            3,
            "it took another tab"
        );
    });
}

/// The conversation a codex tab saved, in the tests that resume one.
const CONVERSATION: &str = "0190f000-1848-7000-8000-00000000c0de";

/// Whether the fake codex in `dir` resumed [`CONVERSATION`].
fn resumed(dir: &std::path::Path) -> bool {
    let argv = agent_argv(dir, "codex");
    argv.windows(2)
        .any(|w| w[0] == "resume" && w[1] == CONVERSATION)
}

/// A version 2 file, as 2.4.0 wrote it, says nothing of where its spyc ran,
/// and `spyc -r` restores it as it always has: no question, its own file, and
/// its conversations resumed.
#[test]
fn a_version_2_session_restores_and_resumes_with_no_question() {
    use super::manifest_v2::{dead_pid, manifest, project, write_manifest};
    let tmp = tempfile::tempdir().expect("tempdir");
    super::manifest_v2::in_temp_home(tmp.path(), |state_root| {
        let dir = std::fs::canonicalize(tmp.path()).expect("canonical tempdir");
        let codex = fake_agent(&dir, "codex");
        let tab = serde_json::json!({
            "command": codex, "label": "codex", "cwd": dir,
            "agent_kind": "codex", "agent_session_id": CONVERSATION,
            "codex_home": dir.join("codex-home")
        });
        let id = "0190f000-1848-7000-8000-00000000f00d";
        let mut only = project(id, crate_root(), crate_root(), vec![tab]);
        only["pane_height_pct"] = elsewhere::PANE_PCT.into();
        let mut saved = manifest(1, "OLDER_TEST", 1_700_000_000, id, vec![only]);
        saved["pid"] = dead_pid().into();
        saved["process_started"] = 1_700_000_000_u64.into();
        write_manifest(state_root, 1, &saved);
        let mut app = App::test_app(dir.clone());
        app.show_session_picker();
        press(&mut app, KeyCode::Enter);
        assert!(restored(&app), "it asked, or restored nothing");
        assert_eq!(app.state.session_id, Some(1), "it isn't its own file");
        assert!(resumed(&dir), "its conversation didn't resume");
    });
}

/// `:upgrade` into this build hands a session over from a spyc before #1848:
/// the session jar's own restore brings back what that spyc released, with
/// no jarred tab and nothing said of where it ran.
#[test]
fn a_session_jars_own_restore_restores_what_an_older_spyc_released() {
    let tmp = tempfile::tempdir().expect("tempdir");
    crate::state::with_state_root(tmp.path(), || {
        elsewhere::save_older(1, "OLDER_TEST", crate_root(), Vec::new(), true);
        let mut app = App::test_app(tmp.path().to_path_buf());
        app.runtime.own_jar = Some(crate::pane::jar::session::OwnJar::named(
            "OLDER_TEST",
            tmp.path().join("OLDER_TEST.sock"),
        ));
        let _ = app.restore_own_session_here();
        assert!(restored(&app), "the session it released didn't come back");
        assert_eq!(app.state.session_id, Some(1), "it isn't its own file");
    });
}

/// The `-r` picker's row for a session saved elsewhere says spyc can't see
/// whether it still runs there.
#[test]
fn the_picker_says_it_cant_see_a_session_saved_elsewhere_run() {
    let tmp = tempfile::tempdir().expect("tempdir");
    crate::state::with_state_root(tmp.path(), || {
        elsewhere::save(1, "ELSEWHERE_TEST", crate_root());
        let mut app = App::test_app(tmp.path().to_path_buf());
        app.show_session_picker();
        let row = cursored_line(&app);
        assert!(
            row.contains("can't see whether it still runs there"),
            "its row doesn't say spyc can't see it run: {row}"
        );
    });
}

/// A container restarted reads its earlier boot as another table's, having
/// no machine id to know it by. Asked, `t` takes the session over: restored
/// as it was, in its own file, its conversations resumed, and from then on
/// this spyc's, so the picker no longer asks.
#[test]
fn a_session_saved_before_a_restart_is_taken_over_on_t() {
    let tmp = tempfile::tempdir().expect("tempdir");
    super::manifest_v2::in_temp_home(tmp.path(), |_| {
        let dir = std::fs::canonicalize(tmp.path()).expect("canonical tempdir");
        let codex = fake_agent(&dir, "codex");
        elsewhere::save_before_a_restart(
            1,
            "RESTARTED_TEST",
            crate_root(),
            vec![elsewhere::codex_tab(&codex, &dir, CONVERSATION)],
        );
        let mut app = App::test_app(dir.clone());
        app.show_session_picker();
        press(&mut app, KeyCode::Enter);
        assert!(!restored(&app), "restored before the choice");
        press(&mut app, KeyCode::Char('t'));
        assert!(restored(&app), "taking it over didn't restore it");
        assert_eq!(app.state.session_id, Some(1), "it isn't its own file");
        assert!(resumed(&dir), "its conversation didn't resume");
        app.save_session();
        let mut again = App::test_app(dir);
        again.show_session_picker();
        let row = cursored_line(&again);
        assert!(
            row.contains("RESTARTED_TEST") && !row.contains("can't see"),
            "taken over, it is still another table's: {row}"
        );
    });
}

/// `tab` as a spyc of this build saves a tab running in a jar (#1869): its
/// program named, here a pid that has ended, which a take-over finds gone.
fn running_in_a_jar(tab: crate::state::sessions::SavedTab) -> crate::state::sessions::SavedTab {
    let program = serde_json::json!({ "pid": elsewhere::ended_pid(), "started": 1 });
    crate::state::sessions::SavedTab {
        program_state: crate::state::sessions::SavedProgramState::Running,
        jar_program: Some(serde_json::from_value(program).expect("a saved program reads")),
        ..tab
    }
}

/// Taking a session over makes its tabs' jars this spyc's: a tab comes back
/// under its id, in the jar its id names, and the token for that jar is this
/// spyc's, no longer the other's.
#[test]
fn taking_a_session_over_makes_its_tabs_jar_token_this_spycs() {
    let dir = super::jar_start::short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = super::jar_start::jar_app(
            dir.path(),
            super::jar_start::built_jar(),
            std::time::Duration::from_secs(5),
        );
        let place = app.runtime.jar_place.clone().expect("jars are on");
        let id = "0190f000-1848-7000-8000-000000001848";
        let socket = place.socket(id);
        elsewhere::save_with(
            1,
            "ELSEWHERE_TEST",
            crate_root(),
            vec![running_in_a_jar(elsewhere::tab(
                "cat",
                crate_root(),
                id,
                &socket,
            ))],
        );
        let token = elsewhere::token(&place.tokens, &socket, b"the other spyc's token");
        app.show_session_picker();
        press(&mut app, KeyCode::Enter);
        assert!(!restored(&app), "restored before the choice");
        press(&mut app, KeyCode::Char('t'));
        assert!(restored(&app), "taking it over didn't restore it");
        super::jar_start::land(&mut app);
        let tabs = super::jar_start::tabs(&mut app);
        assert_eq!(
            tabs.active_info().id,
            id,
            "the tab came back under another id"
        );
        assert_eq!(
            tabs.active().jar_socket(),
            Some(socket.as_path()),
            "the tab doesn't run in the jar its id names"
        );
        assert_ne!(
            std::fs::read(&token).expect("read its token"),
            b"the other spyc's token",
            "the jar's token is still the other spyc's"
        );
    });
}

/// A record's host name is another machine's text: the picker row and the
/// take-over question show it with its control and format characters
/// escaped, and cut short.
#[test]
fn a_host_name_from_another_machines_record_is_shown_escaped_and_cut_short() {
    let tmp = tempfile::tempdir().expect("tempdir");
    crate::state::with_state_root(tmp.path(), || {
        let saved = elsewhere::save(1, "ELSEWHERE_TEST", crate_root());
        elsewhere::set(&saved, "process_host", elsewhere::odd_host().into());
        let mut app = App::test_app(tmp.path().to_path_buf());
        app.show_session_picker();
        let row = cursored_line(&app);
        assert!(row.contains("ELSEWHERE_TEST"), "premise: its row: {row:?}");
        elsewhere::assert_shown_safely(&row, "the picker row");
        press(&mut app, KeyCode::Enter);
        let crate::app::Mode::Prompting(prompt) = &app.state.mode else {
            panic!("premise: Enter asks");
        };
        elsewhere::assert_shown_safely(&prompt.prefix, "the take-over question");
    });
}

/// Taking over a session renamed with `:name` makes its own jar's token this
/// spyc's, found by the address its socket kept, and its tasks' jar tokens
/// too.
#[test]
fn taking_a_renamed_session_over_makes_its_session_and_task_tokens_this_spycs() {
    use crate::proc_group::table::Whereabouts;
    let dir = super::jar_start::short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = super::jar_start::jar_app(
            dir.path(),
            super::jar_start::built_jar(),
            std::time::Duration::from_secs(5),
        );
        let place = app.runtime.jar_place.clone().expect("jars are on");
        let session = crate::pane::jar::place::this_users_sessions().join("ADDRESS_TEST.sock");
        crate::pane::jar::session::write_name(&session, "RENAMED_TEST")
            .expect("rename the session");
        let task = place.socket("task-1848");
        let saved = elsewhere::save(1, "RENAMED_TEST", crate_root());
        let tasks = vec![crate::state::sessions::SavedTask {
            title: "task".into(),
            cmd_display: "cat".into(),
            jar_socket: task.clone(),
        }];
        elsewhere::set(
            &saved,
            "tasks",
            serde_json::to_value(tasks).expect("tasks are JSON"),
        );
        for socket in [&session, &task] {
            elsewhere::token(&place.tokens, socket, b"the other spyc's token");
            assert_eq!(
                elsewhere::token_owner(&place.tokens, socket),
                Some(Whereabouts::Elsewhere),
                "premise: the other machine keeps {}",
                socket.display()
            );
        }
        app.show_session_picker();
        press(&mut app, KeyCode::Enter);
        press(&mut app, KeyCode::Char('t'));
        assert!(restored(&app), "premise: taking it over restored it");
        assert_eq!(
            elsewhere::token_owner(&place.tokens, &session),
            Some(Whereabouts::Here),
            "the renamed session's own token is still the other machine's"
        );
        assert_eq!(
            elsewhere::token_owner(&place.tokens, &task),
            Some(Whereabouts::Here),
            "its task's token is still the other machine's"
        );
    });
}

/// Taking a session over takes no token a third machine keeps under the
/// session's name: neither one whose address is that name, nor one a third
/// machine's spyc `:name`d to it.
#[test]
fn taking_a_session_over_leaves_a_third_machines_tokens_of_its_name() {
    let dir = super::jar_start::short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = super::jar_start::jar_app(
            dir.path(),
            super::jar_start::built_jar(),
            std::time::Duration::from_secs(5),
        );
        let place = app.runtime.jar_place.clone().expect("jars are on");
        let sessions = crate::pane::jar::place::this_users_sessions();
        let addressed = sessions.join("SHARED_NAME.sock");
        let named = sessions.join("THIRD_ADDRESS.sock");
        crate::pane::jar::session::write_name(&named, "SHARED_NAME")
            .expect("name the third machine's session");
        elsewhere::save(1, "SHARED_NAME", crate_root());
        let kept: Vec<_> = [&addressed, &named]
            .into_iter()
            .map(|socket| {
                elsewhere::third_token(&place.tokens, socket, b"the third machine's token");
                (socket, elsewhere::owner_record(&place.tokens, socket))
            })
            .collect();
        app.show_session_picker();
        press(&mut app, KeyCode::Enter);
        press(&mut app, KeyCode::Char('t'));
        assert!(restored(&app), "premise: taking it over restored it");
        for (socket, owner) in kept {
            assert_eq!(
                elsewhere::owner_record(&place.tokens, socket),
                owner,
                "the take-over took {} from the third machine",
                socket.display()
            );
        }
    });
}

/// Where `-r` shows another machine's text, `key` of its record set to
/// [`elsewhere::odd_text`]: the picker row, the take-over question, and,
/// once a copy is restored, its headline and the event log's lines.
fn assert_every_site_shows_it_cleaned(key: &str) {
    let tmp = tempfile::tempdir().expect("tempdir");
    crate::state::with_state_root(tmp.path(), || {
        let saved = elsewhere::save(1, "ELSEWHERE_TEST", crate_root());
        elsewhere::set(&saved, key, elsewhere::odd_text().into());
        let mut app = App::test_app(tmp.path().to_path_buf());
        app.show_session_picker();
        let row = cursored_line(&app);
        assert!(row.contains("saved on"), "premise: its row: {row:?}");
        elsewhere::assert_shown_safely(&row, "the picker row");
        press(&mut app, KeyCode::Enter);
        let crate::app::Mode::Prompting(prompt) = &app.state.mode else {
            panic!("premise: Enter asks");
        };
        elsewhere::assert_shown_safely(&prompt.prefix, "the take-over question");
        press(&mut app, KeyCode::Char('c'));
        assert!(restored(&app), "premise: a copy was restored");
        let headline = app.flash_text().unwrap_or_default().to_owned();
        elsewhere::assert_shown_safely(&headline, "the restore's headline");
        for event in app.state.events.iter() {
            elsewhere::assert_shown_safely(&event.to_line(), "the event log");
        }
    });
}

/// A record's host name is shown cleaned wherever `-r` shows it.
#[test]
fn every_site_shows_a_host_name_from_another_machine_cleaned() {
    assert_every_site_shows_it_cleaned("process_host");
}

/// A record's session name is shown cleaned wherever `-r` shows it.
#[test]
fn every_site_shows_a_session_name_from_another_machine_cleaned() {
    assert_every_site_shows_it_cleaned("name");
}

/// Save, as another machine's spyc, a session running a codex in `dir` on
/// [`CONVERSATION`], and open two spycs on this home.
fn two_spycs_and_a_session_saved_elsewhere(dir: &std::path::Path) -> (App, App) {
    let codex = fake_agent(dir, "codex");
    elsewhere::save_with(
        1,
        "TAKEN_TEST",
        crate_root(),
        vec![elsewhere::codex_tab(&codex, dir, CONVERSATION)],
    );
    (
        App::test_app(dir.to_path_buf()),
        App::test_app(dir.to_path_buf()),
    )
}

/// Whether `app`'s take-over was refused, and its flash names the spyc that
/// took the session: in these tests, one in this process.
fn refused_naming_the_taker(app: &App) -> bool {
    let said = app.flash_text().unwrap_or_default();
    !restored(app) && said.contains(&format!("pid {}", std::process::id()))
}

/// Two spycs at the question for one session both press `t`: the first
/// takes it over and resumes its conversation; the second is refused, and
/// told which spyc took it.
#[test]
fn of_two_spycs_taking_one_session_over_only_one_does() {
    let tmp = tempfile::tempdir().expect("tempdir");
    super::manifest_v2::in_temp_home(tmp.path(), |_| {
        let dir = std::fs::canonicalize(tmp.path()).expect("canonical tempdir");
        let (mut first, mut second) = two_spycs_and_a_session_saved_elsewhere(&dir);
        for app in [&mut first, &mut second] {
            app.show_session_picker();
            press(app, KeyCode::Enter);
        }
        press(&mut first, KeyCode::Char('t'));
        assert!(restored(&first), "premise: the first took it over");
        assert!(resumed(&dir), "premise: its conversation resumed");
        press(&mut second, KeyCode::Char('t'));
        assert!(
            refused_naming_the_taker(&second),
            "the second took it over too, or wasn't told who had: {:?}",
            second.flash_text()
        );
    });
}

/// A spyc at the question while another takes the session over: its `t`,
/// pressed after, is refused, and it is told which spyc took it.
#[test]
fn a_take_over_after_another_spyc_took_the_session_is_refused() {
    let tmp = tempfile::tempdir().expect("tempdir");
    super::manifest_v2::in_temp_home(tmp.path(), |_| {
        let dir = std::fs::canonicalize(tmp.path()).expect("canonical tempdir");
        let (mut first, mut second) = two_spycs_and_a_session_saved_elsewhere(&dir);
        second.show_session_picker();
        press(&mut second, KeyCode::Enter);
        first.show_session_picker();
        press(&mut first, KeyCode::Enter);
        press(&mut first, KeyCode::Char('t'));
        assert!(restored(&first), "premise: the other spyc took it over");
        press(&mut second, KeyCode::Char('t'));
        assert!(
            refused_naming_the_taker(&second),
            "it took over a session another spyc had taken, or wasn't told who: {:?}",
            second.flash_text()
        );
    });
}

/// Taking a session over writes the taker's pid and start into its record
/// at the take, before any save of the session the take restores.
#[test]
fn a_take_over_writes_the_takers_pid_and_start_at_the_take() {
    let tmp = tempfile::tempdir().expect("tempdir");
    super::manifest_v2::in_temp_home(tmp.path(), |_| {
        let dir = std::fs::canonicalize(tmp.path()).expect("canonical tempdir");
        let (mut first, _) = two_spycs_and_a_session_saved_elsewhere(&dir);
        first.show_session_picker();
        press(&mut first, KeyCode::Enter);
        press(&mut first, KeyCode::Char('t'));
        assert!(restored(&first), "premise: it took the session over");
        let record = crate::state::sessions::load_manifests()
            .into_iter()
            .find(|m| m.id == 1)
            .expect("its record");
        assert_eq!(record.pid, Some(std::process::id()), "the taker's pid");
        assert_eq!(
            record.process_started,
            crate::proc_group::own_start_secs(),
            "the taker's start"
        );
    });
}

/// The two spycs of [`two_spycs_and_a_session_saved_elsewhere`], each at
/// the question for the session, which `taker` claimed and left.
fn two_spycs_asked_of_a_session_claimed_by(
    dir: &std::path::Path,
    taker: &crate::state::sessions::claim::Claimant,
) -> (App, App) {
    let (mut first, mut second) = two_spycs_and_a_session_saved_elsewhere(dir);
    for app in [&mut first, &mut second] {
        app.show_session_picker();
        press(app, KeyCode::Enter);
    }
    elsewhere::claim_left(1, taker);
    (first, second)
}

/// A spyc that dies between its claim on a session and the record it writes
/// leaves the claim behind. Its pid names no process here, so the claim is
/// stale, and a later take over goes through.
#[test]
fn a_session_whose_taker_died_mid_take_can_be_taken_over() {
    let tmp = tempfile::tempdir().expect("tempdir");
    super::manifest_v2::in_temp_home(tmp.path(), |_| {
        let dir = std::fs::canonicalize(tmp.path()).expect("canonical tempdir");
        let (mut later, _) =
            two_spycs_asked_of_a_session_claimed_by(&dir, &elsewhere::dead_taker());
        press(&mut later, KeyCode::Char('t'));
        assert!(
            restored(&later),
            "the claim a dead taker left refused the take: {:?}",
            later.flash_text()
        );
        assert!(resumed(&dir), "its conversation didn't resume");
    });
}

/// Two spycs at the question for a session whose taker died mid-take both
/// press `t`: one takes it over, the other is refused, and told which spyc
/// took it.
#[test]
fn of_two_spycs_taking_over_a_dead_takers_session_only_one_does() {
    let tmp = tempfile::tempdir().expect("tempdir");
    super::manifest_v2::in_temp_home(tmp.path(), |_| {
        let dir = std::fs::canonicalize(tmp.path()).expect("canonical tempdir");
        let (mut first, mut second) =
            two_spycs_asked_of_a_session_claimed_by(&dir, &elsewhere::dead_taker());
        press(&mut first, KeyCode::Char('t'));
        assert!(
            restored(&first),
            "the first was refused: {:?}",
            first.flash_text()
        );
        press(&mut second, KeyCode::Char('t'));
        assert!(
            refused_naming_the_taker(&second),
            "the second took it over too, or wasn't told who had: {:?}",
            second.flash_text()
        );
    });
}

/// The question, its text.
fn question(app: &App) -> Option<&str> {
    let crate::app::Mode::Prompting(prompt) = &app.state.mode else {
        return None;
    };
    Some(&prompt.prefix)
}

/// The claims left on sessions' records, by name.
fn claims() -> Vec<String> {
    let dir = crate::state::sessions::sessions_dir()
        .expect("a sessions directory")
        .join("claims");
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

/// A session another table's spyc claimed, to take it over, is asked about
/// with that claim: the host that claimed it and when, never a pid, which
/// names nothing here.
#[test]
fn the_question_shows_a_claim_from_another_table_by_host_and_when() {
    let tmp = tempfile::tempdir().expect("tempdir");
    super::manifest_v2::in_temp_home(tmp.path(), |_| {
        let dir = std::fs::canonicalize(tmp.path()).expect("canonical tempdir");
        let (mut app, _) = two_spycs_and_a_session_saved_elsewhere(&dir);
        elsewhere::claim_left_in(1, 0, &elsewhere::taker_on("claimer-1848", 120));
        app.show_session_picker();
        press(&mut app, KeyCode::Enter);
        let asked = question(&app).unwrap_or_default().to_owned();
        assert!(
            asked.contains("claimer-1848") && asked.contains("2 minutes ago"),
            "the question doesn't show the claim, its host and when: {asked:?}"
        );
        assert!(
            !asked.contains("pid") && !asked.contains("4242"),
            "the question names another table's pid: {asked:?}"
        );
    });
}

/// `t` at a question that showed another table's claim takes the session
/// over all the same: the person was told of it.
#[test]
fn t_takes_over_a_session_whose_claim_the_question_showed() {
    let tmp = tempfile::tempdir().expect("tempdir");
    super::manifest_v2::in_temp_home(tmp.path(), |_| {
        let dir = std::fs::canonicalize(tmp.path()).expect("canonical tempdir");
        let (mut app, _) = two_spycs_and_a_session_saved_elsewhere(&dir);
        elsewhere::claim_left_in(1, 0, &elsewhere::taker_on("claimer-1848", 120));
        app.show_session_picker();
        press(&mut app, KeyCode::Enter);
        press(&mut app, KeyCode::Char('t'));
        assert!(
            restored(&app),
            "the take of a claim the question showed was refused: {:?}",
            app.flash_text()
        );
        assert!(resumed(&dir), "its conversation didn't resume");
    });
}

/// Another table's claim made after the question showed one: `t` takes
/// nothing and asks again, naming the new claim; `t` then takes it over.
#[test]
fn t_asks_again_naming_a_claim_made_after_the_question() {
    let tmp = tempfile::tempdir().expect("tempdir");
    super::manifest_v2::in_temp_home(tmp.path(), |_| {
        let dir = std::fs::canonicalize(tmp.path()).expect("canonical tempdir");
        let (mut app, _) = two_spycs_and_a_session_saved_elsewhere(&dir);
        elsewhere::claim_left_in(1, 0, &elsewhere::taker_on("claimer-1848", 120));
        app.show_session_picker();
        press(&mut app, KeyCode::Enter);
        elsewhere::claim_left_in(1, 1, &elsewhere::taker_on("third-1848", 30));
        let before = claims();
        press(&mut app, KeyCode::Char('t'));
        let asked = question(&app).unwrap_or_default().to_owned();
        assert!(
            asked.contains("third-1848"),
            "`t` didn't ask again naming the claim made since: {asked:?}, {:?}",
            app.flash_text()
        );
        assert!(!restored(&app), "it took over past a claim nobody saw");
        assert_eq!(claims(), before, "it claimed past a claim nobody saw");
        press(&mut app, KeyCode::Char('t'));
        assert!(
            restored(&app),
            "the take of the claims the questions showed was refused: {:?}",
            app.flash_text()
        );
    });
}

/// Another table's claim made after a question that showed none: `t` takes
/// nothing and asks again, naming it.
#[test]
fn t_asks_again_naming_a_claim_made_after_a_question_that_showed_none() {
    let tmp = tempfile::tempdir().expect("tempdir");
    super::manifest_v2::in_temp_home(tmp.path(), |_| {
        let dir = std::fs::canonicalize(tmp.path()).expect("canonical tempdir");
        let (mut app, _) = two_spycs_and_a_session_saved_elsewhere(&dir);
        app.show_session_picker();
        press(&mut app, KeyCode::Enter);
        elsewhere::claim_left_in(1, 0, &elsewhere::taker_on("claimer-1848", 30));
        press(&mut app, KeyCode::Char('t'));
        let asked = question(&app).unwrap_or_default().to_owned();
        assert!(
            asked.contains("claimer-1848"),
            "`t` didn't ask again naming the claim made since: {asked:?}, {:?}",
            app.flash_text()
        );
        assert!(!restored(&app), "it took over past a claim nobody saw");
        assert_eq!(claims().len(), 1, "it claimed past a claim nobody saw");
    });
}

/// The machine a session ran on saves it again between the question and the
/// answer: the take is refused, since the person answered of the session as
/// it was.
#[test]
fn a_take_over_of_a_session_saved_again_since_the_question_is_refused() {
    let tmp = tempfile::tempdir().expect("tempdir");
    super::manifest_v2::in_temp_home(tmp.path(), |_| {
        let dir = std::fs::canonicalize(tmp.path()).expect("canonical tempdir");
        let path = elsewhere::save(1, "AGAIN_TEST", crate_root());
        let mut app = App::test_app(dir);
        app.show_session_picker();
        press(&mut app, KeyCode::Enter);
        let saved: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).expect("read the record"))
                .expect("a record is JSON");
        let at = saved["epoch_secs"].as_u64().expect("a record says when");
        elsewhere::set(&path, "epoch_secs", (at + 5).into());
        press(&mut app, KeyCode::Char('t'));
        assert!(
            !restored(&app) && app.flash_text().unwrap_or_default().contains("saved again"),
            "it took over a session saved again since the question: {:?}",
            app.flash_text()
        );
    });
}

/// A take over that fails at saving the record gives back the jar tokens it
/// took: the session stays the other machine's, and so do its tokens.
#[test]
fn a_take_over_that_fails_at_its_save_gives_back_its_tokens() {
    use crate::proc_group::table::Whereabouts;
    let dir = super::jar_start::short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = super::jar_start::jar_app(
            dir.path(),
            super::jar_start::built_jar(),
            std::time::Duration::from_secs(5),
        );
        let place = app.runtime.jar_place.clone().expect("jars are on");
        let id = "0190f000-1848-7000-8000-00000000babe";
        let socket = place.socket(id);
        elsewhere::save_with(
            1,
            "PARTIAL_TEST",
            crate_root(),
            vec![elsewhere::tab("cat", crate_root(), id, &socket)],
        );
        elsewhere::token(&place.tokens, &socket, b"the other spyc's token");
        let sessions = dir.path().join("sessions");
        std::fs::create_dir_all(sessions.join("claims")).expect("make the claims directory");
        // The record under another name, and a folder where the take saves
        // it: a save that fails whatever the state helper repairs.
        let record = sessions.join("1.json");
        std::fs::rename(&record, sessions.join("1-elsewhere.json"))
            .expect("keep the record under another name");
        std::fs::create_dir(&record).expect("put a folder where the record is saved");
        app.show_session_picker();
        press(&mut app, KeyCode::Enter);
        press(&mut app, KeyCode::Char('t'));
        let record = crate::state::sessions::load_manifests()
            .into_iter()
            .find(|m| m.id == 1)
            .expect("its record");
        assert!(record.saved_elsewhere(), "premise: the save failed");
        let said = app.flash_text().unwrap_or_default();
        assert!(
            said.contains("Is a directory"),
            "premise: the take failed at its save: {said:?}"
        );
        assert_eq!(
            elsewhere::token_owner(&place.tokens, &socket),
            Some(Whereabouts::Elsewhere),
            "a take over that failed kept the other machine's token: {:?}",
            app.flash_text()
        );
    });
}

/// The generation of session 1's record as it is now.
fn generation_now() -> String {
    let record = crate::state::sessions::load_manifests()
        .into_iter()
        .find(|m| m.id == 1)
        .expect("its record");
    crate::state::sessions::claim::generation(&record)
}

/// The slots of `generation` that hold a claim.
fn slots(generation: &str) -> Vec<u32> {
    let mut slots: Vec<u32> = claims()
        .iter()
        .filter_map(|name| {
            let rest = name.strip_prefix(generation)?;
            match rest.strip_prefix('.') {
                None if rest.is_empty() => Some(0),
                Some(n) => n.parse().ok(),
                None => None,
            }
        })
        .collect();
    slots.sort_unstable();
    slots
}

/// Claims of other tables in slots 0 and 2, slot 1 free: the question names
/// the holder, the highest, though a free slot lies below it.
#[test]
fn the_question_names_the_highest_claim_past_a_gap() {
    let tmp = tempfile::tempdir().expect("tempdir");
    super::manifest_v2::in_temp_home(tmp.path(), |_| {
        let dir = std::fs::canonicalize(tmp.path()).expect("canonical tempdir");
        let (mut app, _) = two_spycs_and_a_session_saved_elsewhere(&dir);
        elsewhere::claim_left_in(1, 0, &elsewhere::taker_on("claimer-1848", 120));
        elsewhere::claim_left_in(1, 2, &elsewhere::taker_on("third-1848", 60));
        app.show_session_picker();
        press(&mut app, KeyCode::Enter);
        let asked = question(&app).unwrap_or_default().to_owned();
        assert!(
            asked.contains("third-1848"),
            "the question doesn't name the highest claim: {asked:?}"
        );
    });
}

/// After a question that showed the claim in slot 0, another table's spyc
/// claims slot `past`, leaving a gap: `t` takes nothing and asks again,
/// naming it.
fn t_asks_again_for_a_claim_made_past(past: u32) {
    let tmp = tempfile::tempdir().expect("tempdir");
    super::manifest_v2::in_temp_home(tmp.path(), |_| {
        let dir = std::fs::canonicalize(tmp.path()).expect("canonical tempdir");
        let (mut app, _) = two_spycs_and_a_session_saved_elsewhere(&dir);
        elsewhere::claim_left_in(1, 0, &elsewhere::taker_on("claimer-1848", 120));
        app.show_session_picker();
        press(&mut app, KeyCode::Enter);
        elsewhere::claim_left_in(1, past, &elsewhere::taker_on("third-1848", 30));
        let generation = generation_now();
        press(&mut app, KeyCode::Char('t'));
        let asked = question(&app).unwrap_or_default().to_owned();
        assert!(
            asked.contains("third-1848"),
            "`t` didn't ask again naming the claim in slot {past}: {asked:?}, {:?}",
            app.flash_text()
        );
        assert!(!restored(&app), "it took over below a claim nobody saw");
        assert_eq!(
            slots(&generation),
            vec![0, past],
            "it claimed below a claim nobody saw"
        );
    });
}

/// The refuter's gap: slot 1 free, the new claim in slot 2.
#[test]
fn t_asks_again_for_a_claim_made_past_a_gap() {
    t_asks_again_for_a_claim_made_past(2);
}

/// Two gaps: slots 1 and 2 free, the new claim in slot 3.
#[test]
fn t_asks_again_for_a_claim_made_past_two_gaps() {
    t_asks_again_for_a_claim_made_past(3);
}

/// A take claims the slot past the highest, never a free one below it.
#[test]
fn a_take_claims_past_the_highest_claim_never_into_a_gap() {
    let tmp = tempfile::tempdir().expect("tempdir");
    super::manifest_v2::in_temp_home(tmp.path(), |_| {
        let dir = std::fs::canonicalize(tmp.path()).expect("canonical tempdir");
        let (mut app, _) = two_spycs_and_a_session_saved_elsewhere(&dir);
        elsewhere::claim_left_in(1, 0, &elsewhere::taker_on("claimer-1848", 120));
        elsewhere::claim_left_in(1, 2, &elsewhere::taker_on("third-1848", 60));
        app.show_session_picker();
        press(&mut app, KeyCode::Enter);
        let generation = generation_now();
        press(&mut app, KeyCode::Char('t'));
        assert!(restored(&app), "premise: it took the session over");
        assert_eq!(
            slots(&generation),
            vec![0, 2, 3],
            "the take didn't claim past the highest"
        );
    });
}

mod held;
