//! A call that acts on its caller's own tab, from a connection bound to no
//! tab, acts on no tab and says so: never on the tab the user has focused
//! (#2190).

use super::agent_readiness::agent_app;
use super::jar_start::short_dir;
use super::*;
use crate::mcp_cmd::{McpCommand, McpRequest, McpResponse};
use crate::pane::jar::test_dir::TestDir;

/// Serve `command` as the loop serves one from socket connection 7, which
/// is bound to no tab, and return its reply.
fn from_an_unbound_connection(app: &mut App, command: McpCommand) -> McpResponse {
    let (reply, rx) = std::sync::mpsc::channel();
    app.route_mcp_request(McpRequest {
        command,
        reply,
        project: None,
        pane_id: None,
        conn: Some(7),
    });
    rx.try_recv().expect("answered inline")
}

/// Two Claude tabs, the first focused.
fn two_agents(jars: &TestDir, dir: &std::path::Path) -> App {
    let mut app = agent_app(jars, dir, "claude");
    assert!(app.open_landed_tab_in("cat", dir));
    let tabs = app.runtime.project_mut().pane_tabs.as_mut().expect("tabs");
    tabs.active_info_mut().command = "claude".into();
    tabs.switch_to(0);
    app
}

fn focused(app: &App) -> &crate::pane::TabInfo {
    let tabs = app.runtime.project().pane_tabs.as_ref().expect("tabs");
    tabs.active_info()
}

#[test]
fn a_report_from_a_connection_bound_to_no_tab_lands_on_none() {
    let tmp = short_dir();
    crate::state::with_state_root(tmp.path(), || {
        let mut app = two_agents(&tmp, tmp.path());
        let answer = from_an_unbound_connection(
            &mut app,
            McpCommand::ReportStatus {
                pane_id: None,
                pane: None,
                status: "blocked".into(),
                ttl_ms: None,
                note: None,
                session_id: None,
                claude_home: None,
                claude_credential: None,
                hook_event: None,
            },
        );
        let McpResponse::Error { message } = answer else {
            panic!("served on the focused tab: {answer:?}");
        };
        assert!(message.contains("names no tab"), "{message}");
        assert!(
            focused(&app).last_reported.is_none(),
            "the focused tab kept it"
        );
        assert_ne!(focused(&app).activity, crate::pane::AgentActivity::Blocked);
    });
}

#[test]
fn a_scope_claim_from_a_connection_bound_to_no_tab_is_refused() {
    let tmp = short_dir();
    crate::state::with_state_root(tmp.path(), || {
        let mut app = two_agents(&tmp, tmp.path());
        let answer = from_an_unbound_connection(
            &mut app,
            McpCommand::RegisterScope {
                pane_id: None,
                pane: None,
                paths: vec!["src/a.rs".into()],
                intent: "merging".into(),
                pr: None,
                note: None,
            },
        );
        assert!(matches!(answer, McpResponse::Error { .. }), "{answer:?}");
        assert!(
            app.state.scope_registry.is_empty(),
            "claimed for the focused tab"
        );
    });
}

#[test]
fn a_scope_wait_from_a_connection_bound_to_no_tab_is_refused() {
    let tmp = short_dir();
    crate::state::with_state_root(tmp.path(), || {
        let mut app = two_agents(&tmp, tmp.path());
        let answer = from_an_unbound_connection(
            &mut app,
            McpCommand::WaitForScopeClear {
                pane_id: None,
                pane: None,
                paths: vec!["src/a.rs".into()],
                timeout_ms: 10,
                call: None,
            },
        );
        assert!(matches!(answer, McpResponse::Error { .. }), "{answer:?}");
    });
}
