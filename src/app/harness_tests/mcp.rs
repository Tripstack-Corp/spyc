use super::jar_start::short_dir;
use super::*;

/// The context snapshot announces the running spyc's identity — its pid and
/// build (version + git SHA) — so an MCP client can detect a stale server and
/// name the process to restart.
#[test]
fn snapshot_context_announces_pid_and_version() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let app = App::test_app(tmp.path().to_path_buf());
        let ctx = app.snapshot_context();
        assert_eq!(ctx.pid, std::process::id(), "reports our own pid");
        assert_eq!(
            ctx.version,
            crate::VERSION,
            "reports the baked build string"
        );
        assert!(
            ctx.version.contains('(') && ctx.version.contains(')'),
            "version carries the git SHA in parens: {}",
            ctx.version
        );
    });
}

/// #523: the MCP root is `start_dir`, which `spyc -r` moves to the restored
/// session's directory. Both records of it follow: the context's `root`, which
/// the read tools validate `root` arguments against, and the sidecar
/// discovery matches an agent's cwd against.
#[test]
fn the_mcp_root_follows_start_dir() {
    let tmp = tempfile::tempdir().unwrap();
    let base = std::fs::canonicalize(tmp.path()).unwrap();
    let state = base.join("state");
    let launch = base.join("launch");
    let restored = base.join("restored");
    for d in [&state, &launch, &restored] {
        std::fs::create_dir_all(d).unwrap();
    }
    crate::state::with_state_root(&state, || {
        let mut app = App::test_app(launch.clone());
        app.view.mcp_running = true;
        let sidecar = crate::mcp::root_marker_path_in(&state, std::process::id());
        let recorded = || std::fs::read_to_string(&sidecar).unwrap_or_default();

        app.write_context();
        assert_eq!(app.snapshot_context().root, launch);
        assert_eq!(recorded(), launch.to_string_lossy());

        // What `restore_session` does to it.
        app.state
            .active_project_mut()
            .start_dir
            .clone_from(&restored);
        app.write_context();
        assert_eq!(app.snapshot_context().root, restored);
        assert_eq!(recorded(), restored.to_string_lossy());
    });
}

/// MCP telemetry: each `ToolCalled` bumps the cumulative per-tool tally the
/// `A` overlay renders, plus the aggregate `mcp:N/s` rate. A read tool the
/// socket thread serves still flows through here, so reads are counted too.
#[test]
fn mcp_tool_called_tallies_per_tool_counts() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let mut app = App::test_app(tmp.path().to_path_buf());
        for name in ["search_content", "search_content", "navigate_to"] {
            app.execute_mcp_command(crate::mcp_cmd::McpCommand::ToolCalled {
                name: name.to_string(),
                conn: None,
            });
        }
        let calls = &app.view.activity.mcp_tool_calls;
        assert_eq!(calls.get("search_content"), Some(&2), "per-tool count");
        assert_eq!(calls.get("navigate_to"), Some(&1));
        assert_eq!(
            app.view.activity.live.mcp_reqs, 3,
            "aggregate rate counts every tools/call"
        );
    });
}

/// MCP follows focus: with a second commander focused, the context snapshot
/// the agent reads reports `b`'s cwd, and a mutating MCP command (set_filter)
/// targets `b`, not the left/primary column.
#[test]
fn mcp_context_and_mutations_follow_the_focused_column() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let left_dir = tmp.path().join("left");
        let right_dir = tmp.path().join("right");
        std::fs::create_dir(&left_dir).unwrap();
        std::fs::create_dir(&right_dir).unwrap();
        std::fs::write(right_dir.join("a.rs"), "").unwrap();
        let mut app = App::test_app(left_dir);
        app.open_second_commander_at(&right_dir); // b open + focused

        // Read side: the snapshot the agent reads reports b's cwd.
        let want = std::fs::canonicalize(&right_dir).unwrap();
        assert_eq!(
            app.snapshot_context().cwd,
            want,
            "get_spyc_context reports the focused (b) column's cwd"
        );

        // Mutate side: set_filter targets b, leaving a untouched.
        app.execute_mcp_command(crate::mcp_cmd::McpCommand::SetFilter {
            pattern: Some("*.rs".to_string()),
        });
        assert_eq!(
            app.state
                .active_project()
                .right
                .as_ref()
                .unwrap()
                .temp_filter
                .as_deref(),
            Some("*.rs"),
            "set_filter applies to the focused (b) column"
        );
        assert!(
            app.state.active_project().left.temp_filter.is_none(),
            "the left column's filter is untouched"
        );
    });
}

/// MCP `create_worktree` makes a git worktree off the project's repo and
/// replies `{branch, path}` — the entry point a skill uses to spin up a
/// worktree to work in `b`.
#[test]
fn mcp_create_worktree_makes_a_worktree_off_the_projects_repo() {
    let tmp = tempfile::tempdir().unwrap();
    // Route through the cwd-pinned + retrying test helper; the local
    // `current_dir(dir)` spawn flakes under the parallel suite's cwd thrash.
    let run_git = |dir: &std::path::Path, args: &[&str]| {
        crate::git::test_support::run_git(dir, args);
    };
    crate::state::with_state_root(tmp.path(), || {
        let repo = std::fs::canonicalize(tmp.path()).unwrap().join("repo");
        std::fs::create_dir(&repo).unwrap();
        run_git(&repo, &["init", "-q", "--initial-branch=main"]);
        std::fs::write(repo.join("f.txt"), "v1\n").unwrap();
        run_git(&repo, &["add", "f.txt"]);
        run_git(&repo, &["commit", "-q", "-m", "v1"]);

        let mut app = App::test_app(repo.clone());
        app.state.update_repo_root(state::Side::Left, &repo);

        let resp = app.execute_mcp_command(crate::mcp_cmd::McpCommand::CreateWorktree {
            branch: "mcp-wt".to_string(),
            base: None,
            open: false,
            pane_id: None,
            cwd: None,
        });
        match resp {
            crate::mcp_cmd::McpResponse::Ok { message } => {
                let v: serde_json::Value = serde_json::from_str(&message).unwrap();
                assert_eq!(v["branch"], "mcp-wt");
                let path = std::path::PathBuf::from(v["path"].as_str().unwrap());
                assert!(path.is_dir(), "worktree dir created: {path:?}");
                assert!(path.join("f.txt").exists(), "branch tree checked out");
            }
            crate::mcp_cmd::McpResponse::Error { message } => {
                panic!("create_worktree errored: {message}")
            }
        }
    });
}

