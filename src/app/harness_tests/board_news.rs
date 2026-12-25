//! What the board (#2426) takes for news: a newer turn after one marked seen,
//! a second request, and what ends a "later" or doesn't.

use crossterm::event::KeyCode;
use serde_json::{Value, json};

use super::agent_board::{THREE, board, highlight, lines, press, settle, under};
use super::blocked_label::{hook_to, permission};
use super::many_agents::{Many, whereabouts, with_projects};
use super::*;
use crate::mcp_cmd::{McpCommand, McpResponse};
use crate::pane::{AgentActivity, TabInfo};

const SEEN: KeyCode = KeyCode::Char('s');
const LATER: KeyCode = KeyCode::Char('<');

/// spyc's status hook reports for project `i`'s agent in `tab`.
fn hook(t: &mut Many, i: usize, tab: usize, status: &str, payload: &Value) {
    let id = t.ids[i];
    t.app
        .as_project(id, |app| hook_to(app, Some(tab + 1), status, payload));
}

/// The agent in the first tab calls `report_status` itself.
fn says_done(app: &mut App) {
    let response = app.execute_mcp_command(McpCommand::ReportStatus {
        pane_id: None,
        pane: Some(1),
        status: "done".into(),
        ttl_ms: None,
        note: None,
        session_id: None,
        claude_home: None,
        claude_credential: None,
        hook_event: None,
    });
    assert!(matches!(response, McpResponse::Ok { .. }), "{response:?}");
}

fn stop() -> Value {
    json!({"hook_event_name":"Stop"})
}

fn prompt() -> Value {
    json!({"hook_event_name":"UserPromptSubmit"})
}

/// The heading `place` is listed under once the loop has settled, and its row.
fn listed(t: &mut Many, place: &str, secs: u64) -> (String, String) {
    settle(t, secs, &mut RunCtx::for_test());
    let lines = lines(&t.app).expect("the board is open");
    let at = lines.iter().position(|l| l.contains(place));
    let at = at.unwrap_or_else(|| panic!("no {place} in {lines:#?}"));
    let heading = lines[..at].iter().rfind(|l| !l.starts_with(' '));
    let heading = heading.expect("a heading over it");
    let name = heading.split(" (").next().expect("a name").to_owned();
    (name, lines[at].clone())
}

fn group(t: &mut Many, place: &str, secs: u64) -> String {
    listed(t, place, secs).0
}

/// An agent in `bproj` has finished, and the board is open on it.
fn finished(test: impl FnOnce(&mut Many)) {
    with_projects(THREE, 0, |t| {
        t.agent(0);
        t.agent(1);
        hook(t, 1, 0, "working", &prompt());
        settle(t, 0, &mut RunCtx::for_test());
        hook(t, 1, 0, "done", &stop());
        settle(t, 1, &mut RunCtx::for_test());
        board(t);
        assert_eq!(group(t, "bproj:1", 1), "Needs you", "premise");
        test(t);
    });
}

/// A turn that ends after `s`, its start unreported, is one the user hasn't
/// seen.
#[test]
fn a_finish_right_after_one_marked_seen_is_unseen() {
    finished(|t| {
        press(t, SEEN);
        assert_eq!(group(t, "bproj:1", 2), "Nothing new", "premise: seen");
        hook(t, 1, 0, "done", &stop());
        assert_eq!(group(t, "bproj:1", 3), "Needs you");
    });
}

/// So is a turn that starts and ends between two of the loop's walks.
#[test]
fn a_whole_turn_between_walks_after_s_is_unseen() {
    finished(|t| {
        press(t, SEEN);
        assert_eq!(group(t, "bproj:1", 2), "Nothing new", "premise: seen");
        hook(t, 1, 0, "working", &prompt());
        hook(t, 1, 0, "done", &stop());
        assert_eq!(group(t, "bproj:1", 3), "Needs you");
    });
}

/// The same two finishes end a "later".
#[test]
fn the_same_finishes_end_later() {
    for turn in [false, true] {
        finished(|t| {
            press(t, LATER);
            assert_eq!(group(t, "bproj:1", 2), "Later", "premise: put off");
            if turn {
                hook(t, 1, 0, "working", &prompt());
            }
            hook(t, 1, 0, "done", &stop());
            assert_eq!(group(t, "bproj:1", 3), "Needs you", "{turn}");
        });
    }
}

