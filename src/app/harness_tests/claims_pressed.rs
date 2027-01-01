//! Claims pressed on (#2443): checkouts inside one another both ways, a
//! submodule, two columns in two worktrees, one agent after another in a
//! shell, a claim renewed without end and hundreds held.

use std::path::Path;

use super::claimed_files::{claims, files, on, settle};
use super::many_agents::Many;
use super::project_tabs::agent_tab_in;
use crate::app::state::Side;
use crate::git::test_support::run_git;
use crate::mcp_cmd::McpCommand;
use crate::pane::RunningAgent;
use crate::state::sessions::AgentKind;

/// Whom the bar names for the cursor's file, as things stand.
fn named_now(t: &mut Many) -> Option<String> {
    t.app.prepare_claimers();
    t.app.claimed_field().map(|(words, _)| words)
}

/// [`named_now`] once all is read.
fn named(t: &mut Many) -> Option<String> {
    settle(t);
    named_now(t)
}

fn release(t: &mut Many, id: u64) {
    t.app.execute_mcp_command(McpCommand::ReleaseScope { id });
}

/// Whether a claim on `path` by the agent of the first project's tab `tab` is
/// on the cursor's file.
fn is_on(t: &mut Many, tab: usize, path: &str) -> bool {
    let claim = claims(t, 0, tab, &[path]);
    let shown = named(t).is_some();
    release(t, claim);
    shown
}

/// Put the user on `name` in `dir`.
fn at(t: &mut Many, dir: &Path, name: &str) {
    t.app.state.chdir(dir).unwrap();
    on(t, name);
}

/// A worktree of the first project at `tree`, with `src/a.rs` in it.
fn worktree(t: &Many, tree: &Path) {
    let at = tree.to_str().unwrap();
    run_git(&t.home(0), &["worktree", "add", "-q", "-b", "feat", at]);
    std::fs::create_dir_all(tree.join("src")).unwrap();
    std::fs::write(tree.join("src/a.rs"), "x\n").unwrap();
}

/// An agent in the worktree inside claims it whole, or a folder, and the user
/// is in the checkout around it; then the agent around names files of the one
/// inside.
#[test]
fn a_claim_goes_between_nested_checkouts_by_file_alone() {
    files(|t| {
        let home = t.home(0);
        let tree = home.join(".claude/worktrees/feat");
        worktree(t, &tree);
        let id = t.ids[0];
        agent_tab_in(&mut t.app, id, &tree, "claude");
        t.agent(0);
        for path in [".", "**", "*", "./", "**/*", tree.to_str().unwrap()] {
            assert!(!is_on(t, 0, path), "from inside, whole: {path}");
        }
        for path in ["src", "src/a.rs", "src/*.rs", "**/*.rs", "../../../src"] {
            assert!(is_on(t, 0, path), "from inside, the file: {path}");
        }
        at(t, &home, "src");
        for path in [".", "**"] {
            assert!(
                !is_on(t, 0, path),
                "from inside, on a folder around: {path}"
            );
        }
        at(t, &tree.join("src"), "a.rs");
        for path in [
            ".claude/worktrees/feat",
            ".claude/worktrees/feat/",
            ".claude/worktrees/feat/src/a.rs",
            ".claude/worktrees/feat/src/*.rs",
            ".claude/worktrees/feat/**",
        ] {
            assert!(is_on(t, 1, path), "from around, by its path: {path}");
        }
        for path in [".", "**", ".claude/worktrees", ".claude/**"] {
            assert!(!is_on(t, 1, path), "from around, whole: {path}");
        }
    });
}

/// A submodule is a checkout of another repository: only what names it, or a
/// file in it, is on its files, and its own agent's paths are its own.
#[test]
fn a_claim_on_a_submodule_is_on_it_alone() {
    files(|t| {
        let home = t.home(0);
        let from = home.with_file_name("lib");
        std::fs::create_dir_all(from.join("src")).unwrap();
        std::fs::write(from.join("src/a.rs"), "x\n").unwrap();
        run_git(&from, &["init", "-q", "--initial-branch", "trunk"]);
        run_git(&from, &["add", "."]);
        run_git(&from, &["commit", "-q", "-m", "c1"]);
        let url = from.to_str().unwrap();
        let add = ["submodule", "add", "-q", url, "vendor/lib"];
        run_git(
            &home,
            &[&["-c", "protocol.file.allow=always"][..], &add].concat(),
        );
        let sub = home.join("vendor/lib");
        assert!(sub.join(".git").is_file(), "premise: a submodule");

        t.agent(0);
        let id = t.ids[0];
        agent_tab_in(&mut t.app, id, &sub, "claude");
        at(t, &sub.join("src"), "a.rs");
        for path in [
            "vendor/lib",
            "vendor/lib/src",
            "vendor/lib/src/a.rs",
            "vendor/lib/src/*.rs",
        ] {
            assert!(is_on(t, 0, path), "from the repository around: {path}");
        }
        for path in [".", "vendor", "src/a.rs", "**/*.rs"] {
            assert!(!is_on(t, 0, path), "from the repository around: {path}");
        }
        for path in [".", "src", "src/a.rs", "*.rs"] {
            assert!(is_on(t, 1, path), "its own agent: {path}");
        }
        at(t, &home.join("src"), "a.rs");
        for path in [".", "src", "src/a.rs", "**/*.rs"] {
            assert!(!is_on(t, 1, path), "its own agent, the file around: {path}");
        }
        at(t, &home.join("vendor"), "lib");
        assert!(is_on(t, 0, "vendor/lib"), "its folder");
        assert!(is_on(t, 1, "."), "its folder, by its own agent");
        assert!(!is_on(t, 0, "."), "its folder, the one around claimed");
    });
}