/// `create_worktree open=true` also opens the new worktree in column `b` and
/// focuses it (the create→work-in-b flow in one call). Chdir-free: opening `b`
/// builds a commander + focuses, it doesn't `set_current_dir`.
#[test]
fn mcp_create_worktree_open_opens_column_b() {
    let tmp = tempfile::tempdir().unwrap();
    // Route through the cwd-pinned + retrying test helper; the local
    // `current_dir(dir)` spawn flakes under the parallel suite's cwd thrash.
    let run_git = |dir: &std::path::Path, args: &[&str]| {
        crate::git::test_support::run_git(dir, args);
    };
    crate::state::with_state_root(tmp.path(), || {
        let repo = std::fs::canonicalize(tmp.path()).unwrap().join("repo");
        std::fs::create_dir(&repo).unwrap();
        run_git(&repo, &["init", "-q", "--initial-branch=main"]);
        std::fs::write(repo.join("f.txt"), "v1\n").unwrap();
        run_git(&repo, &["add", "f.txt"]);
        run_git(&repo, &["commit", "-q", "-m", "v1"]);

        let mut app = App::test_app(repo.clone());
        app.state.update_repo_root(state::Side::Left, &repo);
        app.state.active_project_mut().home = Some(repo.clone());
        assert!(
            app.state.active_project().right.is_none(),
            "single column to start"
        );

        let resp = app.execute_mcp_command(crate::mcp_cmd::McpCommand::CreateWorktree {
            branch: "mcp-open-wt".to_string(),
            base: None,
            open: true,
            pane_id: None,
            cwd: None,
        });
        let path = match resp {
            crate::mcp_cmd::McpResponse::Ok { message } => {
                let v: serde_json::Value = serde_json::from_str(&message).unwrap();
                std::path::PathBuf::from(v["path"].as_str().unwrap())
            }
            crate::mcp_cmd::McpResponse::Error { message } => panic!("create errored: {message}"),
        };
        app.land_open_folders();
        let b = app
            .state
            .active_project()
            .right
            .as_ref()
            .expect("open=true opens column b");
        assert_eq!(
            std::fs::canonicalize(&b.listing.dir).ok(),
            std::fs::canonicalize(&path).ok(),
            "b opened at the new worktree"
        );
        assert_eq!(app.focused_side(), state::Side::Right, "focus moved to b");
    });
}

/// Empty branch is rejected before touching git.
#[test]
fn mcp_create_worktree_rejects_empty_branch() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let mut app = App::test_app(tmp.path().to_path_buf());
        let resp = app.execute_mcp_command(crate::mcp_cmd::McpCommand::CreateWorktree {
            branch: "   ".to_string(),
            base: None,
            open: false,
            pane_id: None,
            cwd: None,
        });
        assert!(
            matches!(resp, crate::mcp_cmd::McpResponse::Error { .. }),
            "blank branch is an error"
        );
    });
}

use crate::mcp_cmd::McpResponse;

/// A repo with one commit at `dir`.
fn init_repo(dir: &std::path::Path) {
    let run_git = crate::git::test_support::run_git;
    std::fs::create_dir_all(dir).unwrap();
    run_git(dir, &["init", "-q", "--initial-branch=main"]);
    std::fs::write(dir.join("f.txt"), "v1\n").unwrap();
    run_git(dir, &["add", "f.txt"]);
    run_git(dir, &["commit", "-q", "-m", "v1"]);
}

/// `create_worktree` for `branch`, as the agent in `pane_id` calls it.
fn create_worktree(app: &mut App, branch: &str, pane_id: Option<String>) -> McpResponse {
    app.execute_mcp_command(crate::mcp_cmd::McpCommand::CreateWorktree {
        branch: branch.to_string(),
        base: None,
        open: false,
        pane_id,
        cwd: None,
    })
}

fn created_at(resp: McpResponse) -> std::path::PathBuf {
    match resp {
        McpResponse::Ok { message } => {
            let v: serde_json::Value = serde_json::from_str(&message).unwrap();
            std::path::PathBuf::from(v["path"].as_str().unwrap())
        }
        McpResponse::Error { message } => panic!("create_worktree errored: {message}"),
    }
}

/// A project outside any repo doesn't refuse an agent working in one: the
/// worktree comes off the calling agent's own repo, not an error.
#[test]
fn mcp_create_worktree_falls_back_to_the_calling_panes_repo() {
    let tmp = short_dir();
    crate::state::with_state_root(tmp.path(), || {
        let root = std::fs::canonicalize(tmp.path()).unwrap();
        let repo = root.join("repo");
        init_repo(&repo);
        let outside = root.join("outside");
        std::fs::create_dir(&outside).unwrap();

        let mut app = App::test_app_in_jars(outside, &tmp);
        app.state.active_project_mut().home = None;
        assert!(app.open_landed_tab_in("cat", &repo));
        let pane_id = app.runtime.project().pane_tabs.as_ref().unwrap().tabs()[0]
            .info
            .id
            .clone();

        let path = created_at(create_worktree(&mut app, "agent-wt", Some(pane_id)));
        assert_eq!(path, root.join("repo.worktrees/agent-wt"));
    });
}

/// `PROJECT_HOME` decides, wherever the user is browsing, as it does for
/// `list_worktrees`.
#[test]
fn mcp_create_worktree_uses_project_home() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let root = std::fs::canonicalize(tmp.path()).unwrap();
        let repo = root.join("repo");
        init_repo(&repo);
        let outside = root.join("outside");
        std::fs::create_dir(&outside).unwrap();

        let mut app = App::test_app(outside);
        app.state.active_project_mut().home = Some(repo);
        let path = created_at(create_worktree(&mut app, "home-wt", None));
        assert_eq!(path, root.join("repo.worktrees/home-wt"));
    });
}

/// A project with no home is anchored at its start dir, so a repo there
/// decides, even when the calling agent runs in another and the user browses
/// a third.
#[test]
fn mcp_create_worktree_uses_the_start_dir_of_a_project_with_no_home() {
    let tmp = short_dir();
    crate::state::with_state_root(tmp.path(), || {
        let root = std::fs::canonicalize(tmp.path()).unwrap();
        let (a, b, c) = (root.join("a"), root.join("b"), root.join("c"));
        init_repo(&a);
        init_repo(&b);
        init_repo(&c);

        let mut app = App::test_app_in_jars(a, &tmp);
        browse(&mut app, &c);
        assert!(app.open_landed_tab_in("cat", &b));
        let pane_id = app.runtime.project().pane_tabs.as_ref().unwrap().tabs()[0]
            .info
            .id
            .clone();

        let path = created_at(create_worktree(&mut app, "col-wt", Some(pane_id)));
        assert_eq!(path, root.join("a.worktrees/col-wt"));
    });
}

/// A new branch starts at the default branch of the repo it lands in, found
/// from wherever in it the project is anchored, not at whatever its main
/// checkout has checked out.
#[test]
fn mcp_create_worktree_starts_a_new_branch_at_the_repos_default_branch() {
    let run_git = crate::git::test_support::run_git;
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let root = std::fs::canonicalize(tmp.path()).unwrap();
        let a = root.join("a");
        init_repo(&a);
        let main_tip = run_git(&a, &["rev-parse", "HEAD"]);
        run_git(&a, &["checkout", "-q", "-b", "topic"]);
        std::fs::write(a.join("g.txt"), "g\n").unwrap();
        run_git(&a, &["add", "g.txt"]);
        run_git(&a, &["commit", "-q", "-m", "topic"]);
        let sub = a.join("sub");
        std::fs::create_dir(&sub).unwrap();
        let mut app = App::test_app(sub.clone());
        app.state.active_project_mut().home = Some(sub);
        let path = created_at(create_worktree(&mut app, "fresh", None));
        assert_eq!(run_git(&path, &["rev-parse", "HEAD"]), main_tip);
    });
}

