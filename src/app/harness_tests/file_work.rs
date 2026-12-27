//! A copy still running as spyc's process goes: it runs in that process, not in a
//! jar, so it ends half done. Every way out with someone to ask says so first, and
//! one that another spyc asks for is refused.

use super::*;
use crate::app::file_ops::FileOp;
use crate::fork_lock::Fork as _;
use crate::mcp_cmd::{McpResponse, ReleaseAnswer};

const SAID: &str = "dest is still running and would be cut short";

/// An app whose copy of `a.txt` to `dest` runs: the one there is a pipe, which it
/// waits for a reader of. What `check` is handed reads it, and sees the copy done.
fn while_copying(check: impl FnOnce(&mut App, &dyn Fn(&mut App))) {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        let (from, dest) = (dir.join("a.txt"), dir.join("dest"));
        let pipe = dest.join("a.txt");
        std::fs::create_dir(&dest).unwrap();
        std::fs::write(&from, "all of it\n").unwrap();
        let made = std::process::Command::new(crate::fork_lock::tool("mkfifo"))
            .arg(&pipe)
            .fork_status();
        assert!(made.unwrap().success(), "mkfifo");
        let mut app = App::test_app(dir);
        app.state.session_name = Some("ANISE".into());
        app.spawn_file_op(FileOp::Copy {
            paths: vec![from],
            dest,
        });
        let finish = |app: &mut App| {
            assert_eq!(std::fs::read_to_string(&pipe).unwrap(), "all of it\n");
            crate::patience::until(
                "the copy lands",
                std::time::Duration::from_millis(5),
                || app.apply_file_outcomes().0,
            );
        };
        check(&mut app, &finish);
    });
}

fn question(app: &App) -> String {
    match &app.state.mode {
        Mode::Prompting(p) => p.prefix.clone(),
        Mode::Normal => String::new(),
    }
}

fn answer(app: &mut App, key: char) {
    app.handle_leave_confirm_key(KeyEvent::from(KeyCode::Char(key)));
}

fn asks(app: &App, verb: &str) {
    let question = question(app);
    assert!(question.starts_with("the copy to "), "{question:?}");
    assert!(
        question.ends_with(&format!("{SAID} — {verb} anyway? [y/N] ")),
        "{question:?}"
    );
}

/// `spyc attach -d` in another terminal, whose user can't see that a copy runs.
#[test]
fn a_session_isnt_taken_while_a_copy_runs_and_is_after() {
    use crate::mcp_cmd::McpCommand;
    while_copying(|app, finish| {
        app.state.session_id = Some(7);
        let asked = |app: &mut App| {
            let (ask, _outcome) = crate::mcp::DetachAsk::of(7, 1);
            app.execute_mcp_command(McpCommand::Detach { ask })
        };
        let during = asked(app);
        let begun = app.runtime.handover_state.asked;
        finish(app);
        assert!(!begun, "refused and begun");
        assert!(
            matches!(&during, McpResponse::Error { message }
                if message.contains("the copy to ") && message.ends_with(SAID)),
            "{during:?}"
        );
        assert!(matches!(asked(app), McpResponse::Ok { .. }));
    });
}

#[test]
fn a_quit_asks_while_a_copy_runs_and_not_after() {
    while_copying(|app, finish| {
        app.quit_command();
        let asked = question(app);
        let went = app.state.should_quit;
        app.state.mode = Mode::Normal;
        app.request_quit();
        let flash = app.flash_text().unwrap_or_default().to_string();
        finish(app);
        assert!(!went, "`:q` cut the copy short unasked");
        assert!(
            asked.contains(SAID) && asked.contains("quit anyway?"),
            "{asked:?}"
        );
        assert!(
            !asked.contains("^d"),
            "a detach would end it too: {asked:?}"
        );
        assert!(flash.contains(SAID), "{flash:?}");
        app.quit_command();
        assert!(
            app.state.should_quit,
            "asked for nothing: {:?}",
            question(app)
        );
    });
}

#[test]
fn a_detach_that_moves_the_session_asks_while_a_copy_runs() {
    while_copying(|app, finish| {
        app.detach();
        asks(app, "detach");
        answer(app, 'n');
        assert!(!app.runtime.handover_state.asked, "a no detached");
        app.detach();
        answer(app, 'y');
        assert!(app.runtime.handover_state.asked, "a yes didn't detach");
        finish(app);
    });
}

/// In spyc's own jar it only frees the terminal: the copy goes on, and a quit says
/// that a detach would leave it running.
#[test]
fn a_detach_in_spycs_own_jar_asks_nothing() {
    while_copying(|app, finish| {
        let at = app.state.cur().listing.dir.join("ANISE.sock");
        app.runtime.own_jar = Some(crate::pane::jar::session::OwnJar::named("ANISE", at));
        app.detach();
        assert_eq!(question(app), "");
        assert!(app.runtime.detach_pending);
        app.quit_command();
        assert!(question(app).contains("^d detaches"), "{:?}", question(app));
        finish(app);
    });
}

/// `:upgrade` ends the process, in a jar of its own too.
#[test]
fn an_upgrade_asks_while_a_copy_runs() {
    for own_jar in [false, true] {
        while_copying(|app, finish| {
            let dir = app.state.cur().listing.dir.clone();
            app.runtime.started_from = crate::app::detach::BinaryStamp::of(&dir.join("a.txt"));
            app.agree_to_installed();
            if own_jar {
                let at = dir.join("ANISE.sock");
                app.runtime.own_jar = Some(crate::pane::jar::session::OwnJar::named("ANISE", at));
            }
            app.upgrade();
            asks(app, "upgrade");
            assert!(!app.state.should_quit);
            finish(app);
        });
    }
}

/// No one need be there to answer: `spyc attach`'s upgrade, and another spyc's
/// `:attach`.
#[test]
fn another_spyc_is_refused_while_a_copy_runs() {
    while_copying(|app, finish| {
        let a_file = app.state.cur().listing.dir.join("a.txt");
        app.runtime.started_from = crate::app::detach::BinaryStamp::of(&a_file);
        let upgrade = app.accept_upgrade(1);
        let (_say, answer) = ReleaseAnswer::new(None);
        let release = app.release_session(answer);
        finish(app);
        for told in [upgrade, release] {
            assert!(
                matches!(&told, McpResponse::Error { message } if message.contains(SAID)),
                "{told:?}"
            );
        }
    });
}
