//! A tab made a background task and a tab again is the tab its program was
//! started in (#2786): the program's environment names it, so what its agent
//! reports, claims and asks still lands there.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use super::agent_readiness::{agent_app, question_report};
use super::jar_start::{eventually, short_dir};
use super::*;
use crate::app::{PaneInput, PaneTarget};
use crate::mcp_cmd::{McpCommand, McpResponse};
use crate::pane::{AgentActivity, TabInfo};

/// A claude tab that has claimed a file, and the ids it had.
fn with_an_agent(test: impl FnOnce(&mut App, (String, String))) {
    let tmp = short_dir();
    crate::state::with_state_root(tmp.path(), || {
        let mut app = agent_app(&tmp, tmp.path(), "claude");
        let ids = ids(info(&app));
        let claimed = app.execute_mcp_command(McpCommand::RegisterScope {
            pane_id: Some(ids.0.clone()),
            pane: None,
            paths: vec!["src/a.rs".into()],
            intent: "editing".into(),
            pr: None,
            note: None,
        });
        assert!(matches!(claimed, McpResponse::Ok { .. }), "{claimed:?}");
        test(&mut app, ids);
    });
}

fn info(app: &App) -> &TabInfo {
    let tabs = app.runtime.project().pane_tabs.as_ref();
    tabs.expect("a tab").active_info()
}

fn ids(info: &TabInfo) -> (String, String) {
    (info.id.clone(), info.claim_owner.clone())
}

fn blocked(app: &mut App, pane: &str) -> McpResponse {
    app.execute_mcp_command(McpCommand::ReportStatus {
        pane_id: Some(pane.into()),
        pane: None,
        status: "blocked".into(),
        ttl_ms: None,
        note: None,
        session_id: None,
        claude_home: None,
        claude_credential: None,
        hook_event: None,
    })
}

#[test]
fn a_tab_that_was_a_task_for_a_while_gets_its_agents_reports_and_claims() {
    with_an_agent(|app, was| {
        app.demote_pane_to_task();
        // Seen as a `!` capture in between, too.
        app.foreground_task(None);
        app.background_capture();
        app.promote_task_to_pane(None);
        assert_eq!(ids(info(app)), was);
        let reported = blocked(app, &was.0);
        assert!(matches!(reported, McpResponse::Ok { .. }), "{reported:?}");
        assert_eq!(info(app).activity, AgentActivity::Blocked);
        let bound = app.answer_binding(McpCommand::Bind {
            pane_id: Some(was.0.clone()),
            cwd: None,
        });
        let McpResponse::Ok { message } = bound else {
            panic!("{bound:?}");
        };
        assert!(message.contains("\"pane\":true"), "{message}");
        // Closed, it holds no claim, as any tab.
        app.close_active_tab_now();
        assert_eq!(app.state.scope_registry.len(), 0);
    });
}

/// A codex question ends with its own answer, never at an Enter, after its
/// tab was a task for a while too.
#[test]
fn a_codex_question_waits_through_a_tabs_time_as_a_task() {
    let tmp = short_dir();
    crate::state::with_state_root(tmp.path(), || {
        let mut app = agent_app(&tmp, tmp.path(), "codex");
        question_report(&mut app, "codex-question-start", "PreToolUse", "call-1");
        app.demote_pane_to_task();
        let now = app.view.started_at;
        app.settle_agent_activity(now, &mut RunCtx::for_test());
        app.promote_task_to_pane(None);
        let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
        app.execute_pane_input(PaneTarget::Active, PaneInput::Key(enter), None, None);
        app.settle_agent_activity(now, &mut RunCtx::for_test());
        assert_eq!(info(&app).activity, AgentActivity::Blocked);
        question_report(&mut app, "codex-question-end", "PostToolUse", "call-1");
        assert_eq!(info(&app).activity, AgentActivity::Working);
    });
}

/// Two tabs of one id would each get the other's reports.
#[test]
fn an_id_another_tab_has_by_now_stays_that_tabs() {
    with_an_agent(|app, was| {
        app.demote_pane_to_task();
        assert!(app.open_landed_tab("cat"));
        let tabs = app.runtime.project_mut().pane_tabs.as_mut().unwrap();
        let other = tabs.active_info_mut();
        (other.id, other.claim_owner) = was.clone();
        app.promote_task_to_pane(None);
        let now = ids(info(app));
        assert_ne!(now.0, was.0);
        assert_ne!(now.1, was.1);
    });
}

/// The task's program has the id in its environment, so a tab restored from an
/// older save of the same session is given another.
#[test]
fn a_restored_tab_takes_no_id_a_task_keeps() {
    with_an_agent(|app, was| {
        app.demote_pane_to_task();
        let dir = app.state.default_pane_cwd();
        let saved: crate::state::sessions::SavedTab = serde_json::from_value(serde_json::json!({
            "command": "cat", "label": "cat", "cwd": dir, "pane_id": was.0,
        }))
        .unwrap();
        let start = crate::pane::tabs::StartEnv::Project;
        assert!(app.open_restored_pane_tab("cat", &dir, None, &saved, start));
        app.land_started_pane();
        assert_ne!(info(app).id, was.0);
        app.promote_task_to_pane(None);
        assert_eq!(ids(info(app)), was);
    });
}

#[test]
fn a_task_that_was_no_tab_becomes_a_tab_with_ids_of_its_own() {
    with_an_agent(|app, was| {
        app.demote_pane_to_task();
        app.start_landed_capture("cat", "cat", "cat");
        app.background_capture();
        app.promote_task_to_pane(None);
        let now = ids(info(app));
        assert!(now.0 != was.0 && now.1 != was.1);
        app.promote_task_to_pane(None);
        assert_eq!(ids(info(app)), was, "the task that was one");
    });
}

/// A saved task has no id of the tab it was, so a restore makes a tab of
/// another: the save keeps no claim that its agent could no longer end.
#[test]
fn a_save_keeps_no_claim_of_an_agent_that_is_a_task() {
    with_an_agent(|app, was| {
        let owners = |app: &mut App| -> Vec<String> {
            let claims = app.build_manifest().scope_claims;
            claims.into_iter().map(|claim| claim.owner).collect()
        };
        let own = std::slice::from_ref(&was.1);
        assert_eq!(owners(app), own, "premise: a tab's is kept");
        app.demote_pane_to_task();
        assert_eq!(app.state.scope_registry.len(), 1, "its agent runs on");
        assert_eq!(owners(app), [""; 0]);
        app.promote_task_to_pane(None);
        assert_eq!(owners(app), own);
    });
}

/// A tab's claims end with it, and so do those of a task that was a tab, when
/// its program ends.
#[test]
fn the_claims_of_an_agent_that_ends_as_a_task_end_too() {
    with_an_agent(|app, _| {
        app.demote_pane_to_task();
        assert_eq!(app.state.scope_registry.len(), 1, "its agent runs on");
        let task = &mut app.runtime.background_tasks.tasks[0];
        task.host.write_all(b"\x04").unwrap();
        eventually("the task has ended", || {
            app.drain_background_tasks();
            app.runtime.background_tasks.running_count() == 0
        });
        assert_eq!(app.state.scope_registry.len(), 0);
    });
}
