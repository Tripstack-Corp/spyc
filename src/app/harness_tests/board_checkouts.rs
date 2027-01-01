//! The agent board's branches and counts when they change under it (#2424,
//! #2427): a worktree taken away, a detached `HEAD`, two agents in one checkout
//! and a second turn end.

use std::path::Path;
use std::time::Duration;

use serde_json::{Value, json};

use crossterm::event::KeyCode;

use super::agent_board::{THREE, board, lines, press, settle};
use super::blocked_label::hook_to;
use super::many_agents::{Many, with_projects};
use super::project_tabs::agent_tab_in;
use super::*;
use crate::git::test_support::run_git;
use crate::patience::until_seen;

fn repo(dir: &Path) {
    run_git(dir, &["init", "-q", "--initial-branch", "trunk"]);
    run_git(dir, &["commit", "-q", "--allow-empty", "-m", "c1"]);
}

fn hook(t: &mut Many, status: &str, payload: &Value) {
    let id = t.ids[0];
    t.app
        .as_project(id, |app| hook_to(app, Some(1), status, payload));
}

/// A turn end that lists `kinds` of work.
fn stop(kinds: &[&str]) -> Value {
    let tasks: Vec<Value> = kinds.iter().map(|kind| json!({"type":kind})).collect();
    json!({"hook_event_name":"Stop", "session_crons":[], "background_tasks":tasks})
}

fn row(t: &Many, place: &str) -> String {
    let lines = lines(&t.app).expect("the board is open");
    let row = lines.iter().find(|l| l.contains(place));
    row.expect("its row").trim_end().to_owned()
}

/// Settle at `secs` until the row of `place` is as `done` wants it.
fn until_row(t: &mut Many, place: &str, secs: u64, done: impl Fn(&str) -> bool) {
    let last = std::cell::RefCell::new(String::new());
    until_seen(
        "the row",
        Duration::from_millis(5),
        || {
            settle(t, secs, &mut RunCtx::for_test());
            let row = row(t, place);
            let found = done(&row);
            *last.borrow_mut() = row;
            found
        },
        || last.borrow().clone(),
    );
}

/// Settle at `secs` until no worker is out, so the row says what was read.
fn looked(t: &mut Many, secs: u64) {
    until_seen(
        "every look to land",
        Duration::from_millis(5),
        || {
            settle(t, secs, &mut RunCtx::for_test());
            t.app.runtime.pickers.boards.places.all_landed()
        },
        String::new,
    );
}

/// The agent of the first project works in a worktree at `tree`, which is then
/// removed, and the agent prints. What its row says after that.
fn after_removal(t: &mut Many, tree: &Path) -> String {
    let home = t.home(0);
    let at = tree.to_str().expect("a UTF-8 path");
    run_git(&home, &["worktree", "add", "-q", "-b", "feat/rows", at]);
    let id = t.ids[0];
    t.agent(0);
    agent_tab_in(&mut t.app, id, tree, "claude");
    board(t);
    until_row(t, "aproj:2", 1, |row| row.contains("feat/rows"));
    run_git(&home, &["worktree", "remove", "--force", at]);
    let printed = t.at(5);
    t.edit(0, 1, |info| info.last_output_at = Some(printed));
    settle(t, 8, &mut RunCtx::for_test());
    looked(t, 8);
    row(t, "aproj:2")
}

/// A worktree kept inside its repository, as `.claude/worktrees` is, is
/// removed under its agent: the agent isn't on the branch of the repository
/// around it.
#[test]
fn a_removed_inner_worktree_is_not_the_outer_branch() {
    with_projects(THREE, 0, |t| {
        let home = t.home(0);
        repo(&home);
        let row = after_removal(t, &home.join(".claude/worktrees/rows"));
        assert!(!row.contains("trunk"), "{row:?}");
    });
}

/// One beside its repository leaves a row with no branch.
#[test]
fn a_removed_worktree_has_no_branch() {
    with_projects(THREE, 0, |t| {
        let home = t.home(0);
        repo(&home);
        let row = after_removal(t, &home.with_file_name("rows-tree"));
        assert!(row.ends_with("idle"), "{row:?}");
    });
}

/// A detached `HEAD` shows its commit.
#[test]
fn a_detached_head_shows_its_commit() {
    with_projects(THREE, 0, |t| {
        let home = t.home(0);
        repo(&home);
        run_git(&home, &["checkout", "-q", "--detach"]);
        t.agent(0);
        board(t);
        looked(t, 1);
        let row = row(t, "aproj:1");
        let last = row.rsplit("  ").next().unwrap_or_default();
        assert!(
            last.len() == 7 && last.chars().all(|c| c.is_ascii_hexdigit()),
            "{row:?}"
        );
    });
}

/// Two agents in one checkout, one of which switches its branch and prints:
/// the board never gives the one checkout two branches.
#[test]
fn two_agents_in_one_checkout_are_on_one_branch() {
    with_projects(THREE, 0, |t| {
        let home = t.home(0);
        repo(&home);
        t.agent(0);
        t.agent(0);
        board(t);
        looked(t, 1);
        run_git(&home, &["checkout", "-q", "-b", "next"]);
        let printed = t.at(5);
        t.edit(0, 0, |info| info.last_output_at = Some(printed));
        settle(t, 8, &mut RunCtx::for_test());
        looked(t, 8);
        assert!(row(t, "aproj:1").ends_with("next"), "premise");
        let other = row(t, "aproj:2");
        assert!(other.ends_with("next"), "{other:?}");
    });
}

/// A turn end with less work running than the one before it, no prompt
/// between them, as when a `Stop` hook sends Claude on: the row counts what
/// the last one listed.
#[test]
fn a_second_turn_end_counts_down() {
    with_projects(THREE, 0, |t| {
        t.agent(0);
        hook(t, "waiting", &stop(&["shell", "shell", "subagent"]));
        board(t);
        hook(t, "waiting", &stop(&["shell"]));
        settle(t, 1, &mut RunCtx::for_test());
        let row = row(t, "aproj:1");
        assert!(row.ends_with("waiting: 1 shell"), "{row:?}");
    });
}

/// A branch that was read stays on its row while the board's help, or what an agent
/// posted, is over the board.
#[test]
fn a_branch_stays_under_what_covers_the_board() {
    with_projects(THREE, 0, |t| {
        let home = t.home(0);
        repo(&home);
        t.agent(0);
        super::board_posts::posts(t, 0, 0, json!({"text": "it builds"}));
        for keys in ["H", "u", "uH"] {
            t.app.clear_pager();
            settle(t, 1, &mut RunCtx::for_test());
            board(t);
            looked(t, 1);
            settle(t, 1, &mut RunCtx::for_test());
            assert!(row(t, "aproj:1").contains("trunk"), "premise");
            for key in keys.chars() {
                press(t, KeyCode::Char(key));
                settle(t, 2, &mut RunCtx::for_test());
            }
            for _ in keys.chars() {
                press(t, KeyCode::Char('q'));
            }
            settle(t, 3, &mut RunCtx::for_test());
            let row = row(t, "aproj:1");
            assert!(row.contains("trunk"), "after {keys}: {row:?}");
        }
    });
}
