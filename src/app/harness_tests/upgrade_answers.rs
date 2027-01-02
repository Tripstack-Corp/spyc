//! `spyc/upgrade` is answered before anything starts (#1408): the session's
//! spyc checks what an upgrade needs and says why it won't, rather than take
//! the request and fail where only its own screen shows it.

use super::jar_start::eventually;
use super::*;
use crate::mcp_cmd::{McpCommand, McpResponse};

/// With no newer spyc installed, the request is refused, saying so, and no
/// upgrade is left pending.
#[test]
fn an_upgrade_asked_with_no_newer_install_is_refused_before_it_starts() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let mut app = App::test_app(tmp.path().to_path_buf());
        let answer = app.execute_mcp_command(McpCommand::Upgrade { ask: 1 });
        assert!(
            matches!(&answer, McpResponse::Error { message } if message.contains("no newer spyc")),
            "{answer:?}"
        );
        assert!(!app.runtime.upgrade_pending, "an upgrade was left pending");
    });
}

/// A session in its own jar, a newer spyc installed: `spyc/upgrade` and
/// `:upgrade` both refuse for what `open` started, `what`, which runs outside
/// a jar and would end as spyc is replaced. Nothing is let go before that, and
/// `^d`, which ends nothing there, isn't refused.
fn refused_in_place(what: &str, open: impl FnOnce(&mut App, &std::path::Path)) {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        let mut app = App::test_app(dir.clone());
        app.state.session_name = Some("ANISE".into());
        app.runtime.own_jar = Some(crate::pane::jar::session::OwnJar::named(
            "ANISE",
            dir.join("ANISE.sock"),
        ));
        // Another file than the one installed.
        let older = dir.join("older");
        std::fs::write(&older, b"").unwrap();
        app.runtime.started_from = crate::app::detach::BinaryStamp::of(&older);
        open(&mut app, &dir);
        let why = format!("{what} runs outside a jar and would end");
        let answer = app.execute_mcp_command(McpCommand::Upgrade { ask: 1 });
        assert!(
            matches!(&answer, McpResponse::Error { message } if *message == format!("upgrade: {why}")),
            "{answer:?}"
        );
        assert!(!app.runtime.upgrade_pending, "an upgrade was left pending");
        app.upgrade();
        assert_eq!(
            app.flash_text(),
            Some(format!("can't upgrade: {why}").as_str())
        );
        assert!(
            !app.runtime.released && !app.state.should_quit,
            "it went on"
        );
        app.detach();
        assert!(app.runtime.detach_pending, "^d was refused");
        app.run_teardown();
    });
}

#[test]
fn an_upgrade_in_place_is_refused_for_what_runs_outside_a_jar() {
    refused_in_place("the tab sh", |app, dir| {
        app.open_tab_outside_a_jar("sh", dir);
    });
    refused_in_place("the capture ! cat", |app, _| app.capture_outside_a_jar());
    refused_in_place("task 1", |app, _| {
        app.capture_outside_a_jar();
        app.background_capture();
    });
}

/// One [`Giver`] at a time: the spycs this one took a session from are the
/// whole process's, which every test here shares.
static ONE_GIVER: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// A process that runs until this drops, standing for the spyc a session
/// was taken from.
struct Giver(
    std::process::Child,
    #[expect(dead_code, reason = "held until the process has gone")]
    std::sync::MutexGuard<'static, ()>,
);

impl Giver {
    fn new() -> Self {
        let one = ONE_GIVER
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        Self(Self::process(), one)
    }

    /// A process this spyc took a session from, running until its input ends.
    fn process() -> std::process::Child {
        use crate::fork_lock::Fork;
        let child = std::process::Command::new("cat")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .fork_spawn()
            .expect("spawn cat");
        crate::pane::jar::took_over_from(child.id());
        child
    }

    /// A second spyc this one took a session from, after this giver, that has
    /// gone.
    fn then_one_that_has_gone(&self) {
        let mut child = Self::process();
        drop(child.stdin.take());
        child.wait().expect("wait for cat");
    }

    /// Its process ends. No other test's giver runs before this drops, so what is
    /// asked of spyc until then is asked with none running.
    fn goes(&mut self) {
        drop(self.0.stdin.take());
        let _ = self.0.wait();
    }
}

impl Drop for Giver {
    fn drop(&mut self) {
        self.goes();
    }
}

/// A spyc in its session's own jar, a newer spyc installed since it started.
fn behind_in_its_own_jar(dir: &std::path::Path) -> App {
    let mut app = App::test_app(dir.to_path_buf());
    app.state.session_name = Some("ANISE".into());
    app.runtime.own_jar = Some(crate::pane::jar::session::OwnJar::named(
        "ANISE",
        dir.join("ANISE.sock"),
    ));
    let older = dir.join("older-spyc");
    std::fs::write(&older, "").unwrap();
    app.runtime.started_from = crate::app::detach::BinaryStamp::of(&older);
    app
}

/// A tab `sh` whose jar is starting, or, with `jar`, being taken back.
fn starting_tab(app: &mut App, dir: &std::path::Path, jar: Option<&std::path::Path>) {
    let (stand_in, _) = crate::pane::jar::starting_watched("", jar, SIZE);
    stand_in_tab(app, dir, stand_in);
}

const SIZE: (u16, u16) = (24, 80);

/// A tab `sh` whose pane stands in for its jar's, around `jar`.
fn stand_in_tab(app: &mut App, dir: &std::path::Path, jar: crate::pane::jar::Jarred) {
    let pane = crate::pane::Pane::standing_in(jar, true, SIZE, app.make_pane_wake()).unwrap();
    let entry = crate::pane::TabEntry::new(pane, crate::pane::TabInfo::new("sh", dir));
    app.runtime.project_mut().pane_tabs = Some(crate::pane::PaneTabs::new(entry));
}

