//! #1848: a session saved on another process table sharing this home (a
//! container beside this one on the same kernel, or another machine), at
//! `spyc -r` and at a session jar's own restore.

use super::jar_start::short_dir;
use super::*;
use crate::pane::jar::test_dir::TestDir;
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
pub(super) fn unstarted(app: &mut App, idx: usize) -> bool {
    let pane = &mut super::jar_start::tabs(app).tabs_mut()[idx].pane;
    pane.try_harvest_exit_status();
    let status = pane.exit_status();
    status.is_some_and(|status| status.signal() == Some("not started"))
}

/// A copy of a session saved elsewhere holding a shell tab, a tab running
/// a program that notes it ran in `ran`, and a codex tab, in that order,
/// restored by its `c`. spyc built the shell's and the codex's commands
/// (#1848), not the program's.
fn copy_with_a_shell_a_command_and_an_agent(
    jars: &TestDir,
    dir: &std::path::Path,
    ran: &std::path::Path,
) -> App {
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
    let mut app = App::test_app_in_jars(dir.to_path_buf(), jars);
    app.show_session_picker();
    press(&mut app, KeyCode::Enter);
    press(&mut app, KeyCode::Char('c'));
    app.land_starting_tabs();
    assert!(restored(&app), "premise: the copy was restored");
    assert_eq!(
        super::jar_start::tabs(&mut app).len(),
        3,
        "premise: every tab opened"
    );
    app
}

