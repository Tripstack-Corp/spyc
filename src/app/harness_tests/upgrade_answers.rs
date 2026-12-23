//! `spyc/upgrade` is answered before anything starts (H7): the session's spyc
//! checks what an upgrade needs and says why it won't, rather than take the
//! request and fail where only its own screen shows it.

use super::*;
use crate::mcp_cmd::{McpCommand, McpResponse};

/// With no newer spyc installed, the request is refused, saying so, and no
/// upgrade is left pending.
#[test]
fn an_upgrade_asked_with_no_newer_install_is_refused_before_it_starts() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let mut app = App::test_app(tmp.path().to_path_buf());
        let answer = app.execute_mcp_command(McpCommand::Upgrade);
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
        let answer = app.execute_mcp_command(McpCommand::Upgrade);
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
        assert!(app.open_pane_tab_in("sh", dir));
    });
    refused_in_place("the capture ! cat", |app, _| {
        app.start_capture("exec cat", "cat", "cat");
    });
    refused_in_place("task 1", |app, _| {
        app.start_capture("exec cat", "cat", "cat");
        app.background_capture();
    });
}
