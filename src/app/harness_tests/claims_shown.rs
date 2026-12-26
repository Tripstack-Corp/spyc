//! Whose claims show on which file (#2443): another checkout's, an earlier
//! agent's, a link's, a new file's and a renewed one's.

use std::time::Duration;

use super::claimed_files::{bar, claims, files, on, said, settle};
use super::claude_home::tick;
use super::many_agents::Many;
use super::process_cwd::{CwdGuard, crate_dir};
use crate::app::RunCtx;
use crate::app::shell_agents::Change;
use crate::git::test_support::run_git;
use crate::mcp_cmd::McpCommand;
use crate::pane::{AgentActivity, RunningAgent};
use crate::patience::until_seen;
use crate::state::sessions::AgentKind;

/// A worktree of the first project at `.claude/worktrees/feat`, with `src/a.rs`
/// in it, and the user there.
fn inside_a_nested_worktree(t: &mut Many) {
    let tree = t.home(0).join(".claude/worktrees/feat");
    let at = tree.to_str().unwrap();
    run_git(&t.home(0), &["worktree", "add", "-q", "-b", "feat", at]);
    std::fs::create_dir_all(tree.join("src")).unwrap();
    std::fs::write(tree.join("src/a.rs"), "x\n").unwrap();
    t.app.state.chdir(&tree.join("src")).unwrap();
    on(t, "a.rs");
}

/// A claim on a whole checkout, or on a folder of it, is on no file of a
/// worktree kept inside it.
#[test]
fn a_checkouts_claim_is_not_on_the_worktree_inside_it() {
    files(|t| {
        t.agent(0);
        inside_a_nested_worktree(t);
        for path in [".", "**", ".claude", ".claude/**", ".claude/*"] {
            let claim = claims(t, 0, 0, &[path]);
            assert_eq!(said(t), None, "{path}");
            t.app
                .execute_mcp_command(McpCommand::ReleaseScope { id: claim });
        }
        claims(t, 0, 0, &["src"]);
        assert!(said(t).is_some(), "the same file of the repository");
    });
}

/// The row of a worktree's folder shows the claim on that worktree, and none
/// on the checkout around it.
#[test]
fn a_worktrees_folder_shows_its_own_claims() {
    files(|t| {
        t.agent(0);
        inside_a_nested_worktree(t);
        let trees = t.home(0).join(".claude/worktrees");
        t.app.state.chdir(&trees).unwrap();
        on(t, "feat");
        claims(t, 0, 0, &[".", ".claude"]);
        assert_eq!(said(t), None, "the checkout around it");
        claims(t, 0, 0, &[".claude/worktrees/feat"]);
        assert!(said(t).is_some(), "the worktree itself");
    });
}

/// A claude running as `pid` in a shell since `started`.
const fn claude(pid: u32, started: u64) -> RunningAgent {
    RunningAgent {
        kind: AgentKind::Claude,
        pid,
        started_epoch_secs: started,
        backgrounded: false,
        on_shared_daemon: false,
    }
}

/// An agent that ended in a shell tab leaves its claim, which the registry
/// keeps. The next agent started in that shell is named for its own alone.
#[test]
fn the_next_agent_in_a_shell_is_not_named_for_the_last_ones_claims() {
    files(|t| {
        t.agent(0);
        let id = t.ids[0];
        let now = crate::sysinfo::epoch_secs();
        t.edit(0, 0, |info| {
            info.command = "zsh".to_owned();
            info.running = Some(claude(10, now - 60));
        });
        claims(t, 0, 0, &["src/a.rs"]);
        t.app.state.scope_registry[0].claimed_at_secs = now - 30;
        assert!(said(t).is_some(), "premise");
        let change = |t: &mut Many, change| {
            t.app
                .as_project(id, |app| app.apply_shell_agent_change(0, change));
        };
        change(t, Change::Exited);
        assert_eq!(said(t), None, "premise: a shell at its prompt");
        change(t, Change::Started(claude(11, now - 10)));
        assert_eq!(said(t), None, "another agent");
        assert_eq!(t.app.state.scope_registry.len(), 1, "the registry's stays");
        claims(t, 0, 0, &["src/a.rs"]);
        assert!(said(t).is_some(), "its own claim");
    });
}

/// Where the tab can't tell whether its agent of now made the claim, no one is
/// named: it started in the claim's second, its start doesn't read, or it is
/// known by its reports alone.
#[test]
fn an_agent_that_may_not_have_made_the_claim_is_not_named() {
    files(|t| {
        t.agent(0);
        let started = |t: &mut Many, running| {
            t.edit(0, 0, |info| info.running = running);
            said(t)
        };
        t.edit(0, 0, |info| {
            info.command = "zsh".to_owned();
            info.activity = AgentActivity::Working;
        });
        claims(t, 0, 0, &["src/a.rs"]);
        let at = t.app.state.scope_registry[0].claimed_at_secs;
        assert!(started(t, Some(claude(10, at - 1))).is_some(), "premise");
        assert_eq!(started(t, Some(claude(10, at))), None, "the same second");
        assert_eq!(started(t, Some(claude(10, 0))), None, "a start unread");
        assert_eq!(started(t, None), None, "by its reports");
    });
}