/// The default branch is the branch, also beside a tag of its name.
#[test]
fn mcp_create_worktree_starts_at_the_default_branch_beside_a_tag_of_its_name() {
    let run_git = crate::git::test_support::run_git;
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let a = std::fs::canonicalize(tmp.path()).unwrap().join("a");
        init_repo(&a);
        let default = run_git(&a, &["symbolic-ref", "--short", "HEAD"]);
        run_git(&a, &["tag", default.trim()]);
        run_git(&a, &["commit", "-q", "--allow-empty", "-m", "newer"]);
        let tip = run_git(&a, &["rev-parse", "HEAD"]);
        run_git(&a, &["checkout", "-q", "-b", "topic", "HEAD~1"]);
        let mut app = App::test_app(a.clone());
        app.state.active_project_mut().home = Some(a);
        let path = created_at(create_worktree(&mut app, "fresh", None));
        assert_eq!(run_git(&path, &["rev-parse", "HEAD"]), tip);
    });
}

/// A `base` the caller names wrong is refused, naming it. The default branch
/// spyc finds itself may have no local copy: the worktree then starts at HEAD.
#[test]
fn mcp_create_worktree_refuses_a_base_that_doesnt_exist() {
    let run_git = crate::git::test_support::run_git;
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let a = std::fs::canonicalize(tmp.path()).unwrap().join("a");
        init_repo(&a);
        let mut app = App::test_app(a.clone());
        app.state.active_project_mut().home = Some(a.clone());
        let command = crate::mcp_cmd::McpCommand::CreateWorktree {
            branch: "wt".into(),
            base: Some("mian".into()),
            open: false,
            pane_id: None,
            cwd: None,
        };
        match app.execute_mcp_command(command) {
            McpResponse::Error { message } => assert!(message.contains("'mian'"), "{message}"),
            McpResponse::Ok { message } => panic!("made from no such base: {message}"),
        }
        let head = "refs/remotes/origin/HEAD";
        run_git(&a, &["symbolic-ref", head, "refs/remotes/origin/trunk"]);
        let path = created_at(create_worktree(&mut app, "from-head", None));
        assert_eq!(
            run_git(&path, &["rev-parse", "HEAD"]),
            run_git(&a, &["rev-parse", "HEAD"])
        );
    });
}

/// The answer names the commit the new tree is at, of a new branch and of one
/// there was, so a caller sees what it will work on.
#[test]
fn mcp_create_worktree_names_the_commit_it_starts_at() {
    let run_git = crate::git::test_support::run_git;
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let a = std::fs::canonicalize(tmp.path()).unwrap().join("a");
        init_repo(&a);
        let default = run_git(&a, &["symbolic-ref", "--short", "HEAD"]);
        run_git(&a, &["branch", "older"]);
        run_git(&a, &["commit", "-q", "--allow-empty", "-m", "newer"]);
        let mut app = App::test_app(a.clone());
        app.state.active_project_mut().home = Some(a.clone());
        for (branch, starts) in [("new", default.trim()), ("older", "older")] {
            let McpResponse::Ok { message } = create_worktree(&mut app, branch, None) else {
                panic!("{branch} not made");
            };
            let v: serde_json::Value = serde_json::from_str(&message).unwrap();
            let commit = run_git(&a, &["rev-parse", starts]);
            assert_eq!(v["commit"], commit.trim(), "{branch}");
        }
    });
}

/// Nothing in a repo: the error is git's, naming the project's anchor.
#[test]
fn mcp_create_worktree_outside_every_repo_reports_the_projects_dir() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let outside = std::fs::canonicalize(tmp.path()).unwrap().join("outside");
        std::fs::create_dir(&outside).unwrap();
        let mut app = App::test_app(outside.clone());
        app.state.active_project_mut().home = None;
        match create_worktree(&mut app, "nowhere", None) {
            McpResponse::Error { message } => assert!(
                message.contains("open repo") && message.contains(&*outside.to_string_lossy()),
                "{message}"
            ),
            McpResponse::Ok { message } => panic!("created outside a repo: {message}"),
        }
    });
}

/// Two repos side by side: `a`, the project's home, and `b`, a repo the user
/// has wandered into in column `a`, as they might browse anything on their
/// system. Returns their parent.
fn home_in_a_browsing_b(app_root: &std::path::Path) -> (std::path::PathBuf, std::path::PathBuf) {
    let (a, b) = (app_root.join("a"), app_root.join("b"));
    init_repo(&a);
    init_repo(&b);
    (a, b)
}

/// Point column `a` at `dir`, as browsing there does, without a `chdir`.
fn browse(app: &mut App, dir: &std::path::Path) {
    app.state.cur_mut().listing = crate::fs::listing::Listing::read(dir).expect("dir lists");
    app.state.update_repo_root(state::Side::Left, dir);
}

/// The worktree tools act on the agent's project: `create_worktree` makes the
/// worktree off PROJECT_HOME's repo, never the repo of whatever directory the
/// user happens to be browsing.
#[test]
fn mcp_create_worktree_anchors_on_project_home_not_the_browsed_column() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let root = std::fs::canonicalize(tmp.path()).unwrap();
        let (a, b) = home_in_a_browsing_b(&root);
        let mut app = App::test_app(a.clone());
        app.state.active_project_mut().home = Some(a);
        browse(&mut app, &b);
        let path = created_at(create_worktree(&mut app, "home-wt", None));
        assert_eq!(path, root.join("a.worktrees/home-wt"));
        assert!(
            !root.join("b.worktrees").exists(),
            "a worktree landed in the browsed repo"
        );
    });
}

/// PROJECT_HOME's repo comes before the calling agent's own pane's: the pane
/// is the fallback for a project outside any repo.
#[test]
fn mcp_create_worktree_prefers_project_home_over_the_calling_pane() {
    let tmp = short_dir();
    crate::state::with_state_root(tmp.path(), || {
        let root = std::fs::canonicalize(tmp.path()).unwrap();
        let (a, b) = home_in_a_browsing_b(&root);
        let outside = root.join("outside");
        std::fs::create_dir(&outside).unwrap();
        let mut app = App::test_app_in_jars(outside, &tmp);
        app.state.active_project_mut().home = Some(a);
        assert!(app.open_landed_tab_in("cat", &b));
        let pane_id = app.runtime.project().pane_tabs.as_ref().unwrap().tabs()[0]
            .info
            .id
            .clone();
        let path = created_at(create_worktree(&mut app, "pane-wt", Some(pane_id)));
        assert_eq!(path, root.join("a.worktrees/pane-wt"));
    });
}

/// A relative path given to `remove_worktree` / `clean_worktree` resolves
/// against PROJECT_HOME, and the removal finds its repo from there, not from
/// the browsed column.
#[test]
fn mcp_remove_worktree_resolves_against_project_home() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let root = std::fs::canonicalize(tmp.path()).unwrap();
        let (a, b) = home_in_a_browsing_b(&root);
        let mut app = App::test_app(a.clone());
        app.state.active_project_mut().home = Some(a.clone());
        browse(&mut app, &b);
        let job = app.plan_worktree_job(&crate::mcp_cmd::McpCommand::RemoveWorktree {
            path: "gone".into(),
        });
        let Some(Ok(crate::app::worktree_ops::WorktreeJob::Remove { target, anchor })) = job else {
            panic!("not a removal job");
        };
        assert_eq!(target, a.join("gone"));
        assert_eq!(anchor, a);
        let job = app.plan_worktree_job(&crate::mcp_cmd::McpCommand::CleanWorktree {
            path: "gone".into(),
        });
        let Some(Ok(crate::app::worktree_ops::WorktreeJob::Clean { target, anchor })) = job else {
            panic!("not a clean job");
        };
        assert_eq!(target, a.join("gone"));
        assert_eq!(anchor, a);
    });
}

