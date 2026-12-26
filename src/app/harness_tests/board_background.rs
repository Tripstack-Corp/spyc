//! A row of the agent board counts the background shells and helpers its agent
//! says it has running (#2427): counts alone, and none for an agent that
//! doesn't say.

use serde_json::{Value, json};

use super::agent_board::{THREE, board, lines, settle};
use super::blocked_label::hook_to;
use super::many_agents::{Many, with_projects};
use super::*;
use crate::agent::agy_statusline::{AgyStatusline, AgySubagent};
use crate::agent::claude_statusline::Statusline;

/// The hook reports for the first project's agent.
fn hook(t: &mut Many, status: &str, payload: &Value) {
    let id = t.ids[0];
    t.app
        .as_project(id, |app| hook_to(app, Some(1), status, payload));
}

/// A turn that ends with `tasks` in the background.
fn stop(tasks: &Value) -> Value {
    json!({"hook_event_name":"Stop", "session_crons":[], "background_tasks":tasks})
}

/// Two shells and a helper, with all that Claude Code says of them.
fn work() -> Value {
    json!([
        {"id":"b1", "type":"shell", "status":"running", "description":"private-desc",
         "command":"private-command"},
        {"id":"a1", "type":"subagent", "status":"running", "description":"private-desc",
         "agent_type":"private-type"},
        {"id":"b2", "type":"shell", "status":"running", "command":"private-command"}
    ])
}

/// The first agent's row on the board, settled at `secs`.
fn row(t: &mut Many, secs: u64) -> String {
    if lines(&t.app).is_none() {
        board(t);
    }
    settle(t, secs, &mut RunCtx::for_test());
    let lines = lines(&t.app).expect("the board is open");
    let row = lines.iter().find(|l| l.contains("aproj:1"));
    row.expect("its row").trim_end().to_owned()
}

/// A Claude that ended its turn with work running says how much of each kind,
/// and nothing of what it is. Its next turn may have ended some or started
/// more, so the count goes with the prompt.
#[test]
fn a_waiting_agent_counts_its_shells_and_helpers() {
    with_projects(THREE, 0, |t| {
        t.agent(0);
        hook(t, "waiting", &stop(&work()));
        let waiting = row(t, 1);
        assert!(
            waiting.ends_with("waiting: 2 shells, 1 helper"),
            "{waiting:?}"
        );
        hook(t, "working", &json!({"hook_event_name":"UserPromptSubmit"}));
        let working = row(t, 2);
        assert!(working.ends_with("working"), "{working:?}");
    });
}

/// An agent's own words on what it waits for stay, the count after them, and
/// Claude's nudge that it sits idle changes neither.
#[test]
fn the_count_follows_an_agents_own_note() {
    with_projects(THREE, 0, |t| {
        t.agent(0);
        hook(t, "waiting", &stop(&work()));
        t.edit(0, 0, |info| {
            info.reported.as_mut().expect("a report").note = Some("CI on #641".to_owned());
        });
        let nudge = json!({"hook_event_name":"Notification", "notification_type":"idle_prompt"});
        hook(t, "done", &nudge);
        let row = row(t, 1);
        assert!(
            row.ends_with("waiting: CI on #641 \u{b7} 2 shells, 1 helper"),
            "{row:?}"
        );
    });
}

/// An agent that says nothing of background work has no count, not a 0, and
/// one with none running has no more to say than that it finished.
#[test]
fn an_agent_that_does_not_say_has_no_count() {
    for payload in [json!({"hook_event_name":"Stop"}), stop(&json!([]))] {
        with_projects(THREE, 0, |t| {
            t.agent(0);
            hook(t, "done", &payload);
            let row = row(t, 1);
            assert!(row.ends_with("finished"), "{row:?}");
        });
    }
}

/// Antigravity's statusline says what runs whatever the agent is doing.
#[test]
fn an_agy_at_work_counts_what_its_statusline_says() {
    with_projects(THREE, 0, |t| {
        t.agent(0);
        hook(t, "working", &json!({"hook_event_name":"UserPromptSubmit"}));
        let helper = |running| AgySubagent {
            name: "private-name".to_owned(),
            running,
        };
        let agy = AgyStatusline {
            subagents: vec![helper(true), helper(false)],
            task_count: 2,
            ..AgyStatusline::default()
        };
        t.edit(0, 0, |info| {
            let line = Statusline {
                agy: Some(agy),
                ..Statusline::default()
            };
            info.statusline = Some((line, jiff::Timestamp::now()));
        });
        let row = row(t, 1);
        assert!(
            row.ends_with("working \u{b7} 1 helper, 2 other tasks"),
            "{row:?}"
        );
    });
}