/// Two columns in two worktrees, an agent in each that claimed it whole: the
/// bar goes by the column the user is in.
#[test]
fn each_column_shows_its_own_worktrees_claims() {
    files(|t| {
        let (home, id) = (t.home(0), t.ids[0]);
        let tree = home.with_file_name("feat-tree");
        worktree(t, &tree);
        t.agent(0);
        agent_tab_in(&mut t.app, id, &tree, "codex");
        claims(t, 0, 0, &["."]);
        claims(t, 0, 1, &["**"]);
        t.app.open_second_commander_at(&tree.join("src"));
        on(t, "a.rs");
        let to = |t: &mut Many, side| {
            let split = t.app.state.active_project_mut().vsplit.as_mut();
            split.expect("two columns").focus = side;
        };
        for _ in 0..3 {
            assert_eq!(named(t).as_deref(), Some("claimed:codex@2"));
            to(t, Side::Left);
            assert_eq!(named_now(t).as_deref(), Some("claimed:claude@1"), "at once");
            assert_eq!(named(t).as_deref(), Some("claimed:claude@1"));
            to(t, Side::Right);
        }
        claims(t, 0, 0, &["src/a.rs"]);
        // In the order each claimed this file: claude's first claim isn't on it.
        let both = Some("claimed:codex@2,claude@1");
        assert_eq!(named(t).as_deref(), both, "one file of both");
        to(t, Side::Left);
        assert_eq!(named(t).as_deref(), Some("claimed:claude@1"));
    });
}

/// An agent claims and ends, and the next starts in that second, seen by one
/// look at the shell: it isn't named for the claim, nor once more time passes.
#[test]
fn an_agent_started_in_the_second_the_last_one_ended_is_not_named() {
    files(|t| {
        t.agent(0);
        let claude = |pid, started_epoch_secs| RunningAgent {
            kind: AgentKind::Claude,
            pid,
            started_epoch_secs,
            backgrounded: false,
            on_shared_daemon: false,
        };
        let now = crate::sysinfo::epoch_secs();
        t.edit(0, 0, |info| {
            info.command = "zsh".to_owned();
            info.running = Some(claude(10, now - 60));
        });
        claims(t, 0, 0, &["src/a.rs"]);
        assert!(named(t).is_some(), "premise");
        let claimed = t.app.state.scope_registry[0].claimed_at_secs;
        t.edit(0, 0, |info| info.running = Some(claude(11, claimed)));
        assert_eq!(named(t), None, "in the claim's second");
        t.edit(0, 0, |info| info.running = Some(claude(12, claimed + 1)));
        assert_eq!(named(t), None, "in the next");
        let own = claims(t, 0, 0, &["src/b.rs"]);
        let last = t.app.state.scope_registry.iter_mut();
        last.filter(|c| c.id == own)
            .for_each(|c| c.claimed_at_secs = claimed + 9);
        assert_eq!(named(t), None, "its claim on another file");
        on(t, "b.rs");
        assert!(named(t).is_some(), "its own claim");
    });
}

/// A claim renewed again and again, each time before the last was read, never
/// blinks, and is let go at once with its last.
#[test]
fn a_claim_renewed_without_end_never_blinks() {
    files(|t| {
        t.agent(0);
        let mut held = claims(t, 0, 0, &["src/a.rs"]);
        assert!(named(t).is_some(), "premise");
        for n in 0..300 {
            let next = claims(t, 0, 0, &["src/a.rs"]);
            if n % 2 == 0 {
                t.app.settle_claimed_files();
                assert!(named_now(t).is_some(), "both held, {n}");
            }
            // The same paths again renew the claim there and keep its id.
            if next != held {
                release(t, held);
            }
            held = next;
            t.app.settle_claimed_files();
            assert!(named_now(t).is_some(), "renewed {n}");
        }
        assert_eq!(t.app.state.scope_registry.len(), 1);
        assert!(named(t).is_some());
        release(t, held);
        t.app.settle_claimed_files();
        assert_eq!(named_now(t), None, "let go");
    });
}

/// Claims made again without a release, 400 of them: the agent is named once,
/// and once all is read the loop's steps find nothing to do or draw.
#[test]
fn hundreds_of_claims_at_rest_start_nothing() {
    files(|t| {
        t.agent(0);
        for n in 0..400 {
            let own = format!("src/f{n}.rs");
            claims(t, 0, 0, &["src/a.rs", &own]);
        }
        assert_eq!(named(t).as_deref(), Some("claimed:claude@1"));
        for _ in 0..3 {
            assert!(!t.app.settle_claimed_files(), "no claim came or went");
            assert!(t.app.claims_are_known(), "no look went out");
            assert!(!t.app.apply_claim_looks(), "nothing landed");
        }
        on(t, "b.rs");
        assert_eq!(named(t), None);
    });
}