/// An agent that reports its own `done` before its turn ends has finished once:
/// the turn's `Stop` brings back neither a finish marked seen nor one put off.
#[test]
fn the_stop_after_an_agents_own_done_is_the_same_finish() {
    for (key, stays) in [(SEEN, "Nothing new"), (LATER, "Later")] {
        with_projects(THREE, 0, |t| {
            t.agent(0);
            t.agent(1);
            hook(t, 1, 0, "working", &prompt());
            settle(t, 0, &mut RunCtx::for_test());
            let id = t.ids[1];
            t.app.as_project(id, says_done);
            settle(t, 1, &mut RunCtx::for_test());
            board(t);
            assert_eq!(group(t, "bproj:1", 1), "Needs you", "premise");
            press(t, key);
            assert_eq!(group(t, "bproj:1", 2), stays, "premise");
            hook(t, 1, 0, "done", &stop());
            assert_eq!(group(t, "bproj:1", 3), stays);
            hook(t, 1, 0, "working", &prompt());
            hook(t, 1, 0, "done", &stop());
            assert_eq!(group(t, "bproj:1", 4), "Needs you", "the next turn's");
        });
    }
}

/// An agent put off that only draws its screen again, as at a resize, once its
/// report has run out, has nothing new to say.
#[test]
fn a_redraw_does_not_end_later() {
    finished(|t| {
        press(t, LATER);
        assert_eq!(group(t, "bproj:1", 400), "Later", "premise: put off");
        let drawn = t.at(401);
        t.edit(1, 0, |info| info.last_output_at = Some(drawn));
        settle(t, 401, &mut RunCtx::for_test());
        assert_eq!(group(t, "bproj:1", 420), "Later");
    });
}

/// Nor does a redraw make its finish a newer one.
#[test]
fn a_redraw_does_not_make_a_finish_newer() {
    finished(|t| {
        assert!(listed(t, "bproj:1", 3_700).1.contains(" 1h "), "premise");
        let drawn = t.at(3_701);
        t.edit(1, 0, |info| info.last_output_at = Some(drawn));
        settle(t, 3_701, &mut RunCtx::for_test());
        let (_, row) = listed(t, "bproj:1", 3_720);
        assert!(row.contains("finished") && row.contains(" 1h "), "{row}");
    });
}

/// A second request is as old as itself, not as the one before it.
#[test]
fn a_second_request_is_timed_from_itself() {
    with_projects(THREE, 0, |t| {
        t.agent(0);
        t.agent(1);
        hook(t, 1, 0, "blocked", &permission("Bash"));
        settle(t, 1, &mut RunCtx::for_test());
        board(t);
        press(t, LATER);
        assert_eq!(group(t, "bproj:1", 1_900), "Later", "premise");
        hook(t, 1, 0, "blocked", &permission("Edit"));
        let (heading, row) = listed(t, "bproj:1", 1_901);
        assert_eq!(heading, "Needs you");
        assert!(row.contains("Edit") && row.contains("<1m"), "{row}");
    });
}

/// A finish put off comes back when the agent then blocks, and `Space !` goes
/// there, though its tab has another number by then and an agent of another
/// project is put off too.
#[test]
fn one_put_off_that_blocks_comes_back_in_two_projects() {
    use AgentActivity::{Blocked, Done};
    with_projects(THREE, 0, |t| {
        t.agent(0);
        t.all_say(&[(1, Done, 1), (1, Done, 2), (2, Blocked, 3)]);
        board(t);
        for place in ["cproj:1", "bproj:2"] {
            highlight(t, place);
            press(t, LATER);
            assert_eq!(group(t, place, 4), "Later");
        }
        highlight(t, "cproj:1");
        t.close(1, 0);
        assert_eq!(group(t, "bproj:1", 5), "Later", "it moved up a place");
        hook(t, 1, 0, "blocked", &permission("Bash"));
        assert_eq!(group(t, "bproj:1", 6), "Needs you");
        assert_eq!(group(t, "cproj:1", 6), "Later");
        t.app.go_to_attention();
        assert_eq!(whereabouts(t), (1, 0));
    });
}

/// A tab restarted under the highlight has another pane, so what was put off
/// is gone with the old one, and the new agent is listed too.
#[test]
fn a_restarted_tab_is_listed_and_not_put_off() {
    use AgentActivity::Blocked;
    with_projects(THREE, 0, |t| {
        t.agent(0);
        t.all_say(&[(1, Blocked, 1)]);
        board(t);
        press(t, LATER);
        assert_eq!(group(t, "bproj:1", 2), "Later", "premise");
        t.edit(1, 0, |info| {
            *info = TabInfo::new("claude", info.cwd.clone());
        });
        settle(t, 3, &mut RunCtx::for_test());
        let lines = lines(&t.app).expect("the board is open");
        let rows = under(&lines, "Nothing new");
        assert!(rows.iter().any(|r| r.contains("bproj:1")), "{lines:#?}");
        press(t, KeyCode::Enter);
        assert_eq!(whereabouts(t).0, 0, "Enter went to an agent not shown");
    });
}