/// The cursor on a link to a claimed file: to edit the one is to edit the
/// other.
#[test]
fn a_link_to_a_claimed_file_shows_its_claim() {
    files(|t| {
        t.agent(0);
        let src = t.home(0).join("src");
        std::os::unix::fs::symlink("a.rs", src.join("link.rs")).unwrap();
        t.app.state.chdir(&t.home(0)).unwrap();
        t.app.state.chdir(&src).unwrap();
        on(t, "link.rs");
        claims(t, 0, 0, &["src/a.rs"]);
        assert!(said(t).is_some());
    });
}

/// An agent in a directory of its checkout claims a file there by its name
/// alone before it writes it, as `register_scope` before an edit asks.
#[test]
fn a_new_file_claimed_from_a_subdirectory_is_found() {
    files(|t| {
        let (id, src) = (t.ids[0], t.home(0).join("src"));
        super::project_tabs::agent_tab_in(&mut t.app, id, &src, "claude");
        claims(t, 0, 0, &["new.rs"]);
        settle(t);
        std::fs::write(src.join("new.rs"), "x\n").unwrap();
        t.app.state.chdir(&t.home(0)).unwrap();
        t.app.state.chdir(&src).unwrap();
        on(t, "new.rs");
        assert!(said(t).is_some());
    });
}

/// An agent in a directory claims a file there by its name alone, and the
/// checkout's root has one of that name too: the bar names the agent on both.
#[test]
fn a_name_in_two_folders_is_shown_on_both() {
    files(|t| {
        let (id, home) = (t.ids[0], t.home(0));
        let src = home.join("src");
        std::fs::write(home.join("a.rs"), "x\n").unwrap();
        super::project_tabs::agent_tab_in(&mut t.app, id, &src, "claude");
        claims(t, 0, 0, &["a.rs"]);
        assert!(said(t).is_some(), "in the agent's directory");
        on(t, "b.rs");
        assert_eq!(said(t), None, "on another file");
        t.app.state.chdir(&home).unwrap();
        on(t, "a.rs");
        assert!(said(t).is_some(), "in the root");
    });
}

/// Text no path has, and globs made to be slow, match nothing.
#[test]
fn a_hostile_claim_matches_nothing() {
    files(|t| {
        t.agent(0);
        let stars = "*a".repeat(200) + "b";
        let deep = "**/".repeat(200) + "b";
        let long = "x/".repeat(4000);
        let paths = [
            "\u{202e}sr.a/crs",
            "\x1b]0;x\x07",
            "\0",
            "[",
            "***",
            "../../../../../../..//nowhere",
            &stars,
            &deep,
            &long,
        ];
        claims(t, 0, 0, &paths);
        assert_eq!(said(t), None);
    });
}

/// A claim renewed, one released as the next is made, keeps its name on the
/// bar until the new one has been read.
#[test]
fn a_renewed_claim_stays_on_the_bar() {
    files(|t| {
        t.agent(0);
        let first = claims(t, 0, 0, &["src/a.rs"]);
        assert!(said(t).is_some(), "premise");
        claims(t, 0, 0, &["src/a.rs", "src/b.rs"]);
        t.app
            .execute_mcp_command(McpCommand::ReleaseScope { id: first });
        let at_once = |t: &mut Many| {
            t.app.settle_claimed_files();
            t.app.prepare_claimers();
            t.app.claimed_field().is_some()
        };
        assert!(at_once(t), "the wider claim holds the file too");
        assert!(said(t).is_some());
        let wider = t.app.state.scope_registry[0].id;
        claims(t, 0, 0, &["src/b.rs"]);
        t.app
            .execute_mcp_command(McpCommand::ReleaseScope { id: wider });
        assert!(!at_once(t), "the file was let go");
        assert_eq!(said(t), None);
    });
}

/// An agent elsewhere claims the same words: until its claim is read it is on
/// no file, though the first agent's, which has all it names, is known.
#[test]
fn a_claim_starts_with_nothing_of_another_agents() {
    files(|t| {
        t.agent(0);
        t.agent(1);
        claims(t, 0, 0, &["src/a.rs"]);
        let first = said(t);
        assert_eq!(first.as_deref(), Some("claimed:claude@1"), "premise");
        claims(t, 1, 0, &["src/a.rs", "src/b.rs"]);
        t.app.settle_claimed_files();
        assert!(!t.app.claims_are_known(), "premise: not read yet");
        t.app.prepare_claimers();
        let at_once = t.app.claimed_field().map(|(words, _)| words);
        assert_eq!(at_once, first, "before it is read");
        assert_eq!(said(t), first, "once it is read");
    });
}

/// The loop's own steps read a claim and name its agent, with no other call.
/// They move the process to the column's directory, so it is one of this
/// crate's, which outlives the run.
#[test]
fn the_loop_names_the_agent_that_claimed_the_file() {
    let _cwd = CwdGuard::save();
    files(|t| {
        t.agent(0);
        let docs = crate_dir("docs");
        t.app.state.chdir(&docs).unwrap();
        on(t, "TOUR.md");
        claims(t, 0, 0, &[docs.join("TOUR.md").to_str().unwrap()]);
        let mut ctx = RunCtx::for_test();
        until_seen(
            "the loop to name the agent",
            Duration::from_millis(5),
            || {
                tick(&mut t.app, &mut ctx);
                bar(t, 200).contains("claimed:claude@1")
            },
            String::new,
        );
    });
}