/// The upgrade was refused, its answer naming `what`, and none is pending.
fn refused_for(app: &mut App, what: &str) {
    let answer = app.execute_mcp_command(McpCommand::Upgrade { ask: 1 });
    assert!(
        matches!(&answer, McpResponse::Error { message }
            if message.contains(what) && message.contains("being restored")
                && message.contains("or close it, which ends its program")),
        "{answer:?}"
    );
    assert!(!app.runtime.upgrade_pending, "an upgrade was left pending");
}

/// The upgrade was taken up.
fn taken_up(app: &mut App) {
    let answer = app.execute_mcp_command(McpCommand::Upgrade { ask: 1 });
    assert!(matches!(answer, McpResponse::Ok { .. }), "{answer:?}");
    assert!(std::mem::take(&mut app.runtime.upgrade_pending));
}

/// #2153: in a session's own jar, an upgrade is refused while a tab is
/// taken back and a spyc this one took its session from still runs, since
/// the image it `exec`s would read a jar that spyc still names as another
/// spyc's. A tab only starting names no jar that spyc could hold, and once
/// that spyc has gone the new image knows it for gone (#2225): neither
/// holds an upgrade up, however long the jar takes to answer.
#[test]
fn an_upgrade_waits_for_a_tab_taken_back_while_its_giver_runs() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let mut app = behind_in_its_own_jar(tmp.path());
        let mut giver = Giver::new();
        starting_tab(&mut app, tmp.path(), None);
        taken_up(&mut app);
        starting_tab(&mut app, tmp.path(), Some(&tmp.path().join("j.sock")));
        refused_for(&mut app, "the tab sh");
        giver.goes();
        taken_up(&mut app);
        drop(giver);
    });
}

/// #2153 for a background task, whose jar is taken back the same way.
#[test]
fn an_upgrade_waits_for_a_task_taken_back_while_its_giver_runs() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let mut app = behind_in_its_own_jar(tmp.path());
        let mut giver = Giver::new();
        app.restore_tasks(&[crate::state::sessions::SavedTask {
            title: "make".into(),
            cmd_display: "make".into(),
            jar_socket: tmp.path().join("t.sock"),
        }]);
        refused_for(&mut app, "task 1");
        giver.goes();
        taken_up(&mut app);
        drop(giver);
    });
}

/// #2153: the tab taken back is looked for in every open project, not only
/// the one in view.
#[test]
fn an_upgrade_waits_for_a_tab_taken_back_in_a_project_out_of_view() {
    let tmp = tempfile::tempdir().unwrap();
    let other = tmp.path().join("other");
    std::fs::create_dir(&other).unwrap();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let mut app = behind_in_its_own_jar(tmp.path());
        let first = app.state.active;
        app.ready_test_project(first, tmp.path());
        let _giver = Giver::new();
        starting_tab(&mut app, tmp.path(), Some(&tmp.path().join("j.sock")));
        let second = app.add_test_project(&other);
        app.switch_project(second);
        assert_eq!(app.state.active, second, "premise: the tab is out of view");
        refused_for(&mut app, "the tab sh");
    });
}

/// A tab that has closed is taken back by nothing, so no upgrade waits for
/// it, though its pane still stands in for its jar's.
#[test]
fn an_upgrade_waits_for_no_closed_tab() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let mut app = behind_in_its_own_jar(tmp.path());
        let _giver = Giver::new();
        let socket = tmp.path().join("j.sock");
        let ended = crate::pane::jar::Lost::Held;
        let jar = crate::pane::jar::ended_at("", ended, Some(&socket), SIZE);
        stand_in_tab(&mut app, tmp.path(), jar);
        let tabs = app.runtime.project_mut().pane_tabs.as_mut().unwrap();
        let pane = tabs.active_mut();
        eventually("the tab ended", || {
            pane.drain_output();
            pane.is_closed()
        });
        assert!(
            pane.starting() && pane.jar_socket().is_some(),
            "premise: only its close tells it from a tab being taken back"
        );
        taken_up(&mut app);
    });
}

/// #2153: every spyc a session was taken from may still hold the jar, not
/// only the last one: an upgrade waits while any of them runs.
#[test]
fn an_upgrade_waits_while_an_earlier_giver_runs() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let mut app = behind_in_its_own_jar(tmp.path());
        let mut giver = Giver::new();
        giver.then_one_that_has_gone();
        starting_tab(&mut app, tmp.path(), Some(&tmp.path().join("j.sock")));
        refused_for(&mut app, "the tab sh");
        giver.goes();
        taken_up(&mut app);
        drop(giver);
    });
}

/// A task whose jar has been taken back runs on in it through an upgrade,
/// as any other does: it is waited for only until its start lands.
#[test]
fn an_upgrade_waits_for_no_task_already_taken_back() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let mut app = behind_in_its_own_jar(tmp.path());
        let _giver = Giver::new();
        app.restore_tasks(&[crate::state::sessions::SavedTask {
            title: "make".into(),
            cmd_display: "make".into(),
            jar_socket: tmp.path().join("t.sock"),
        }]);
        refused_for(&mut app, "task 1");
        // What a landed start leaves: the task, its jar's socket, no start.
        // The stand-in is no jar, which a refusal of its own says, so the
        // question is put to this check alone.
        app.runtime.background_tasks.tasks[0].jar_start = None;
        assert_eq!(app.still_taken_back(), None);
    });
}