/// A relative path given to `open_worktree` resolves against PROJECT_HOME.
#[test]
fn mcp_open_worktree_resolves_a_relative_path_against_project_home() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let root = std::fs::canonicalize(tmp.path()).unwrap();
        let (a, b) = home_in_a_browsing_b(&root);
        std::fs::create_dir(a.join("sub")).unwrap();
        let mut app = App::test_app(a.clone());
        app.state.active_project_mut().home = Some(a.clone());
        browse(&mut app, &b);
        let resp = app.answer_to(crate::mcp_cmd::McpCommand::OpenWorktree { path: "sub".into() });
        assert!(matches!(resp, McpResponse::Ok { .. }), "{resp:?}");
        let opened = app
            .state
            .active_project()
            .right
            .as_ref()
            .map(|b| b.listing.dir.clone());
        assert_eq!(opened, Some(a.join("sub")));
    });
}

/// MCP `remove_worktree` tears down a clean worktree — and when a column is open
/// inside it, removal still proceeds and the column is snapped back to
/// PROJECT_HOME (rather than refused and left stranded on a deleted dir).
#[test]
fn mcp_remove_worktree_tears_down_and_resets_occupied_column() {
    use crate::mcp_cmd::{McpCommand, McpResponse};
    let tmp = tempfile::tempdir().unwrap();
    // Route through the cwd-pinned + retrying test helper; the local
    // `current_dir(dir)` spawn flakes under the parallel suite's cwd thrash.
    let run_git = |dir: &std::path::Path, args: &[&str]| {
        crate::git::test_support::run_git(dir, args);
    };
    crate::state::with_state_root(tmp.path(), || {
        let repo = std::fs::canonicalize(tmp.path()).unwrap().join("repo");
        std::fs::create_dir(&repo).unwrap();
        run_git(&repo, &["init", "-q", "--initial-branch=main"]);
        std::fs::write(repo.join("f.txt"), "v1\n").unwrap();
        run_git(&repo, &["add", "f.txt"]);
        run_git(&repo, &["commit", "-q", "-m", "v1"]);

        let mut app = App::test_app(repo.clone());
        app.state.update_repo_root(state::Side::Left, &repo);

        // Create, then capture its path.
        let created = app.execute_mcp_command(McpCommand::CreateWorktree {
            branch: "teardown-wt".to_string(),
            base: None,
            open: false,
            pane_id: None,
            cwd: None,
        });
        let path = match created {
            McpResponse::Ok { message } => {
                let v: serde_json::Value = serde_json::from_str(&message).unwrap();
                std::path::PathBuf::from(v["path"].as_str().unwrap().to_string())
            }
            McpResponse::Error { message } => panic!("create failed: {message}"),
        };
        assert!(path.is_dir(), "worktree created");

        // Open `b` inside it, then refocus `a` (so the post-removal reset of the
        // background column `b` doesn't move the process cwd during the test).
        app.state.active_project_mut().home = Some(repo.clone());
        app.open_second_commander_at(&path);
        app.state
            .active_project_mut()
            .vsplit
            .as_mut()
            .unwrap()
            .focus = state::Side::Left;

        // Removal PROCEEDS even with `b` inside it (the occupied-column refuse is
        // gone) and snaps `b` back to PROJECT_HOME instead of stranding it.
        let removed = app.execute_mcp_command(McpCommand::RemoveWorktree {
            path: path.display().to_string(),
        });
        assert!(
            matches!(removed, McpResponse::Ok { .. }),
            "removes a worktree even with a column inside it: {removed:?}"
        );
        assert!(!path.exists(), "worktree dir removed");
        app.land_open_folders();
        assert_eq!(
            app.state
                .active_project()
                .right
                .as_ref()
                .unwrap()
                .listing
                .dir,
            repo,
            "column b reset to PROJECT_HOME after its worktree was removed"
        );
    });
}

/// MCP `open_worktree` opens column `b` at the given dir (the "work in it in b"
/// step), so `cur()` then resolves to `b`.
#[test]
fn mcp_open_worktree_opens_column_b() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let a = std::fs::canonicalize(tmp.path()).unwrap().join("a");
        let wt = std::fs::canonicalize(tmp.path()).unwrap().join("wt");
        std::fs::create_dir(&a).unwrap();
        std::fs::create_dir(&wt).unwrap();
        let mut app = App::test_app(a);
        assert!(
            app.state.active_project().right.is_none(),
            "single column to start"
        );

        let resp = app.answer_to(crate::mcp_cmd::McpCommand::OpenWorktree {
            path: wt.display().to_string(),
        });
        assert!(
            matches!(resp, crate::mcp_cmd::McpResponse::Ok { .. }),
            "open ok: {resp:?}"
        );
        let b = app
            .state
            .active_project()
            .right
            .as_ref()
            .expect("column b opened");
        assert_eq!(b.listing.dir, wt, "b opened at the worktree");
        assert_eq!(app.focused_side(), state::Side::Right, "focus moved to b");
    });
}

/// `resolve_worktree_arg` (shared by remove/clean_worktree) — two arms the
/// existing remove test never hits (it feeds an absolute created-worktree path):
/// the empty-path error, and the relative-path resolution joined onto the
/// FOCUSED column's cwd before the occupied check.
#[test]
fn worktree_arg_empty_errors_and_relative_resolves_against_cwd() {
    use crate::mcp_cmd::{McpCommand, McpResponse};
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let base = std::fs::canonicalize(tmp.path()).unwrap();
        let sub = base.join("sub");
        std::fs::create_dir(&sub).unwrap();
        let mut app = App::test_app(base.clone());
        app.open_second_commander_at(&sub); // b inside base/sub
        // Resolve relative paths against `a` (base) → "sub" means base/sub.
        app.state
            .active_project_mut()
            .vsplit
            .as_mut()
            .unwrap()
            .focus = state::Side::Left;
        assert_eq!(app.focused_side(), state::Side::Left);

        // Empty path → missing-parameter error (before any path logic).
        let empty = app.execute_mcp_command(McpCommand::RemoveWorktree {
            path: String::new(),
        });
        assert!(
            matches!(&empty, McpResponse::Error { message } if message.contains("missing required parameter")),
            "empty path → missing-parameter error"
        );

        // Relative "sub" joins onto the focused column's cwd (base) → base/sub.
        // (The occupied-column refuse was removed — removal now resets the
        // column instead — so assert the path resolution directly.)
        let resolved = app
            .resolve_worktree_arg("sub")
            .expect("relative path resolves");
        assert_eq!(
            resolved,
            base.join("sub"),
            "relative path resolved against the focused column's cwd"
        );

        // Inside an archive that cwd is the container *file's* path, so joining
        // onto it would name a worktree inside a tarball. The project root is
        // what a relative worktree path means there.
        let archive = base.join("pkg.tar.gz");
        let mut b = crate::archive::index::IndexBuilder::new(10);
        b.push(
            "member.txt",
            crate::archive::index::Draft::file(1, crate::archive::index::Locator::Staged),
        );
        let (index, _) = b.finish(archive.clone(), crate::archive::ArchiveFormat::TarGz, 10);
        app.state.mounts.insert(
            crate::archive::ArchiveMount {
                index,
                journal: crate::archive::Journal::default(),
                staged: crate::archive::journal::StagedStats::new(),
                capability: crate::archive::Capability::ReadWrite,
                warnings: Vec::new(),
                staging_root: base.join("staging"),
                last_used: 0,
                depth: 0,
                editing: Vec::new(),
                given: crate::archive::mount::GivenOut::new(),
            },
            &[],
        );
        app.state.active_project_mut().home = Some(base.clone());
        app.state
            .active_project_mut()
            .left
            .git_cache
            .current_repo_root = None;
        app.state.active_project_mut().left.listing.dir = archive;
        assert_eq!(
            app.resolve_worktree_arg("sub")
                .expect("relative path still resolves"),
            base.join("sub"),
            "not a path inside the container"
        );
    });
}