/// #1848: a copy of a session saved elsewhere starts the user's shell, and
/// its agents fresh, but no tab's own program, which may still run where the
/// session was saved. That tab says so, and that `^a R` starts it.
#[test]
fn a_copy_of_a_session_saved_elsewhere_starts_its_shell_and_agent_but_no_command() {
    let tmp = short_dir();
    super::manifest_v2::in_temp_home(tmp.path(), |_| {
        let dir = std::fs::canonicalize(tmp.path()).expect("canonical tempdir");
        let ran = dir.join("ran");
        let mut app = copy_with_a_shell_a_command_and_an_agent(&tmp, &dir, &ran);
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

/// Save session 1, holding `tabs`, as another spyc on this machine that
/// still runs saved it (#1997).
fn save_running_here(tabs: Vec<crate::state::sessions::SavedTab>) -> std::path::PathBuf {
    let saved = elsewhere::save_here(1, "COPY_HERE_TEST", crate_root(), tabs);
    let live = std::os::unix::process::parent_id();
    elsewhere::set(&saved, "pid", live.into());
    let started = super::manifest_v2::started_at(live);
    elsewhere::set(&saved, "process_started", started.into());
    saved
}

/// A copy of the `tabs` tabs a session [`save_running_here`] saved holds,
/// made at `spyc -r` with `/bin/sh` as this machine's `$SHELL`.
fn copy_of_the_session_running_here(jars: &TestDir, dir: &std::path::Path, tabs: usize) -> App {
    let mut app = App::test_app_in_jars(dir.to_path_buf(), jars);
    crate::app::session_restore::shell_tab::with_login_shell(Some("/bin/sh"), || {
        app.show_session_picker();
        press(&mut app, KeyCode::Enter);
    });
    app.land_starting_tabs();
    assert!(restored(&app), "premise: the session was restored");
    assert_ne!(app.state.session_id, Some(1), "premise: it is a copy");
    assert_eq!(
        super::jar_start::tabs(&mut app).len(),
        tabs,
        "premise: every tab opened"
    );
    app
}

/// #1997, as the owner agreed to it: a copy of a session another spyc on
/// this machine still runs starts the user's shell, and its agents fresh,
/// the ones the user opened too, but no tab's own program, which runs on in
/// the original. That tab says so, and that `^a R` starts it.
#[test]
fn a_copy_of_a_session_running_here_starts_its_shell_and_agent_but_no_command() {
    let tmp = short_dir();
    super::manifest_v2::in_temp_home(tmp.path(), |_| {
        let dir = std::fs::canonicalize(tmp.path()).expect("canonical tempdir");
        let ran = dir.join("ran");
        let codex = fake_agent(&dir, "codex");
        // Only the last tab's command is one spyc built.
        save_running_here(vec![
            elsewhere::plain_tab("sh", &dir),
            elsewhere::plain_tab(&format!("sh -c 'touch {}; exec cat'", ran.display()), &dir),
            elsewhere::codex_tab(&codex, &dir, CONVERSATION),
            elsewhere::built_tab("cat", &dir),
        ]);
        let mut app = copy_of_the_session_running_here(&tmp, &dir, 4);
        assert!(!unstarted(&mut app, 0), "the user's shell didn't start");
        assert!(
            unstarted(&mut app, 1),
            "the command started again beside the original's"
        );
        assert!(
            !unstarted(&mut app, 2),
            "the agent the user opened didn't start"
        );
        assert!(
            !agent_argv(&dir, "codex")
                .iter()
                .any(|arg| arg == CONVERSATION),
            "the agent resumed the conversation the original is in"
        );
        assert!(!unstarted(&mut app, 3), "the tab spyc built didn't start");
        super::jar_start::tabs(&mut app).switch_to(1);
        super::jar_start::shows(&mut app, "this is a copy");
        super::jar_start::shows(&mut app, &format!("may still run on {}", elsewhere::HERE));
        super::jar_start::shows(&mut app, "^a R starts it");
    });
}

/// #1882: a `-r` picker left open holds the session as it read it. One that
/// another spyc has restored and saved since, with no claim to say so (its
/// own gone, or a spyc from before claims), isn't this spyc's to take: picked,
/// it comes back as a copy that says so, its file left as that spyc saved it
/// and its program not started beside that spyc's.
#[test]
fn a_session_saved_since_the_picker_read_it_is_restored_as_a_copy() {
    let tmp = tempfile::tempdir().expect("tempdir");
    super::manifest_v2::in_temp_home(tmp.path(), |_| {
        let dir = std::fs::canonicalize(tmp.path()).expect("canonical tempdir");
        let tabs = vec![elsewhere::plain_tab("cat", &dir)];
        let saved = elsewhere::save_here(1, "SAVED_SINCE_TEST", crate_root(), tabs);
        let mut app = App::test_app(dir);
        app.show_session_picker();
        let live = std::os::unix::process::parent_id();
        elsewhere::set(&saved, "pid", live.into());
        let started = super::manifest_v2::started_at(live);
        elsewhere::set(&saved, "process_started", started.into());
        let theirs = std::fs::read(&saved).expect("read the other spyc's save");
        press(&mut app, KeyCode::Enter);
        assert!(restored(&app), "premise: the session was restored");
        assert_ne!(
            app.state.session_id,
            Some(1),
            "the restore took a session another spyc saved since it was read"
        );
        assert!(
            unstarted(&mut app, 0),
            "the program started again beside the other spyc's"
        );
        let said = app.flash_text().unwrap_or_default();
        assert!(
            said.contains(&format!("pid {live} saved since it was read")),
            "the copy doesn't say which spyc has the session: {said:?}"
        );
        app.save_session();
        assert_eq!(
            std::fs::read(&saved).expect("read the other spyc's save"),
            theirs,
            "the other spyc's saved session was rewritten"
        );
    });
}

/// `^a R` starts the program a copy of a session saved elsewhere left
/// unstarted (#1848), in its own tab, asking nothing first: no program runs
/// there to lose.
#[test]
fn a_restart_starts_the_program_a_copy_left_unstarted() {
    let tmp = short_dir();
    super::manifest_v2::in_temp_home(tmp.path(), |_| {
        let dir = std::fs::canonicalize(tmp.path()).expect("canonical tempdir");
        let ran = dir.join("ran");
        let mut app = copy_with_a_shell_a_command_and_an_agent(&tmp, &dir, &ran);
        super::jar_start::tabs(&mut app).switch_to(1);
        assert!(
            unstarted(&mut app, 1),
            "premise: the copy left it unstarted"
        );
        app.restart_active_tab();
        app.land_starting_tabs();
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
    let tmp = short_dir();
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
        let mut app = App::test_app_in_jars(dir.clone(), &tmp);
        app.show_session_picker();
        press(&mut app, KeyCode::Enter);
        app.land_starting_tabs();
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
    let tmp = short_dir();
    super::manifest_v2::in_temp_home(tmp.path(), |_| {
        let dir = std::fs::canonicalize(tmp.path()).expect("canonical tempdir");
        let codex = fake_agent(&dir, "codex");
        elsewhere::save_before_a_restart(
            1,
            "RESTARTED_TEST",
            crate_root(),
            vec![elsewhere::codex_tab(&codex, &dir, CONVERSATION)],
        );
        let mut app = App::test_app_in_jars(dir.clone(), &tmp);
        app.show_session_picker();
        press(&mut app, KeyCode::Enter);
        assert!(!restored(&app), "restored before the choice");
        press(&mut app, KeyCode::Char('t'));
        app.land_starting_tabs();
        assert!(restored(&app), "taking it over didn't restore it");
        assert_eq!(app.state.session_id, Some(1), "it isn't its own file");
        assert!(resumed(&dir), "its conversation didn't resume");
        app.save_session();
        let mut again = App::test_app_in_jars(dir, &tmp);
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
/// spyc's, no longer the other's. A shell, which starts again after any end.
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
                "sh",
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
fn two_spycs_and_a_session_saved_elsewhere(jars: &TestDir, dir: &std::path::Path) -> (App, App) {
    let codex = fake_agent(dir, "codex");
    elsewhere::save_with(
        1,
        "TAKEN_TEST",
        crate_root(),
        vec![elsewhere::codex_tab(&codex, dir, CONVERSATION)],
    );
    (
        App::test_app_in_jars(dir.to_path_buf(), jars),
        App::test_app_in_jars(dir.to_path_buf(), jars),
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
    let tmp = short_dir();
    super::manifest_v2::in_temp_home(tmp.path(), |_| {
        let dir = std::fs::canonicalize(tmp.path()).expect("canonical tempdir");
        let (mut first, mut second) = two_spycs_and_a_session_saved_elsewhere(&tmp, &dir);
        for app in [&mut first, &mut second] {
            app.show_session_picker();
            press(app, KeyCode::Enter);
        }
        press(&mut first, KeyCode::Char('t'));
        first.land_starting_tabs();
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
    let tmp = short_dir();
    super::manifest_v2::in_temp_home(tmp.path(), |_| {
        let dir = std::fs::canonicalize(tmp.path()).expect("canonical tempdir");
        let (mut first, mut second) = two_spycs_and_a_session_saved_elsewhere(&tmp, &dir);
        second.show_session_picker();
        press(&mut second, KeyCode::Enter);
        first.show_session_picker();
        press(&mut first, KeyCode::Enter);
        press(&mut first, KeyCode::Char('t'));
        first.land_starting_tabs();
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
    let tmp = short_dir();
    super::manifest_v2::in_temp_home(tmp.path(), |_| {
        let dir = std::fs::canonicalize(tmp.path()).expect("canonical tempdir");
        let (mut first, _) = two_spycs_and_a_session_saved_elsewhere(&tmp, &dir);
        first.show_session_picker();
        press(&mut first, KeyCode::Enter);
        press(&mut first, KeyCode::Char('t'));
        first.land_starting_tabs();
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
    jars: &TestDir,
    dir: &std::path::Path,
    taker: &crate::state::sessions::claim::Claimant,
) -> (App, App) {
    let (mut first, mut second) = two_spycs_and_a_session_saved_elsewhere(jars, dir);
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
    let tmp = short_dir();
    super::manifest_v2::in_temp_home(tmp.path(), |_| {
        let dir = std::fs::canonicalize(tmp.path()).expect("canonical tempdir");
        let (mut later, _) =
            two_spycs_asked_of_a_session_claimed_by(&tmp, &dir, &elsewhere::dead_taker());
        press(&mut later, KeyCode::Char('t'));
        later.land_starting_tabs();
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
    let tmp = short_dir();
    super::manifest_v2::in_temp_home(tmp.path(), |_| {
        let dir = std::fs::canonicalize(tmp.path()).expect("canonical tempdir");
        let (mut first, mut second) =
            two_spycs_asked_of_a_session_claimed_by(&tmp, &dir, &elsewhere::dead_taker());
        press(&mut first, KeyCode::Char('t'));
        first.land_starting_tabs();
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
    let tmp = short_dir();
    super::manifest_v2::in_temp_home(tmp.path(), |_| {
        let dir = std::fs::canonicalize(tmp.path()).expect("canonical tempdir");
        let (mut app, _) = two_spycs_and_a_session_saved_elsewhere(&tmp, &dir);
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
    let tmp = short_dir();
    super::manifest_v2::in_temp_home(tmp.path(), |_| {
        let dir = std::fs::canonicalize(tmp.path()).expect("canonical tempdir");
        let (mut app, _) = two_spycs_and_a_session_saved_elsewhere(&tmp, &dir);
        elsewhere::claim_left_in(1, 0, &elsewhere::taker_on("claimer-1848", 120));
        app.show_session_picker();
        press(&mut app, KeyCode::Enter);
        press(&mut app, KeyCode::Char('t'));
        app.land_starting_tabs();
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
    let tmp = short_dir();
    super::manifest_v2::in_temp_home(tmp.path(), |_| {
        let dir = std::fs::canonicalize(tmp.path()).expect("canonical tempdir");
        let (mut app, _) = two_spycs_and_a_session_saved_elsewhere(&tmp, &dir);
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
    let tmp = short_dir();
    super::manifest_v2::in_temp_home(tmp.path(), |_| {
        let dir = std::fs::canonicalize(tmp.path()).expect("canonical tempdir");
        let (mut app, _) = two_spycs_and_a_session_saved_elsewhere(&tmp, &dir);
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
            !restored(&app)
                && app
                    .flash_text()
                    .unwrap_or_default()
                    .contains("it has changed"),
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
    let tmp = short_dir();
    super::manifest_v2::in_temp_home(tmp.path(), |_| {
        let dir = std::fs::canonicalize(tmp.path()).expect("canonical tempdir");
        let (mut app, _) = two_spycs_and_a_session_saved_elsewhere(&tmp, &dir);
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
    let tmp = short_dir();
    super::manifest_v2::in_temp_home(tmp.path(), |_| {
        let dir = std::fs::canonicalize(tmp.path()).expect("canonical tempdir");
        let (mut app, _) = two_spycs_and_a_session_saved_elsewhere(&tmp, &dir);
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

/// A gap: slot 1 free, the new claim in slot 2.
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
    let tmp = short_dir();
    super::manifest_v2::in_temp_home(tmp.path(), |_| {
        let dir = std::fs::canonicalize(tmp.path()).expect("canonical tempdir");
        let (mut app, _) = two_spycs_and_a_session_saved_elsewhere(&tmp, &dir);
        elsewhere::claim_left_in(1, 0, &elsewhere::taker_on("claimer-1848", 120));
        elsewhere::claim_left_in(1, 2, &elsewhere::taker_on("third-1848", 60));
        app.show_session_picker();
        press(&mut app, KeyCode::Enter);
        let generation = generation_now();
        press(&mut app, KeyCode::Char('t'));
        app.land_starting_tabs();
        assert!(restored(&app), "premise: it took the session over");
        assert_eq!(
            slots(&generation),
            vec![0, 2, 3],
            "the take didn't claim past the highest"
        );
    });
}

mod checking;
mod claims_go;
mod held;
mod left_for_later;
mod prompts;
mod saved_since;
mod start_held;

/// The ids of the tabs of `app`'s project in view.
fn tab_ids(app: &mut App) -> Vec<String> {
    super::jar_start::tabs(app)
        .tabs()
        .iter()
        .map(|t| t.info.id.clone())
        .collect()
}

/// Land every tab's start until none is starting.
fn settle_tabs(app: &mut App) {
    super::jar_start::eventually("every tab landed", || {
        let _ = app
            .runtime
            .pane_starts
            .wait(std::time::Duration::from_millis(50));
        let _ = app.apply_pane_starts();
        super::jar_start::tabs(app)
            .tabs()
            .iter()
            .all(|t| !t.pane.starting())
    });
}

/// Make the pick a restore waits on once its jars have answered, as the
/// loop's drain does.
fn settle_pick(app: &mut App) {
    super::jar_start::eventually("the pick waiting on its jars is made", || {
        app.wait_for_judged_sessions(std::time::Duration::from_millis(50));
        let _ = app.apply_sessions_judged();
        app.state.session_pick.is_none()
    });
}

/// `n` jarred tabs running `cat`, left as a crash of spyc leaves them: each
/// jar and program running on, no owner. Each tab's id, socket and jar pid.
fn crashed_jars(dir: &std::path::Path, n: usize) -> (App, Vec<(String, std::path::PathBuf, i32)>) {
    let mut first = super::jar_start::jar_app(
        dir,
        super::jar_start::built_jar(),
        crate::pane::jar::place::HOLD,
    );
    let mut out = Vec::new();
    for _ in 0..n {
        assert!(first.open_pane_tab_in("cat", dir));
        super::jar_start::land(&mut first);
        let tabs = super::jar_start::tabs(&mut first);
        let socket = tabs
            .active()
            .jar_socket()
            .expect("a jarred tab")
            .to_path_buf();
        let id = tabs.active_info().id.clone();
        let pid = super::jar_start::jar_says(&socket, "pid")
            .expect("the jar answers")
            .parse()
            .expect("a pid");
        out.push((id, socket, pid));
    }
    let tabs = first.runtime.project_mut().pane_tabs.take().expect("tabs");
    for t in tabs.tabs() {
        t.pane.host.sever_jar();
    }
    drop(tabs);
    (first, out)
}

fn send_signal(pid: i32, s: rustix::process::Signal) {
    let _ = rustix::process::kill_process(rustix::process::Pid::from_raw(pid).expect("a pid"), s);
}

/// The jar sockets record `id` names, `when` naming the moment.
fn named_by(id: u64, when: &str) -> Vec<std::path::PathBuf> {
    let record = crate::state::sessions::load_manifests()
        .into_iter()
        .find(|m| m.id == id)
        .unwrap_or_else(|| panic!("record {id} is gone {when}"));
    record
        .jar_sockets()
        .map(std::path::Path::to_path_buf)
        .collect()
}

/// `t` on session 1, saved elsewhere, `n_stopped` jars of it stopped: the
/// take-over leaves those tabs out, keeps them in the record and doesn't
/// adopt it; a later restore, the jars answering, takes them back, the same
/// jars.
fn take_over_with_stopped(n_stopped: usize) {
    let dir = super::jar_start::short_dir();
    crate::state::with_state_root(dir.path(), || {
        let (_first, jars) = crashed_jars(dir.path(), n_stopped);
        let mut app = super::jar_start::jar_app(
            dir.path(),
            super::jar_start::built_jar(),
            crate::pane::jar::place::HOLD,
        );
        let place = app.runtime.jar_place.clone().expect("jars are on");
        let id_b = "0190f000-2037-7000-8000-00000000b2b2";
        let socket_b = place.socket(id_b);
        let mut saved: Vec<_> = jars
            .iter()
            .map(|(id, s, _)| elsewhere::tab("cat", crate_root(), id, s))
            .collect();
        saved.push(running_in_a_jar(elsewhere::tab(
            "cat",
            crate_root(),
            id_b,
            &socket_b,
        )));
        elsewhere::save_with(1, "ELSEWHERE_TEST", crate_root(), saved);
        for (_, _, pid) in &jars {
            send_signal(*pid, rustix::process::Signal::STOP);
        }
        app.show_session_picker();
        press(&mut app, KeyCode::Enter);
        assert!(!restored(&app), "premise: asked before restoring");
        press(&mut app, KeyCode::Char('t'));
        settle_pick(&mut app);
        let said = app.flash_text().map_or_default(str::to_string);
        assert!(restored(&app), "taking it over didn't restore it: {said:?}");
        for (_, _, pid) in &jars {
            send_signal(*pid, rustix::process::Signal::CONT);
        }
        settle_tabs(&mut app);
        let ids = tab_ids(&mut app);
        let after_take = named_by(1, "after the take-over");
        assert!(
            ids.iter().any(|i| i == id_b),
            "the answering tab didn't come back: {ids:?}"
        );
        for (id, socket, _) in &jars {
            assert!(
                !ids.contains(id),
                "a tab whose jar didn't answer was restored: {ids:?}; {said:?}"
            );
            assert!(
                after_take.contains(socket),
                "record 1 no longer names {} after the take-over: {after_take:?}",
                socket.display()
            );
        }
        assert_ne!(
            app.state.session_id,
            Some(1),
            "the take-over adopted record 1 though a jar didn't answer: {said:?}"
        );
        assert!(
            said.contains("didn't answer"),
            "the take-over doesn't say a jar didn't answer: {said:?}"
        );
        app.save_session();
        let after_save = named_by(1, "after the taker's save");
        for (_, socket, _) in &jars {
            assert!(
                after_save.contains(socket),
                "the taker's save dropped {} from record 1",
                socket.display()
            );
        }
        let tabs = app.runtime.project_mut().pane_tabs.take().expect("tabs");
        for t in tabs.tabs() {
            t.pane.host.sever_jar();
        }
        drop(tabs);
        drop(app);
        let mut later = super::jar_start::jar_app(
            dir.path(),
            super::jar_start::built_jar(),
            crate::pane::jar::place::HOLD,
        );
        let record = crate::state::sessions::load_manifests()
            .into_iter()
            .find(|m| m.id == 1)
            .expect("record 1");
        assert!(
            record.saved_where().is_none(),
            "premise: record 1 is this table's now"
        );
        let _ = later.restore_session(&record);
        settle_tabs(&mut later);
        let said = later.flash_text().map_or_default(str::to_string);
        let ids = tab_ids(&mut later);
        for (id, socket, pid) in &jars {
            let at = ids
                .iter()
                .position(|i| i == id)
                .unwrap_or_else(|| panic!("tab {id} never came back: {ids:?}; {said:?}"));
            assert!(
                super::jar_start::tabs(&mut later).tabs()[at].pane.adopted(),
                "tab {id} came back but its program wasn't taken back: {said:?}"
            );
            assert_eq!(
                super::jar_start::jar_says(socket, "pid").and_then(|p| p.parse::<i32>().ok()),
                Some(*pid),
                "tab {id}'s jar isn't the one that ran"
            );
        }
        assert_eq!(
            later.state.session_id,
            Some(1),
            "the later restore didn't adopt record 1: {said:?}"
        );
    });
}

/// #2037 at #1848's take-over: a jar that doesn't answer is left out, kept
/// in the record, and taken back by a later restore.
#[test]
fn a_take_over_leaves_a_stopped_jar_to_a_later_restore() {
    take_over_with_stopped(1);
}

/// [`a_take_over_leaves_a_stopped_jar_to_a_later_restore`], three jars.
#[test]
fn a_take_over_leaves_three_stopped_jars_to_a_later_restore() {
    take_over_with_stopped(3);
}

/// `c` on session 1, saved elsewhere, a jar of it stopped: a copy that
/// takes no jar of the record's, says where the session was saved, and
/// leaves the record as it was.
#[test]
fn a_copy_with_a_stopped_jar_takes_none_and_leaves_the_record() {
    let dir = super::jar_start::short_dir();
    crate::state::with_state_root(dir.path(), || {
        let (_first, jars) = crashed_jars(dir.path(), 1);
        let mut app = super::jar_start::jar_app(
            dir.path(),
            super::jar_start::built_jar(),
            crate::pane::jar::place::HOLD,
        );
        let saved: Vec<_> = jars
            .iter()
            .map(|(id, s, _)| elsewhere::tab("cat", crate_root(), id, s))
            .collect();
        let path = elsewhere::save_with(1, "ELSEWHERE_TEST", crate_root(), saved);
        let before = std::fs::read(&path).expect("read record 1");
        send_signal(jars[0].2, rustix::process::Signal::STOP);
        app.show_session_picker();
        press(&mut app, KeyCode::Enter);
        press(&mut app, KeyCode::Char('c'));
        let said = app.flash_text().map_or_default(str::to_string);
        send_signal(jars[0].2, rustix::process::Signal::CONT);
        assert!(restored(&app), "the copy didn't restore: {said:?}");
        assert!(
            said.contains(elsewhere::HOST),
            "the copy's flash doesn't say where it was saved: {said:?}"
        );
        let sockets: Vec<Option<std::path::PathBuf>> = super::jar_start::tabs(&mut app)
            .tabs()
            .iter()
            .map(|t| t.pane.jar_socket().map(std::path::Path::to_path_buf))
            .collect();
        assert!(
            !sockets.contains(&Some(jars[0].1.clone())),
            "the copy took the record's jar: {sockets:?}"
        );
        assert_eq!(
            std::fs::read(&path).expect("read record 1"),
            before,
            "the copy changed record 1"
        );
    });
}

/// The `-r` picker's row for a session saved elsewhere carries no status,
/// `running` least of all: spyc can't see it run (#1848).
#[test]
fn the_picker_marks_a_session_saved_elsewhere_with_no_status() {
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
            !row.contains("running") && !row.contains("checking") && !row.contains("no answer"),
            "the row of a session saved elsewhere carries a status: {row}"
        );
    });
}

/// #2037 at #1848's take-over: `t` on a session saved elsewhere, a jar of
/// it stopped, asks its jars off spyc's loop, as the picker's pick does: the
/// key is answered at once, saying it checks the jars, and nothing is
/// restored before they answer. A take-over that asks them on the loop
/// restores at the key, the stopped jar's wait spent first.
#[test]
fn a_take_over_asks_its_jars_off_spycs_loop() {
    let dir = super::jar_start::short_dir();
    crate::state::with_state_root(dir.path(), || {
        let (_first, jars) = crashed_jars(dir.path(), 1);
        let mut app = super::jar_start::jar_app(
            dir.path(),
            super::jar_start::built_jar(),
            crate::pane::jar::place::HOLD,
        );
        let saved: Vec<_> = jars
            .iter()
            .map(|(id, s, _)| elsewhere::tab("cat", crate_root(), id, s))
            .collect();
        elsewhere::save_with(1, "ELSEWHERE_TEST", crate_root(), saved);
        send_signal(jars[0].2, rustix::process::Signal::STOP);
        app.show_session_picker();
        press(&mut app, KeyCode::Enter);
        assert!(!restored(&app), "premise: asked before restoring");
        press(&mut app, KeyCode::Char('t'));
        let restored_at_once = restored(&app);
        let said = app.flash_text().map_or_default(str::to_string);
        send_signal(jars[0].2, rustix::process::Signal::CONT);
        settle_pick(&mut app);
        assert!(
            !restored_at_once && said.contains("checking"),
            "the take-over asked its jars on spyc's loop: restored at the key ({restored_at_once}), saying {said:?}"
        );
        assert!(restored(&app), "the take-over never restored the session");
    });
}

/// Session 1 saved elsewhere, the jar of its first tab stopped and the
/// second answering, and `t` on it: the take-over waits on the stopped jar.
/// The app, the app the tabs were crashed from, and the stopped jar's pid.
fn taking_over_a_stopped_jar(dir: &std::path::Path) -> (App, App, i32) {
    let (first, jars) = crashed_jars(dir, 2);
    let mut app = super::jar_start::jar_app(
        dir,
        super::jar_start::built_jar(),
        crate::pane::jar::place::HOLD,
    );
    let saved: Vec<_> = jars
        .iter()
        .map(|(id, s, _)| elsewhere::tab("cat", crate_root(), id, s))
        .collect();
    elsewhere::save_with(1, "ELSEWHERE_TEST", crate_root(), saved);
    send_signal(jars[0].2, rustix::process::Signal::STOP);
    app.show_session_picker();
    press(&mut app, KeyCode::Enter);
    press(&mut app, KeyCode::Char('t'));
    let said = app.flash_text().map_or_default(str::to_string);
    assert!(
        said.contains("checking") && !restored(&app),
        "premise: the take-over waits on the stopped jar: {said:?}"
    );
    (app, first, jars[0].2)
}

/// The jar sockets of the tabs of `app`'s project in view.
fn tab_sockets(app: &mut App) -> Vec<std::path::PathBuf> {
    if app.runtime.project_mut().pane_tabs.is_none() {
        return Vec::new();
    }
    super::jar_start::tabs(app)
        .tabs()
        .iter()
        .filter_map(|t| t.pane.jar_socket().map(std::path::Path::to_path_buf))
        .collect()
}

/// #2037 at #1848's take-over: while a take-over waits on its jars, `^a c`
/// and a command, as a person opens a tab, open none that the restore then
/// ends: a restore ends no tab it didn't make.
#[test]
fn a_take_over_ends_no_tab_it_didnt_make() {
    let dir = super::jar_start::short_dir();
    crate::state::with_state_root(dir.path(), || {
        let (mut app, _first, stopped) = taking_over_a_stopped_jar(dir.path());
        let _ = app.handle_key(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::CONTROL));
        press(&mut app, KeyCode::Char('c'));
        if let crate::app::Mode::Prompting(p) = &mut app.state.mode
            && matches!(p.kind, crate::app::PromptKind::PaneNewTabCmd { .. })
        {
            "cat".clone_into(&mut p.buffer);
            if let Some(editor) = p.editor.as_mut() {
                editor.set_content("cat");
            }
        }
        press(&mut app, KeyCode::Enter);
        if app.runtime.project_mut().pane_tabs.is_some() {
            super::jar_start::land(&mut app);
        }
        let opened = tab_sockets(&mut app);
        send_signal(stopped, rustix::process::Signal::CONT);
        settle_pick(&mut app);
        settle_tabs(&mut app);
        let said = app.flash_text().map_or_default(str::to_string);
        assert!(
            restored(&app),
            "the take-over never restored the session: {said:?}"
        );
        let now = tab_sockets(&mut app);
        for socket in &opened {
            assert!(
                now.contains(socket),
                "the take-over's restore ended the tab opened while it checked its jars ({}): \
                 {said:?}",
                socket.display()
            );
        }
    });
}

/// #2037 at #1848's take-over: closing what a take-over waits in drops it,
/// and says so, and that `spyc -r` restores it: its record is this spyc's
/// already.
#[test]
fn a_dropped_take_over_says_spyc_r_restores_it() {
    let dir = super::jar_start::short_dir();
    crate::state::with_state_root(dir.path(), || {
        let (mut app, _first, stopped) = taking_over_a_stopped_jar(dir.path());
        press(&mut app, KeyCode::Esc);
        let said = app.flash_text().map_or_default(str::to_string);
        let dropped = app.state.pending_sessions.is_none();
        send_signal(stopped, rustix::process::Signal::CONT);
        assert!(
            said.contains("take-over of") && said.contains("stopped") && said.contains("spyc -r"),
            "a dropped take-over doesn't say so, or that `spyc -r` restores it: {said:?}"
        );
        assert!(
            dropped,
            "the take-over said it was dropped, and wasn't: {said:?}"
        );
    });
}

/// #2215: while `spyc -r` asks whether to take over a session saved
/// elsewhere, the look for jars no spyc owns waits, as it waits on the
/// picker. Made then, it finds that session's jars with no owner and offers
/// them over the take-over that takes them.
#[test]
fn the_look_for_jars_no_spyc_owns_waits_on_the_take_over_question() {
    let dir = super::jar_start::short_dir();
    crate::state::with_state_root(dir.path(), || {
        let (_first, jars) = crashed_jars(dir.path(), 1);
        let mut app = super::jar_start::jar_app(
            dir.path(),
            super::jar_start::built_jar(),
            crate::pane::jar::place::HOLD,
        );
        let saved: Vec<_> = jars
            .iter()
            .map(|(id, s, _)| elsewhere::tab("cat", crate_root(), id, s))
            .collect();
        elsewhere::save_with(1, "ELSEWHERE_TEST", crate_root(), saved);
        app.show_session_picker();
        press(&mut app, KeyCode::Enter);
        assert!(
            matches!(
                &app.state.mode,
                crate::app::Mode::Prompting(p)
                    if matches!(p.kind, crate::app::PromptKind::RestoreElsewhere(..))
            ),
            "premise: spyc asks whether to take the session over"
        );
        assert!(
            !app.settle_orphan_jars(),
            "the look for jars no spyc owns started while spyc asks whether to take over \
             the session whose jars it would offer"
        );
        press(&mut app, KeyCode::Char('t'));
        settle_pick(&mut app);
        settle_tabs(&mut app);
        assert!(
            restored(&app),
            "premise: the take-over restored the session"
        );
        super::jar_orphans::look(&mut app);
        assert!(
            !super::jar_orphans::offering(&app),
            "the look offered a jar the take-over took: {:?}",
            app.flash_text()
        );
    });
}

/// #2239: the jar a take-over left alone because it didn't answer, which
/// the take-over said it kept saved for a later restore, is this spyc's:
/// asked (`spyc/holds`), it says it holds it, and once the jar answers
/// again the look for jars no spyc owns offers it neither to restore nor
/// to discard. Its other jar, which answered, is taken.
#[test]
fn a_take_overs_kept_jar_is_held_and_never_offered() {
    let dir = super::jar_start::short_dir();
    crate::state::with_state_root(dir.path(), || {
        let (_first, jars) = crashed_jars(dir.path(), 2);
        let mut app = super::jar_start::jar_app(
            dir.path(),
            super::jar_start::built_jar(),
            crate::pane::jar::place::HOLD,
        );
        let saved: Vec<_> = jars
            .iter()
            .map(|(id, s, _)| elsewhere::tab("cat", crate_root(), id, s))
            .collect();
        elsewhere::save_with(1, "ELSEWHERE_TEST", crate_root(), saved);
        send_signal(jars[0].2, rustix::process::Signal::STOP);
        app.show_session_picker();
        press(&mut app, KeyCode::Enter);
        press(&mut app, KeyCode::Char('t'));
        settle_pick(&mut app);
        let said = app.flash_text().map_or_default(str::to_string);
        send_signal(jars[0].2, rustix::process::Signal::CONT);
        settle_tabs(&mut app);
        assert!(
            said.contains("kept saved for a later restore"),
            "premise: the take-over says it kept the jar that didn't answer: {said:?}"
        );
        let socket = jars[0].1.clone();
        assert!(
            super::jar_start::jar_says(&socket, "pid").is_some(),
            "premise: the kept jar answers again"
        );
        assert_eq!(
            app.holds_jars(std::slice::from_ref(&socket)),
            [true],
            "asked, the taker says it doesn't hold the jar it kept for a later restore"
        );
        super::jar_orphans::look(&mut app);
        assert!(
            !super::jar_orphans::offering(&app),
            "the look offered the jar the take-over kept for a later restore: {:?}",
            app.flash_text()
        );
    });
}

/// #2325, #2326: the jar a take-over kept for a later restore stays in this
/// spyc's saves with its tab, unopened: a spyc started meanwhile finds it
/// listed by this spyc's session and asks it, and a handover's save gives it
/// to the spyc that takes the session, which takes it back. The other tab,
/// whose jar answered, is saved opened.
#[test]
fn a_take_overs_kept_jar_is_saved_with_its_tab_unopened() {
    let dir = super::jar_start::short_dir();
    crate::state::with_state_root(dir.path(), || {
        let (_first, jars) = crashed_jars(dir.path(), 2);
        let mut app = super::jar_start::jar_app(
            dir.path(),
            super::jar_start::built_jar(),
            crate::pane::jar::place::HOLD,
        );
        let saved: Vec<_> = jars
            .iter()
            .map(|(id, s, _)| elsewhere::tab("cat", crate_root(), id, s))
            .collect();
        elsewhere::save_with(1, "ELSEWHERE_TEST", crate_root(), saved);
        send_signal(jars[0].2, rustix::process::Signal::STOP);
        app.show_session_picker();
        press(&mut app, KeyCode::Enter);
        press(&mut app, KeyCode::Char('t'));
        settle_pick(&mut app);
        let said = app.flash_text().map_or_default(str::to_string);
        send_signal(jars[0].2, rustix::process::Signal::CONT);
        settle_tabs(&mut app);
        assert!(
            said.contains("kept saved for a later restore"),
            "premise: the take-over says it kept the jar that didn't answer: {said:?}"
        );
        let manifest = app.build_manifest();
        let tabs: Vec<(Option<std::path::PathBuf>, bool)> = (manifest.projects.iter())
            .flat_map(|p| &p.tabs)
            .map(|t| (t.jar_socket.clone(), t.unopened))
            .collect();
        assert!(
            tabs.contains(&(Some(jars[0].1.clone()), true)),
            "this spyc's save doesn't list the jar it kept for a later restore with its \
             tab, unopened: {tabs:?}"
        );
        assert!(
            tabs.contains(&(Some(jars[1].1.clone()), false)),
            "premise: the jar that answered is taken back, its tab opened: {tabs:?}"
        );
    });
}

/// The tabs of every session saved on disk now, each its jar and whether
/// it is kept unopened.
fn tabs_on_disk() -> Vec<(Option<std::path::PathBuf>, bool)> {
    let saved = crate::state::sessions::load_manifests();
    (saved.iter())
        .flat_map(|m| &m.projects)
        .flat_map(|p| &p.tabs)
        .map(|t| (t.jar_socket.clone(), t.unopened))
        .collect()
}

/// Every file in the sessions directory, with what it holds.
fn sessions_on_disk() -> Vec<(std::path::PathBuf, Vec<u8>)> {
    let dir = crate::state::sessions::sessions_dir().expect("a state root");
    let mut all: Vec<_> = (std::fs::read_dir(dir).into_iter().flatten().flatten())
        .map(|e| (e.path(), std::fs::read(e.path()).unwrap_or_default()))
        .collect();
    all.sort();
    all
}

/// #2340: a restore that keeps a jar for a later restore has saved it, its
/// tab unopened, by the time it says so, though no autosave has run: from
/// then on another spyc's look finds the jar listed by this spyc's session.
#[test]
fn a_restore_that_keeps_a_jar_has_saved_it_when_it_says_so() {
    let dir = super::jar_start::short_dir();
    crate::state::with_state_root(dir.path(), || {
        let (_first, jars) = crashed_jars(dir.path(), 2);
        let mut app = super::jar_start::jar_app(
            dir.path(),
            super::jar_start::built_jar(),
            crate::pane::jar::place::HOLD,
        );
        let saved: Vec<_> = jars
            .iter()
            .map(|(id, s, _)| elsewhere::tab("cat", crate_root(), id, s))
            .collect();
        elsewhere::save_with(1, "ELSEWHERE_TEST", crate_root(), saved);
        send_signal(jars[0].2, rustix::process::Signal::STOP);
        app.show_session_picker();
        press(&mut app, KeyCode::Enter);
        press(&mut app, KeyCode::Char('t'));
        settle_pick(&mut app);
        let said = app.flash_text().map_or_default(str::to_string);
        let on_disk = tabs_on_disk();
        send_signal(jars[0].2, rustix::process::Signal::CONT);
        settle_tabs(&mut app);
        assert!(
            said.contains("kept saved for a later restore"),
            "premise: the take-over says it kept the jar that didn't answer: {said:?}"
        );
        assert!(
            on_disk.contains(&(Some(jars[0].1.clone()), true)),
            "the restore said it kept a jar for a later restore before any save listed it with \
             its tab, unopened: on disk then {on_disk:?}"
        );
    });
}

/// #2100: when that save fails, the restore doesn't say it kept the jar
/// saved: it says why the session isn't, and that spyc tries again.
#[test]
fn a_restore_whose_save_of_a_kept_jar_fails_doesnt_say_it_is_saved() {
    let dir = super::jar_start::short_dir();
    crate::state::with_state_root(dir.path(), || {
        let (_first, jars) = crashed_jars(dir.path(), 2);
        let mut app = super::jar_start::jar_app(
            dir.path(),
            super::jar_start::built_jar(),
            crate::pane::jar::place::HOLD,
        );
        app.state.session_id = Some(88);
        std::fs::create_dir_all(dir.path().join("sessions/88.json"))
            .expect("put a folder where this session is saved");
        let saved: Vec<_> = jars
            .iter()
            .map(|(id, s, _)| elsewhere::tab("cat", crate_root(), id, s))
            .collect();
        elsewhere::save_with(1, "ELSEWHERE_TEST", crate_root(), saved);
        send_signal(jars[0].2, rustix::process::Signal::STOP);
        app.show_session_picker();
        press(&mut app, KeyCode::Enter);
        press(&mut app, KeyCode::Char('t'));
        settle_pick(&mut app);
        let said = app.flash_text().map_or_default(str::to_string);
        send_signal(jars[0].2, rustix::process::Signal::CONT);
        settle_tabs(&mut app);
        assert!(
            said.contains("for a later restore"),
            "premise: the take-over says it kept the jar that didn't answer: {said:?}"
        );
        assert!(
            !said.contains("kept saved")
                && said.contains("Is a directory")
                && said.contains("tries again"),
            "the restore says it saved what it couldn't: {said:?}"
        );
    });
}

/// #2340: a restore that keeps nothing saves no sooner than before: what it
/// restored is the autosave's to save, after its debounce.
#[test]
fn a_restore_that_keeps_nothing_leaves_its_save_to_the_autosave() {
    let dir = super::jar_start::short_dir();
    crate::state::with_state_root(dir.path(), || {
        let (_first, jars) = crashed_jars(dir.path(), 2);
        let mut app = super::jar_start::jar_app(
            dir.path(),
            super::jar_start::built_jar(),
            crate::pane::jar::place::HOLD,
        );
        let saved: Vec<_> = jars
            .iter()
            .map(|(id, s, _)| elsewhere::tab("cat", crate_root(), id, s))
            .collect();
        elsewhere::save_with(1, "ELSEWHERE_TEST", crate_root(), saved);
        app.show_session_picker();
        press(&mut app, KeyCode::Enter);
        press(&mut app, KeyCode::Char('t'));
        let taken = sessions_on_disk();
        settle_pick(&mut app);
        let said = app.flash_text().map_or_default(str::to_string);
        let after = sessions_on_disk();
        settle_tabs(&mut app);
        assert!(
            said.contains("restored") && !said.contains("kept saved for a later restore"),
            "premise: the take-over restored the session, every jar answering: {said:?}"
        );
        assert!(
            taken == after,
            "a restore that kept nothing saved before the autosave's debounce: {:?} became {:?}",
            taken.iter().map(|(p, _)| p).collect::<Vec<_>>(),
            after.iter().map(|(p, _)| p).collect::<Vec<_>>()
        );
    });
}
