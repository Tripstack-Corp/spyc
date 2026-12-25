//! Each row of the agent board says the branch its agent works on, and the
//! worktree when that isn't its project's own (#2424), read off the loop.

use std::path::Path;
use std::time::Duration;

use super::agent_board::{THREE, board, lines, settle};
use super::many_agents::{Many, with_projects};
use super::project_tabs::agent_tab_in;
use super::*;
use crate::git::test_support::run_git;
use crate::patience::until_seen;

/// A repository at `dir` with one commit on `branch`.
fn repo(dir: &Path, branch: &str) {
    run_git(dir, &["init", "-q", "--initial-branch", branch]);
    run_git(dir, &["commit", "-q", "--allow-empty", "-m", "c1"]);
}

/// The row that names `place`.
fn row(t: &Many, place: &str) -> String {
    let lines = lines(&t.app).expect("the board is open");
    let row = lines.iter().find(|l| l.contains(place));
    row.unwrap_or_else(|| panic!("no {place} in {lines:#?}"))
        .clone()
}

/// Settle at `secs` until `place`'s row ends in `says`.
fn shows(t: &mut Many, place: &str, says: &str, secs: u64) {
    let last = std::cell::RefCell::new(String::new());
    until_seen(
        "a row's branch",
        Duration::from_millis(5),
        || {
            settle(t, secs, &mut RunCtx::for_test());
            let row = row(t, place);
            let done = row.trim_end().ends_with(says);
            *last.borrow_mut() = row;
            done
        },
        || last.borrow().clone(),
    );
}

/// An agent in its project's own worktree shows its branch alone, one in
/// another worktree that too, and one outside any repository neither.
#[test]
fn a_row_says_its_branch_and_a_worktree_not_the_projects() {
    with_projects(THREE, 0, |t| {
        let home = t.home(0);
        repo(&home, "trunk");
        let tree = home.with_file_name("rows-tree");
        let at = tree.to_str().expect("a UTF-8 path");
        run_git(&home, &["worktree", "add", "-q", "-b", "feat/rows", at]);
        t.agent(0);
        let id = t.ids[0];
        agent_tab_in(&mut t.app, id, &tree, "claude");
        t.agent(2);
        board(t);
        shows(t, "aproj:1", "  trunk", 1);
        shows(t, "aproj:2", "  feat/rows in rows-tree", 1);
        let outside = row(t, "cproj:1");
        assert!(outside.trim_end().ends_with("idle"), "{outside:?}");
    });
}

/// A branch switched while the board is open shows once the agent has
/// printed something since, the wake the board has anyway.
#[test]
fn a_row_follows_its_agent_to_another_branch() {
    with_projects(THREE, 0, |t| {
        let home = t.home(0);
        repo(&home, "trunk");
        t.agent(0);
        board(t);
        shows(t, "aproj:1", "  trunk", 1);
        run_git(&home, &["checkout", "-q", "-b", "next"]);
        let printed = t.at(5);
        t.edit(0, 0, |info| info.last_output_at = Some(printed));
        shows(t, "aproj:1", "  next", 8);
    });
}

/// A branch is text spyc didn't write: it shows cleaned.
#[test]
fn a_branch_shows_escaped() {
    with_projects(THREE, 0, |t| {
        repo(&t.home(0), "a\u{202e}b");
        t.agent(0);
        board(t);
        shows(t, "aproj:1", r"  a\u{202e}b", 1);
    });
}