/// `W d` (worktree delete) refuses when the OTHER column is open inside the
/// worktree being removed — mirrors the MCP `remove_worktree` occupied guard,
/// so the in-app key is no less safe than the tool. Without it, deleting `a`'s
/// worktree while `b` sits in a subdir strands `b` on a removed directory.
#[test]
fn worktree_delete_refuses_when_other_column_inside() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let root = std::fs::canonicalize(tmp.path()).unwrap();
        let wt = root.join("wt");
        let sub = wt.join("sub");
        std::fs::create_dir_all(&sub).unwrap();

        let mut app = App::test_app(wt); // a in wt (the delete target)
        app.open_second_commander_at(&sub); // b in wt/sub
        // Focus a (the worktree we'll delete); mark it a git repo so the delete
        // path proceeds past the "not in a git repository" check.
        app.state
            .active_project_mut()
            .vsplit
            .as_mut()
            .unwrap()
            .focus = state::Side::Left;
        app.state.active_project_mut().left.git.info = Some("main".to_string());
        assert_eq!(app.focused_side(), state::Side::Left);

        let _ = app.apply(&Action::WorktreeDelete);
        assert!(
            !matches!(app.state.mode, Mode::Prompting(_)),
            "refused: no confirm prompt shown"
        );
        assert!(
            app.state
                .flash
                .as_ref()
                .is_some_and(|f| f.text.contains("move it out first")),
            "flashed the occupied-column refusal"
        );

        // Control: move b out of the worktree → the delete now prompts.
        app.state
            .active_project_mut()
            .right
            .as_mut()
            .unwrap()
            .listing
            .dir = root;
        let _ = app.apply(&Action::WorktreeDelete);
        assert!(
            matches!(
                &app.state.mode,
                Mode::Prompting(p) if matches!(p.kind, PromptKind::WorktreeDeleteConfirm(_))
            ),
            "b no longer inside → delete confirm prompt shown"
        );
    });
}

/// The off-thread MCP worktree path: plan_worktree_job (sync validate) →
/// spawn_worktree_job (worker does the gix add) → apply_worktree_outcomes (main
/// loop refresh+context) → the reply lands on the client's one-shot channel.
/// Guards that off-threading the heavy IO still answers the client correctly.
#[test]
fn mcp_create_worktree_runs_off_thread_and_replies() {
    use crate::mcp_cmd::{McpCommand, McpResponse};
    let tmp = tempfile::tempdir().unwrap();
    // Route through the cwd-pinned + retrying test helper; the local
    // `current_dir(dir)` spawn flakes under the parallel suite's cwd thrash.
    let run_git = |dir: &std::path::Path, args: &[&str]| {
        crate::git::test_support::run_git(dir, args);
    };
    crate::state::with_state_root(tmp.path(), || {
        let repo = std::fs::canonicalize(tmp.path()).unwrap().join("repo");
        std::fs::create_dir(&repo).unwrap();
        run_git(&repo, &["init", "-q", "--initial-branch=main"]);
        std::fs::write(repo.join("f.txt"), "v1\n").unwrap();
        run_git(&repo, &["add", "f.txt"]);
        run_git(&repo, &["commit", "-q", "-m", "v1"]);

        let mut app = App::test_app(repo.clone());
        app.state.update_repo_root(state::Side::Left, &repo);

        // Validate on the loop, then hand the gix add to a worker.
        let job = app
            .plan_worktree_job(&McpCommand::CreateWorktree {
                branch: "wt-async".into(),
                base: None,
                open: false,
                pane_id: None,
                cwd: None,
            })
            .expect("a worktree command")
            .expect("validation passes");
        let (tx, rx) = std::sync::mpsc::channel();
        app.spawn_worktree_job(job, crate::app::worktree_ops::WorktreeCompletion::Mcp(tx));

        // Worker runs off-thread (no wake tx in tests); poll the landing.
        for _ in 0..500 {
            if !app.runtime.worktree_results.is_empty() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(
            app.apply_worktree_outcomes(),
            "landed outcome applied (refresh+context) + redraw requested"
        );
        let resp = rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .expect("the worker replied on the client's channel");
        match resp {
            McpResponse::Ok { message } => {
                assert!(
                    message.contains("wt-async"),
                    "reply carries the branch: {message}"
                );
                assert!(
                    message.contains("path"),
                    "reply carries the new worktree path"
                );
            }
            McpResponse::Error { message } => panic!("create failed: {message}"),
        }
    });
}

/// A landed `create_worktree` outcome as the worker builds it, minus the git:
/// the tree at `path` exists, and `open` asks for it in column `b`.
fn created_worktree_outcome(
    path: &std::path::Path,
    open: bool,
    completion: crate::app::worktree_ops::WorktreeCompletion,
    project: state::ProjectId,
) -> crate::app::worktree_ops::WorktreeOutcome {
    crate::app::worktree_ops::WorktreeOutcome {
        result: crate::app::worktree_ops::WorktreeJobResult {
            response: crate::mcp_cmd::McpResponse::Ok {
                message: "{}".into(),
            },
            flash: Some(format!("[mcp] created worktree {} (wt)", path.display())),
            mutated: true,
            open_path: open.then(|| path.to_path_buf()),
            removed: None,
            leave_for: None,
            created_path: Some(path.to_path_buf()),
        },
        completion,
        project,
        origin: None,
    }
}

/// `create_worktree open:true` opens `b` only in the project that asked (#99):
/// a checkout can take seconds, and if that project has closed by the time it
/// lands, the tree is still created and the agent still answered, but nobody
/// else's columns move. An open project that asked gets `b` whether or not the
/// user is in it (`create_worktree_from_another_project_opens_b_there`).
#[test]
fn a_created_worktree_opens_b_only_in_the_project_that_asked() {
    use crate::app::worktree_ops::WorktreeCompletion;
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let base = std::fs::canonicalize(tmp.path()).unwrap();
        let (home, tree) = (base.join("home"), base.join("tree"));
        std::fs::create_dir(&home).unwrap();
        std::fs::create_dir(&tree).unwrap();
        let mut app = App::test_app(home);

        let (tx, rx) = std::sync::mpsc::channel();
        let foreign = state::ProjectId::new();
        let outcome = created_worktree_outcome(&tree, true, WorktreeCompletion::Mcp(tx), foreign);
        app.runtime.worktree_results.land(outcome);
        assert!(app.apply_worktree_outcomes());
        app.land_open_folders();
        assert!(
            rx.try_recv().is_ok(),
            "the agent is answered whichever project is active"
        );
        assert!(
            app.state.active_project().right.is_none(),
            "another project's worktree opened b here"
        );
        assert!(
            !app.flash_text().unwrap_or_default().contains("opened in b"),
            "the flash claims an open that didn't happen: {:?}",
            app.flash_text()
        );

        let (tx, rx) = std::sync::mpsc::channel();
        let active = app.state.active;
        let outcome = created_worktree_outcome(&tree, true, WorktreeCompletion::Mcp(tx), active);
        app.runtime.worktree_results.land(outcome);
        assert!(app.apply_worktree_outcomes());
        app.land_open_folders();
        assert!(rx.try_recv().is_ok());
        assert_eq!(
            app.state
                .active_project()
                .right
                .as_ref()
                .map(|b| b.listing.dir.clone()),
            Some(tree),
            "the project that asked gets the tree in b"
        );
        assert!(
            app.flash_text().unwrap_or_default().contains("opened in b"),
            "{:?}",
            app.flash_text()
        );
    });
}

/// `W n` enters the new tree only if the project it was pressed in is still the
/// active one when the checkout lands (#99). Entering it is a chdir, which
/// unit tests never do, so the positive case is left to the real binary.
#[test]
fn a_w_n_worktree_is_entered_only_by_the_project_that_asked() {
    use crate::app::worktree_ops::WorktreeCompletion;
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let base = std::fs::canonicalize(tmp.path()).unwrap();
        let (home, tree) = (base.join("home"), base.join("tree"));
        std::fs::create_dir(&home).unwrap();
        std::fs::create_dir(&tree).unwrap();
        let mut app = App::test_app(home.clone());
        app.state
            .active_project_mut()
            .left
            .listing
            .dir
            .clone_from(&home);

        let outcome = created_worktree_outcome(
            &tree,
            false,
            WorktreeCompletion::InteractiveCreate,
            state::ProjectId::new(),
        );
        app.runtime.worktree_results.land(outcome);
        assert!(app.apply_worktree_outcomes());
        app.land_open_folders();
        assert_eq!(
            app.state.cur().listing.dir,
            home,
            "another project's W n moved this column"
        );
        assert!(
            app.flash_text()
                .is_some_and(|f| f.contains(&tree.display().to_string())),
            "the new tree is still reported: {:?}",
            app.flash_text()
        );
    });
}

/// When `create_worktree open:true` can't open the new tree in `b`, the failure
/// has to stay on screen. The tree was created, but nothing opened where the
/// agent's follow-ups are about to go.
#[test]
fn a_worktree_that_fails_to_open_in_b_keeps_its_error_on_screen() {
    use crate::app::worktree_ops::WorktreeCompletion;
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let base = std::fs::canonicalize(tmp.path()).unwrap();
        let home = base.join("home");
        std::fs::create_dir(&home).unwrap();
        // Never created, so `b` can't open it.
        let gone = base.join("gone");
        let mut app = App::test_app(home);

        let (tx, rx) = std::sync::mpsc::channel();
        let active = app.state.active;
        let outcome = created_worktree_outcome(&gone, true, WorktreeCompletion::Mcp(tx), active);
        app.runtime.worktree_results.land(outcome);
        assert!(app.apply_worktree_outcomes());
        app.land_open_folders();
        assert!(rx.try_recv().is_ok());
        assert!(app.state.active_project().right.is_none());
        let flash = app.state.flash.as_ref().expect("a flash");
        assert!(
            matches!(flash.kind, crate::app::FlashKind::Error),
            "the open's failure was replaced by: {:?}",
            flash.text
        );
    });
}

/// `open_worktree` answers with what happened. A directory `b` can't read
/// isn't open in `b`, so the agent must not be told it is.
#[cfg(unix)]
#[test]
fn open_worktree_reports_a_b_that_failed_to_open() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let base = std::fs::canonicalize(tmp.path()).unwrap();
        let home = base.join("home");
        let locked = base.join("locked");
        std::fs::create_dir(&home).unwrap();
        std::fs::create_dir(&locked).unwrap();
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
        // A process that can read it anyway (root) can't build this case.
        let readable = std::fs::read_dir(&locked).is_ok();
        let mut app = App::test_app(home);
        let resp = app.answer_to(crate::mcp_cmd::McpCommand::OpenWorktree {
            path: locked.display().to_string(),
        });
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();
        if readable {
            return;
        }
        assert!(
            matches!(resp, crate::mcp_cmd::McpResponse::Error { .. }),
            "an unreadable dir was reported open: {resp:?}"
        );
        assert!(app.state.active_project().right.is_none());
    });
}

/// A non-directory path is an error and leaves the layout unchanged.
#[test]
fn mcp_open_worktree_rejects_non_dir() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let mut app = App::test_app(tmp.path().to_path_buf());
        let resp = app.answer_to(crate::mcp_cmd::McpCommand::OpenWorktree {
            path: tmp.path().join("does-not-exist").display().to_string(),
        });
        assert!(matches!(resp, crate::mcp_cmd::McpResponse::Error { .. }));
        assert!(
            app.state.active_project().right.is_none(),
            "b not opened on error"
        );
    });
}

/// The scope registry: register → list → release round-trips through the MCP
/// apply path. register_scope resolves the claiming tab's stable owner key,
/// returns the new claim id + any conflicting merges; list_scopes serializes
/// the registry; release_scope drops the claim by id.
#[test]
fn register_list_release_scope_round_trip() {
    use crate::mcp_cmd::{McpCommand, McpResponse};
    let tmp = short_dir();
    crate::state::with_state_root(tmp.path(), || {
        let mut app = App::test_app_in_jars(tmp.path().to_path_buf(), &tmp);
        app.open_landed_tab("cat"); // a tab to own the claim

        let ok = |r: McpResponse| match r {
            McpResponse::Ok { message } => message,
            McpResponse::Error { message } => panic!("unexpected error: {message}"),
        };

        // register a `merging` claim on the focused tab (pane_id/pane = None).
        let msg = ok(app.execute_mcp_command(McpCommand::RegisterScope {
            pane_id: None,
            pane: None,
            paths: vec!["src/app/session.rs".to_string()],
            intent: "merging".to_string(),
            pr: Some("#661".to_string()),
            note: None,
        }));
        let v: serde_json::Value = serde_json::from_str(&msg).unwrap();
        let claim_id = v["claim_id"].as_u64().expect("claim_id in reply");
        assert_eq!(
            v["conflicting_merges"].as_array().unwrap().len(),
            0,
            "no other claim ⇒ no conflicts"
        );
        assert_eq!(app.state.scope_registry.len(), 1);

        // list_scopes serializes the registry as JSON.
        let listed = ok(app.execute_mcp_command(McpCommand::ListScopes));
        let arr: serde_json::Value = serde_json::from_str(&listed).unwrap();
        assert_eq!(arr.as_array().unwrap().len(), 1);
        assert_eq!(arr[0]["pr"], "#661");
        assert_eq!(arr[0]["intent"], "merging");

        // release_scope drops it by id.
        ok(app.execute_mcp_command(McpCommand::ReleaseScope { id: claim_id }));
        assert!(
            app.state.scope_registry.is_empty(),
            "release_scope drops the claim"
        );
    });
}

/// Closing the owning tab auto-releases its scope claims: a closed tab never
/// leaves a stale claim behind (the owner key is unique per tab, so a
/// sibling's claims survive).
#[test]
fn closing_a_tab_auto_releases_its_scope_claims() {
    use crate::mcp_cmd::{McpCommand, McpResponse};
    let tmp = short_dir();
    crate::state::with_state_root(tmp.path(), || {
        let mut app = App::test_app_in_jars(tmp.path().to_path_buf(), &tmp);
        app.open_landed_tab("cat");
        let resp = app.execute_mcp_command(McpCommand::RegisterScope {
            pane_id: None,
            pane: None,
            paths: vec!["x".to_string()],
            intent: "editing".to_string(),
            pr: None,
            note: None,
        });
        assert!(matches!(resp, McpResponse::Ok { .. }));
        assert_eq!(app.state.scope_registry.len(), 1);

        app.close_active_tab_now();
        assert!(
            app.state.scope_registry.is_empty(),
            "closing the owning tab releases its claims"
        );
    });
}

// A conflicting `Merging` claim owned by someone else, for the wait tests.
#[cfg(test)]
fn other_merge_claim(paths: &[&str]) -> crate::state::scope_registry::ScopeClaim {
    crate::state::scope_registry::ScopeClaim {
        id: 1,
        owner: "other-agent".to_string(),
        owner_label: "codex".to_string(),
        paths: paths.iter().map(|s| (*s).to_string()).collect(),
        intent: crate::state::scope_registry::ScopeIntent::Merging,
        pr: None,
        note: None,
        claimed_at_secs: 0,
    }
}

/// `wait_for_scope_clear`: with no conflicting merge, the caller is answered
/// `cleared` immediately — nothing parks.
#[test]
fn wait_for_scope_clear_immediate_when_no_conflict() {
    use crate::mcp_cmd::McpResponse;
    let tmp = short_dir();
    crate::state::with_state_root(tmp.path(), || {
        let mut app = App::test_app_in_jars(tmp.path().to_path_buf(), &tmp);
        app.open_landed_tab("cat");
        let (tx, rx) = std::sync::mpsc::channel();
        app.handle_scope_wait(None, None, vec!["src/x.rs".to_string()], 5_000, tx, None);
        assert!(
            app.runtime.scope_waiters.is_empty(),
            "no conflict ⇒ not parked"
        );
        match rx.try_recv().expect("immediate reply") {
            McpResponse::Ok { message } => assert!(message.contains("cleared")),
            McpResponse::Error { message } => panic!("unexpected error: {message}"),
        }
    });
}

/// `wait_for_scope_clear`: a conflicting merge parks the caller; releasing it
/// and settling resumes them with `cleared`.
#[test]
fn wait_for_scope_clear_parks_then_clears_on_release() {
    use crate::mcp_cmd::McpResponse;
    let tmp = short_dir();
    crate::state::with_state_root(tmp.path(), || {
        let mut app = App::test_app_in_jars(tmp.path().to_path_buf(), &tmp);
        app.open_landed_tab("cat");
        app.state
            .scope_registry
            .push(other_merge_claim(&["src/x.rs"]));
        let (tx, rx) = std::sync::mpsc::channel();
        app.handle_scope_wait(None, None, vec!["src/x.rs".to_string()], 60_000, tx, None);
        assert_eq!(app.runtime.scope_waiters.len(), 1, "conflict ⇒ parked");
        assert!(rx.try_recv().is_err(), "no reply while parked");

        // Release the conflict, settle → the waiter resumes cleared + is dropped.
        app.state.scope_registry.clear();
        let mut ctx = RunCtx::for_test();
        app.settle_scope_waiters(std::time::Instant::now(), &mut ctx);
        assert!(
            app.runtime.scope_waiters.is_empty(),
            "resolved waiter removed"
        );
        match rx.try_recv().expect("cleared reply") {
            McpResponse::Ok { message } => assert!(message.contains("cleared")),
            McpResponse::Error { message } => panic!("unexpected error: {message}"),
        }
    });
}

/// `wait_for_scope_clear`: a conflict that persists past the deadline resolves
/// as `timed_out` (bounded — no unbounded block).
#[test]
fn wait_for_scope_clear_times_out_when_conflict_persists() {
    use crate::mcp_cmd::McpResponse;
    let tmp = short_dir();
    crate::state::with_state_root(tmp.path(), || {
        let mut app = App::test_app_in_jars(tmp.path().to_path_buf(), &tmp);
        app.open_landed_tab("cat");
        app.state
            .scope_registry
            .push(other_merge_claim(&["src/x.rs"]));
        let (tx, rx) = std::sync::mpsc::channel();
        // timeout_ms = 0 ⇒ deadline is "now"; the conflict is present so it parks.
        app.handle_scope_wait(None, None, vec!["src/x.rs".to_string()], 0, tx, None);
        assert_eq!(app.runtime.scope_waiters.len(), 1);
        // Settle a hair later — deadline passed, conflict still stands ⇒ timed out.
        let mut ctx = RunCtx::for_test();
        app.settle_scope_waiters(
            std::time::Instant::now() + std::time::Duration::from_millis(10),
            &mut ctx,
        );
        assert!(app.runtime.scope_waiters.is_empty());
        match rx.try_recv().expect("timed_out reply") {
            McpResponse::Ok { message } => assert!(message.contains("timed_out")),
            McpResponse::Error { message } => panic!("unexpected error: {message}"),
        }
    });
}

/// A live archive mount used to take every worktree tool down with it: the
/// focused column's dir becomes the container *file's* path, and git discovery
/// from there fails with `path is not a directory`. Browsing a tarball is no
/// reason to lose `create_worktree`.
#[test]
fn mcp_create_worktree_works_while_the_column_is_inside_an_archive() {
    let tmp = tempfile::tempdir().unwrap();
    let run_git = |dir: &std::path::Path, args: &[&str]| {
        crate::git::test_support::run_git(dir, args);
    };
    crate::state::with_state_root(tmp.path(), || {
        let root = std::fs::canonicalize(tmp.path()).unwrap();
        let repo = root.join("repo");
        std::fs::create_dir(&repo).unwrap();
        run_git(&repo, &["init", "-q", "--initial-branch=main"]);
        std::fs::write(repo.join("f.txt"), "v1\n").unwrap();
        run_git(&repo, &["add", "f.txt"]);
        run_git(&repo, &["commit", "-q", "-m", "v1"]);

        let mut app = App::test_app(repo.clone());
        app.state.update_repo_root(state::Side::Left, &repo);
        app.state.active_project_mut().home = Some(repo.clone());

        // Stand the column inside an archive that lives *outside* the repo — the
        // shape that broke: `~/src/pkg.tar.gz` while the project is `~/src/spyc`.
        let archive = root.join("pkg.tar.gz");
        let mut b = crate::archive::index::IndexBuilder::new(10);
        b.push(
            "sub/a.txt",
            crate::archive::index::Draft::file(1, crate::archive::index::Locator::Staged),
        );
        let (index, _) = b.finish(archive.clone(), crate::archive::ArchiveFormat::TarGz, 10);
        app.state.mounts.insert(
            crate::archive::ArchiveMount {
                index,
                journal: crate::archive::Journal::default(),
                staged: crate::archive::journal::StagedStats::new(),
                capability: crate::archive::Capability::ReadWrite,
                warnings: Vec::new(),
                staging_root: root.join("staging"),
                last_used: 0,
                depth: 0,
                editing: Vec::new(),
                given: crate::archive::mount::GivenOut::new(),
            },
            &[],
        );
        // A mount clears the column's git state, exactly as entering one does.
        app.state
            .active_project_mut()
            .left
            .git_cache
            .current_repo_root = None;
        app.state.active_project_mut().left.listing.dir = archive.clone();
        assert!(
            !archive.is_dir(),
            "the premise: the column is somewhere that is not a directory"
        );

        let resp = app.execute_mcp_command(crate::mcp_cmd::McpCommand::CreateWorktree {
            branch: "from-inside-a-mount".to_string(),
            base: None,
            open: false,
            pane_id: None,
            cwd: None,
        });
        match resp {
            crate::mcp_cmd::McpResponse::Ok { message } => {
                let v: serde_json::Value = serde_json::from_str(&message).unwrap();
                let path = std::path::PathBuf::from(v["path"].as_str().unwrap());
                assert!(path.is_dir(), "worktree dir created: {path:?}");
                assert!(path.join("f.txt").exists(), "off the project's repo");
            }
            crate::mcp_cmd::McpResponse::Error { message } => {
                panic!("create_worktree from inside a mount errored: {message}")
            }
        }
    });
}

/// `CallerContext` describes the tab, not the column: an agent tab started in
/// worktree X is told X — its cwd, root and branch — while the user browses Y.
/// An id no live tab carries is described as no tab at all.
#[test]
fn pane_context_answers_for_the_tab_while_the_user_browses_elsewhere() {
    let tmp = short_dir();
    crate::state::with_state_root(tmp.path(), || {
        let root = std::fs::canonicalize(tmp.path()).unwrap();
        let (wt, y) = (root.join("wt"), root.join("y"));
        std::fs::create_dir(&wt).unwrap();
        std::fs::create_dir(&y).unwrap();
        crate::git::test_support::run_git(&wt, &["init", "-q", "-b", "feat/x"]);
        let mut app = App::test_app_in_jars(y.clone(), &tmp);
        assert!(app.open_landed_tab_in("cat", &wt));
        let id = app.runtime.project().pane_tabs.as_ref().unwrap().tabs()[0]
            .info
            .id
            .clone();

        let project = app.state.active;
        let mut about = |pane_id: &str| {
            let resp = app.execute_mcp_command(crate::mcp_cmd::McpCommand::CallerContext {
                pane_id: Some(pane_id.to_string()),
                project,
            });
            let crate::mcp_cmd::McpResponse::Ok { message } = resp else {
                panic!("an open project resolves: {resp:?}");
            };
            serde_json::from_str::<serde_json::Value>(&message).unwrap()
        };
        let pane = about(&id)["pane"].clone();
        let gone = about("no-such-pane");
        assert_eq!(pane["id"], id.as_str());
        assert_eq!(pane["tab"], 1);
        assert_eq!(pane["cwd"], wt.to_str().unwrap());
        assert_eq!(pane["worktree_root"], wt.to_str().unwrap());
        assert_eq!(pane["git_branch"], "feat/x");
        assert_eq!(
            app.snapshot_context().cwd,
            y,
            "the user's view is unchanged"
        );

        assert!(gone.get("pane").is_none(), "{gone}");
    });
}

/// `:activity dump` lists every live MCP connection with the tab it is bound
/// to and its call count, and the HUD summary counts them. The question it
/// answers is "which of my agents is actually talking to this spyc?".
#[test]
fn the_activity_dump_lists_each_mcp_connection_and_its_tab() {
    use crate::mcp_cmd::McpCommand;
    let tmp = short_dir();
    crate::state::with_state_root(tmp.path(), || {
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        let mut app = App::test_app_in_jars(dir.clone(), &tmp);
        assert!(app.open_landed_tab_in("cat", &dir));
        let id = app.runtime.project().pane_tabs.as_ref().unwrap().tabs()[0]
            .info
            .id
            .clone();
        app.execute_mcp_command(McpCommand::ConnectionInitialized {
            conn: 7,
            pane_id: Some(id),
        });
        app.execute_mcp_command(McpCommand::ConnectionInitialized {
            conn: 8,
            pane_id: None,
        });
        for _ in 0..2 {
            app.execute_mcp_command(McpCommand::ToolCalled {
                name: "git_status".into(),
                conn: Some(7),
            });
        }
        assert_eq!(app.view.activity.mcp_connection_summary(), "conn:2 bound:1");

        let dump = |app: &mut App| -> Vec<String> {
            app.dispatch_command("activity dump");
            let pager = app.view.project().pager.as_ref().expect("dump opened");
            pager
                .lines
                .iter()
                .map(|l| l.spans.iter().map(|s| s.content.as_ref()).collect())
                .collect()
        };
        let lines = dump(&mut app);
        let conn = |n: &str| {
            lines
                .iter()
                .find(|l| l.trim_start().starts_with(n))
                .cloned()
        };
        let seven = conn("#7").unwrap_or_else(|| panic!("{lines:#?}"));
        assert!(
            seven.contains("tab [1] \"cat\"") && seven.contains("calls:2"),
            "{seven}"
        );
        let eight = conn("#8").unwrap_or_else(|| panic!("{lines:#?}"));
        assert!(
            eight.contains("unattributed") && eight.contains("calls:0"),
            "{eight}"
        );

        app.execute_mcp_command(McpCommand::ConnectionClosed { conn: 7 });
        assert_eq!(app.view.activity.mcp_connection_summary(), "conn:1 bound:0");
        app.view.project_mut().pager = None;
        let lines = dump(&mut app);
        assert!(
            !lines.iter().any(|l| l.trim_start().starts_with("#7")),
            "{lines:#?}"
        );
    });
}

/// #1868: an agent's `set_filter` pattern is flashed, and so noted in the event
/// log, with its control and format characters escaped.
#[test]
fn an_agents_filter_is_flashed_escaped() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let mut app = App::test_app(tmp.path().to_path_buf());
        app.execute_mcp_command(crate::mcp_cmd::McpCommand::SetFilter {
            pattern: Some("x\u{202e}y\u{1b}[2J".to_owned()),
        });
        let flash = app.flash_text().unwrap_or_default();
        assert!(flash.contains(r"x\u{202e}y\u{1b}[2J"), "{flash:?}");
        assert!(!flash.contains(['\u{202e}', '\u{1b}']), "{flash:?}");
    });
}
