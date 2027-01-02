use crate::fork_lock::Fork;

use super::jar_start::short_dir;
use super::*;
use crate::app::{RowData, View};
use crate::fs::EntryKind;

/// A `!` capture runs in the FOCUSED column's dir — `!touch foo` with `b`
/// focused lands in `b`, not `a`/PROJECT_HOME. Regression: `start_capture`
/// hardcoded `state.left.listing.dir`.
#[test]
fn capture_runs_in_the_focused_columns_dir() {
    let tmp = short_dir();
    crate::state::with_state_root(tmp.path(), || {
        let a = std::fs::canonicalize(tmp.path()).unwrap().join("a");
        let b = std::fs::canonicalize(tmp.path()).unwrap().join("b");
        std::fs::create_dir(&a).unwrap();
        std::fs::create_dir(&b).unwrap();
        let mut app = App::test_app_in_jars(a.clone(), &tmp);
        app.open_second_commander_at(&b); // b focused
        assert_eq!(app.focused_side(), state::Side::Right);

        app.start_landed_capture("touch marker.txt", "touch", "!touch marker.txt");

        let in_b = b.join("marker.txt");
        crate::patience::until_seen(
            "! to run in b (focused) → b/marker.txt",
            std::time::Duration::from_millis(10),
            || in_b.exists() || a.join("marker.txt").exists(),
            || format!("in a: {}", a.join("marker.txt").exists()),
        );
        assert!(in_b.exists(), "! ran in b (focused) → b/marker.txt");
        assert!(
            !a.join("marker.txt").exists(),
            "did NOT run in a / PROJECT_HOME"
        );
    });
}

/// `:;<cmd>` (typed foreground shell) runs in the FOCUSED column's dir, like
/// the `;` prompt and `!` capture — `:;touch foo` with `b` focused lands in
/// `b`. Regression: the typed `:;` path hardcoded `state.left.listing.dir`
/// while the other shell-spawn paths were converted to follow `cur()`.
#[test]
fn typed_shell_command_runs_in_the_focused_columns_dir() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let a = std::fs::canonicalize(tmp.path()).unwrap().join("a");
        let b = std::fs::canonicalize(tmp.path()).unwrap().join("b");
        std::fs::create_dir(&a).unwrap();
        std::fs::create_dir(&b).unwrap();
        let mut app = App::test_app(a.clone());
        app.open_second_commander_at(&b); // b focused
        assert_eq!(app.focused_side(), state::Side::Right);

        app.dispatch_command(";touch marker.txt");

        let in_b = b.join("marker.txt");
        crate::patience::until_seen(
            ":; to run in b (focused) → b/marker.txt",
            std::time::Duration::from_millis(10),
            || in_b.exists() || a.join("marker.txt").exists(),
            || format!("in a: {}", a.join("marker.txt").exists()),
        );
        assert!(in_b.exists(), ":; ran in b (focused) → b/marker.txt");
        assert!(
            !a.join("marker.txt").exists(),
            "did NOT run in a / PROJECT_HOME"
        );
    });
}

/// The COMPOSED gitignore-drop (`drop_gitignored_fs_events`): across a column in
/// a repo, FSEvents under a gitignored build subtree (`target/`) are dropped so
/// cargo-build churn can't spam refresh — but three exemptions SURVIVE the drop:
/// a cwd-level gitignored file (a visible row changed), a normal source edit,
/// and the open vertical-split preview file even when it lives under the
/// gitignored subtree (else its save never reaches the live reload). The pure
/// pieces (`is_cwd_level`, `excludes::with_checker`) are tested in isolation;
/// this pins their composition in the retain_mut drain.
#[test]
fn gitignored_fs_event_drop_keeps_cwd_level_source_and_preview() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let repo = std::fs::canonicalize(tmp.path()).unwrap();
        gix::init(&repo).unwrap();
        std::fs::write(repo.join(".gitignore"), "target/\n*.log\n").unwrap();

        let mut app = App::test_app(repo.clone());
        app.state.update_repo_root(state::Side::Left, &repo);
        // The open preview points at a file under the gitignored `target/`.
        let preview = repo.join("target/preview.md");
        let mut pv = crate::ui::pager::PagerView::new_plain("preview", vec!["x".to_string()]);
        pv.source_path = Some(preview.clone());
        app.view.project_mut().right_pager = Some(pv);

        let ev = |p: &std::path::Path| {
            notify::Event::new(notify::EventKind::Any).add_path(p.to_path_buf())
        };
        let log = repo.join("debug.log"); // cwd-level + gitignored → keep
        let src = repo.join("src/main.rs"); // ordinary edit → keep
        let obj = repo.join("target/debug/foo.o"); // gitignored subtree churn → drop
        let mut pending = vec![ev(&log), ev(&src), ev(&obj), ev(&preview)];

        app.drop_gitignored_fs_events(&mut pending);

        let survived: std::collections::HashSet<std::path::PathBuf> = pending
            .iter()
            .flat_map(|e| e.paths.iter().cloned())
            .collect();
        assert!(survived.contains(&log), "cwd-level gitignored file kept");
        assert!(survived.contains(&src), "ordinary source edit kept");
        assert!(
            survived.contains(&preview),
            "open preview file kept even under target/"
        );
        assert!(
            !survived.contains(&obj),
            "gitignored build-subtree churn dropped"
        );
    });
}

/// The gitignore drop runs on every loop iteration, and most iterations (a pane
/// output wake, a key, a timer) carry no FsEvents. An empty batch has nothing to
/// filter, so it must not build the exclude checker: each build reopens the repo
/// and SHA-1-verifies the whole index, which a busy agent pane paid per wake.
/// The non-empty half proves the counter counts, so the zero isn't vacuous.
#[test]
fn empty_fs_batch_builds_no_gitignore_checker() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let a = std::fs::canonicalize(tmp.path()).unwrap().join("a");
        let b = std::fs::canonicalize(tmp.path()).unwrap().join("b");
        for repo in [&a, &b] {
            std::fs::create_dir(repo).unwrap();
            gix::init(repo).unwrap();
            std::fs::write(repo.join(".gitignore"), "target/\n").unwrap();
        }
        let mut app = App::test_app(a.clone());
        app.state.update_repo_root(state::Side::Left, &a);
        app.open_second_commander_at(&b);
        app.state.update_repo_root(state::Side::Right, &b);

        crate::git::excludes::reset_checker_builds();
        app.drop_gitignored_fs_events(&mut Vec::new());
        assert_eq!(
            crate::git::excludes::checker_builds(),
            0,
            "no FsEvents pending → no checker built for either column"
        );

        let ev = |p: std::path::PathBuf| notify::Event::new(notify::EventKind::Any).add_path(p);
        let src = b.join("src/main.rs");
        let mut pending = vec![ev(a.join("target/debug/foo.o")), ev(src.clone())];
        app.drop_gitignored_fs_events(&mut pending);
        assert_eq!(
            crate::git::excludes::checker_builds(),
            2,
            "a pending batch builds one checker per column in a repo"
        );
        let survived: Vec<_> = pending.iter().flat_map(|e| e.paths.clone()).collect();
        assert_eq!(survived, vec![src], "the batch was still filtered");
    });
}

/// Dual fs-watch: with a second commander open, the fs-event path predicates
/// recognize column `b`'s tree + gitdir too — so `b`'s working-tree edits and
/// index/HEAD changes drive a refresh, not just the ≤1 s poll.
#[test]
fn fs_predicates_recognize_the_second_column() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let a = std::fs::canonicalize(tmp.path()).unwrap().join("a");
        let b = std::fs::canonicalize(tmp.path()).unwrap().join("b");
        std::fs::create_dir(&a).unwrap();
        std::fs::create_dir(&b).unwrap();
        let mut app = App::test_app(a.clone());
        app.state.active_project_mut().left.git_cache.current_gitdir = Some(a.join(".git"));
        app.open_second_commander_at(&b);
        app.state
            .active_project_mut()
            .right
            .as_mut()
            .unwrap()
            .git_cache
            .current_gitdir = Some(b.join(".git"));

        // b's tree + index/HEAD are recognized…
        assert!(app.is_listing_path(&b.join("src/main.rs")), "b tree file");
        assert!(app.is_gitdir_status_path(&b.join(".git/index")), "b index");
        assert!(app.is_gitdir_status_path(&b.join(".git/HEAD")), "b HEAD");
        // …and a's still are (both columns active)…
        assert!(app.is_listing_path(&a.join("lib.rs")), "a tree file");
        assert!(app.is_gitdir_status_path(&a.join(".git/index")), "a index");
        // …while b's .git housekeeping is still rejected.
        assert!(
            !app.is_gitdir_status_path(&b.join(".git/objects/ab/cd")),
            "b objects churn rejected"
        );
    });
}

/// `/` incremental search moves the FOCUSED column's cursor — searching in `b`
/// must not scroll `a`. Regression: the match application hardcoded `left`.
#[test]
fn slash_search_targets_the_focused_column() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let left_dir = tmp.path().join("left");
        let right_dir = tmp.path().join("right");
        std::fs::create_dir(&left_dir).unwrap();
        std::fs::create_dir(&right_dir).unwrap();
        let mut app = App::test_app(left_dir);
        app.open_second_commander_at(&right_dir); // b focused

        // Deterministic rows for b; a starts at cursor 0.
        let r = app.state.active_project_mut().right.as_mut().unwrap();
        r.rows = vec![
            RowData {
                path: right_dir.join("alpha"),
                display: "alpha".to_string(),
                kind: EntryKind::File,
                deleted: false,
                away: false,
                entry_id: None,
            },
            RowData {
                path: right_dir.join("zebra"),
                display: "zebra".to_string(),
                kind: EntryKind::File,
                deleted: false,
                away: false,
                entry_id: None,
            },
        ];
        r.cursor.index = 0;

        app.apply(&Action::SearchPrompt).unwrap(); // saves b's cursor (0)
        for c in "zeb".chars() {
            app.handle_key(key(c)).unwrap();
        }
        assert_eq!(
            app.state
                .active_project()
                .right
                .as_ref()
                .unwrap()
                .cursor
                .index,
            1,
            "/ moved b's cursor to the match"
        );
        assert_eq!(
            app.state.active_project().left.cursor.index,
            0,
            "a's cursor is untouched by a search in b"
        );
    });
}

/// Dual git: each column resolves + shows its OWN repo's markers and branch —
/// `b` in a different repo doesn't inherit `a`'s state, and the two don't
/// collide on a single generation. (Sync walk: test harness has no worker, so
/// `git_file_statuses_cached` runs inline.)
#[test]
fn dual_git_each_column_shows_its_own_repo() {
    use std::path::Path;
    let tmp = tempfile::tempdir().unwrap();
    let run_git = |dir: &Path, args: &[&str]| {
        let ok = crate::git::test_support::git_command(dir)
            .args(args)
            .fork_status()
            .expect("spawn git")
            .success();
        assert!(ok, "git {args:?} failed in {dir:?}");
    };
    let mk_repo = |name: &str| {
        let d = std::fs::canonicalize(tmp.path()).unwrap().join(name);
        std::fs::create_dir(&d).unwrap();
        run_git(&d, &["init", "-q", "--initial-branch=main"]);
        std::fs::write(d.join("file.txt"), "v1\n").unwrap();
        run_git(&d, &["add", "file.txt"]);
        run_git(&d, &["commit", "-q", "-m", "v1"]);
        d
    };
    crate::state::with_state_root(tmp.path(), || {
        let repo_a = mk_repo("a"); // stays clean
        let repo_b = mk_repo("b");
        std::fs::write(repo_b.join("file.txt"), "v2\n").unwrap(); // b is dirty

        let mut app = App::test_app(repo_a.clone());
        app.state.update_repo_root(state::Side::Left, &repo_a);
        app.state.refresh_git_state(); // a: clean
        app.open_second_commander_at(&repo_b); // resolves + refreshes b (dirty)

        assert!(
            app.state.active_project().left.git.files.is_empty(),
            "a (clean) has no markers: {:?}",
            app.state.active_project().left.git.files
        );
        assert_eq!(
            app.state.active_project().left.git.info.as_deref(),
            Some("main"),
            "a clean branch"
        );
        let b = app.state.active_project().right.as_ref().expect("b open");
        assert!(
            b.git.files.contains_key("file.txt"),
            "b shows ITS own M marker, not a's: {:?}",
            b.git.files
        );
        assert!(
            b.git.info.as_deref().is_some_and(|s| s.ends_with('*')),
            "b's branch shows dirty: {:?}",
            b.git.info
        );
    });
}

/// Reproduction attempt for the reported "right-column markers go stale in a
/// worktree": open `b` at a real LINKED worktree that's dirty, then commit in
/// it and re-poll — `b`'s markers must converge to clean. Exercises the poll's
/// per-worktree-gitdir mtime key across a commit (the per-worktree `index`
/// moves, so the short-circuit must break and re-walk). Sync walk (no worker in
/// the harness).
#[test]
fn worktree_column_markers_clear_after_a_commit() {
    use std::path::Path;
    let tmp = tempfile::tempdir().unwrap();
    let run_git = |dir: &Path, args: &[&str]| {
        let ok = crate::git::test_support::git_command(dir)
            .args(args)
            .fork_status()
            .expect("spawn git")
            .success();
        assert!(ok, "git {args:?} failed in {dir:?}");
    };
    crate::state::with_state_root(tmp.path(), || {
        let base = std::fs::canonicalize(tmp.path()).unwrap();
        let main_repo = base.join("main");
        std::fs::create_dir(&main_repo).unwrap();
        run_git(&main_repo, &["init", "-q", "--initial-branch=main"]);
        std::fs::write(main_repo.join("seed.txt"), "s\n").unwrap();
        run_git(&main_repo, &["add", "seed.txt"]);
        run_git(&main_repo, &["commit", "-q", "-m", "seed"]);
        // A linked worktree on a new branch (sibling dir).
        let wt = base.join("wt");
        run_git(
            &main_repo,
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                "feature",
                wt.to_str().unwrap(),
            ],
        );
        // Dirty a tracked file in the worktree.
        std::fs::write(wt.join("seed.txt"), "changed\n").unwrap();

        let mut app = App::test_app(main_repo.clone());
        app.state.update_repo_root(state::Side::Left, &main_repo);
        app.open_second_commander_at(&wt); // b at the worktree — dirty
        assert!(
            app.state
                .active_project()
                .right
                .as_ref()
                .expect("b open")
                .git
                .files
                .contains_key("seed.txt"),
            "precondition: b shows the dirty marker before the commit"
        );

        // Commit the change IN the worktree — working tree goes clean, and the
        // per-worktree `index` mtime moves.
        run_git(&wt, &["add", "seed.txt"]);
        run_git(&wt, &["commit", "-q", "-m", "in-wt"]);

        // The 1 Hz safety-net poll (or an fs-event) re-runs this.
        app.state.refresh_git_state();

        let b = app
            .state
            .active_project()
            .right
            .as_ref()
            .expect("b still open");
        assert!(
            b.git.files.is_empty(),
            "b's markers must clear after the worktree commit — got stale {:?}",
            b.git.files
        );
        assert_eq!(
            b.git.info.as_deref(),
            Some("feature"),
            "b's branch shows clean (no `*`) after commit: {:?}",
            b.git.info
        );
    });
}

/// `:why-git` opens a saveable pager whose per-column dump surfaces the
/// diagnostic fields — repo root/gitdir, the poll-cache-vs-on-disk key (the
/// short-circuit verdict), and the marker count — for the focused column's
/// repo. This is the "why are the markers stale" capture tool.
#[test]
fn why_git_dumps_per_column_refresh_state() {
    use std::path::Path;
    let tmp = tempfile::tempdir().unwrap();
    let run_git = |dir: &Path, args: &[&str]| {
        crate::git::test_support::git_command(dir)
            .args(args)
            .fork_status()
            .expect("spawn git");
    };
    crate::state::with_state_root(tmp.path(), || {
        let repo = std::fs::canonicalize(tmp.path()).unwrap().join("repo");
        std::fs::create_dir(&repo).unwrap();
        run_git(&repo, &["init", "-q", "--initial-branch=main"]);
        std::fs::write(repo.join("f.txt"), "v1\n").unwrap();
        run_git(&repo, &["add", "f.txt"]);
        run_git(&repo, &["commit", "-q", "-m", "v1"]);
        std::fs::write(repo.join("f.txt"), "dirty\n").unwrap(); // unstaged edit

        let mut app = App::test_app(repo.clone());
        app.state.update_repo_root(state::Side::Left, &repo);
        app.state.refresh_git_state();

        for effect in app.dispatch_command("why-git") {
            let Effect::FileOp(op) = effect else {
                panic!("a read: {effect:?}");
            };
            app.spawn_file_op(op);
        }
        let results = &mut app.runtime.file_results;
        crate::patience::until("the report", std::time::Duration::from_millis(1), || {
            !results.is_empty()
        });
        app.apply_file_outcomes();
        let view = app
            .view
            .project()
            .pager
            .as_ref()
            .expect(":why-git opens a pager");
        assert_eq!(view.title, "why-git");
        assert!(view.saveable, "the dump is yankable/saveable");
        let text: String = view
            .lines
            .iter()
            .map(|l| {
                l.spans
                    .iter()
                    .map(|s| s.content.as_ref())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n");
        for needle in [
            "[a (left)]",
            "repo_root:",
            "gitdir:",
            "git.files:",
            "→ next poll:",
            "git check-ignore -v FILE",
        ] {
            assert!(
                text.contains(needle),
                "why-git dump missing {needle:?}:\n{text}"
            );
        }
        assert!(
            text.contains("f.txt"),
            "the dirty file should show in the marker list:\n{text}"
        );
    });
}

/// `O` (new file) creates the file in the FOCUSED column's dir — so a worktree
/// in `b` gets the file, not `a`'s dir. Regression: the create path joined
/// `state.left.listing.dir`.
#[test]
fn new_file_creates_in_the_focused_column() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let a = tmp.path().join("a");
        let b = tmp.path().join("b");
        std::fs::create_dir(&a).unwrap();
        std::fs::create_dir(&b).unwrap();
        let mut app = App::test_app(a.clone());
        app.open_second_commander_at(&b); // b focused
        assert_eq!(app.focused_side(), state::Side::Right);

        // O → NewFile prompt, type a name, submit.
        let mut p = Prompt::simple(PromptKind::NewFile, "new file: ");
        p.buffer = "made_in_b.txt".to_string();
        app.state.mode = Mode::Prompting(p);
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::empty()))
            .unwrap();

        assert!(
            std::fs::canonicalize(&b)
                .unwrap()
                .join("made_in_b.txt")
                .exists(),
            "O creates the file in b (the focused column)"
        );
        assert!(
            !a.join("made_in_b.txt").exists(),
            "the file is NOT created in a"
        );
    });
}

/// `g w` (JumpWorktreeRoot) targets the FOCUSED column's own repo/worktree
/// root — `b` jumps to b's root, not a's. (PROJECT_HOME, jumped by `g h`,
/// stays the overall anchor.)
#[test]
fn gw_targets_the_focused_columns_worktree_root() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let dir_a = tmp.path().join("a");
        let dir_b = tmp.path().join("b");
        std::fs::create_dir(&dir_a).unwrap();
        std::fs::create_dir(&dir_b).unwrap();
        let mut app = App::test_app(dir_a);
        app.open_second_commander_at(&dir_b); // b focused

        let root_a = tmp.path().join("repoA");
        let root_b = tmp.path().join("repoB");
        app.state
            .active_project_mut()
            .left
            .git_cache
            .current_repo_root = Some(root_a);
        app.state
            .active_project_mut()
            .right
            .as_mut()
            .unwrap()
            .git_cache
            .current_repo_root = Some(root_b.clone());

        let fx = app.apply(&Action::JumpWorktreeRoot).unwrap();
        assert!(
            fx.iter()
                .any(|e| matches!(e, Effect::ChangeDir { path, .. } if *path == root_b)),
            "g w targets b's (focused) worktree root, not a's: {fx:?}"
        );
    });
}

/// grep `F` / find walk the FOCUSED column's worktree root via `tool_root`:
/// with `b` focused in a separate repo, the F-finder scopes to b's root — not
/// a's, not PROJECT_HOME. (MCP search shares the same root, exercised in
/// `mcp::tests::search_root_overrides_project_home`.)
#[test]
fn find_picker_walks_the_focused_columns_worktree_root() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let dir_a = tmp.path().join("a");
        let dir_b = tmp.path().join("b");
        std::fs::create_dir(&dir_a).unwrap();
        std::fs::create_dir(&dir_b).unwrap();
        let mut app = App::test_app(dir_a);
        app.open_second_commander_at(&dir_b); // b focused

        let root_a = tmp.path().join("repoA");
        let root_b = tmp.path().join("repoB");
        std::fs::create_dir(&root_a).unwrap();
        std::fs::create_dir(&root_b).unwrap();
        app.state
            .active_project_mut()
            .left
            .git_cache
            .current_repo_root = Some(root_a);
        app.state
            .active_project_mut()
            .right
            .as_mut()
            .unwrap()
            .git_cache
            .current_repo_root = Some(root_b.clone());

        app.open_find_picker();
        let root = app
            .runtime
            .find_picker
            .as_ref()
            .expect("finder open")
            .root
            .clone();
        assert_eq!(root, root_b, "F walks b's (focused) worktree root");
    });
}

/// Harpoon is per-column, pinned to each column's worktree: an entry appended
/// in `a` does NOT bleed into `b`'s list when `b` is a different worktree, and
/// vice versa. Harpoon stores ABSOLUTE paths, so a shared list would jump `b`
/// into `a`'s copy of a file — the wrong worktree/branch. Each column keeps
/// its own bookmarks keyed by `harpoon_root`.
#[test]
fn harpoon_is_per_column_pinned_to_each_worktree() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let dir_a = std::fs::canonicalize(tmp.path()).unwrap().join("a");
        let dir_b = std::fs::canonicalize(tmp.path()).unwrap().join("b");
        std::fs::create_dir(&dir_a).unwrap();
        std::fs::create_dir(&dir_b).unwrap();
        let fa = dir_a.join("fa.txt");
        let fb = dir_b.join("fb.txt");
        std::fs::write(&fa, "").unwrap();
        std::fs::write(&fb, "").unwrap();

        let mut app = App::test_app(dir_a.clone());
        // `a`'s worktree root enables + keys its harpoon.
        app.state
            .active_project_mut()
            .left
            .git_cache
            .current_repo_root = Some(dir_a);
        app.reconcile_harpoon();
        // Cursor on fa.txt → Ha appends it to a's list.
        app.state.active_project_mut().left.rows = vec![RowData {
            path: fa.clone(),
            display: "fa.txt".into(),
            kind: EntryKind::File,
            deleted: false,
            away: false,
            entry_id: None,
        }];
        app.state.active_project_mut().left.cursor.index = 0;
        app.harpoon_append();

        // Open `b` in its own worktree, harpoon fb.txt there.
        app.open_second_commander_at(&dir_b);
        app.state
            .active_project_mut()
            .right
            .as_mut()
            .unwrap()
            .git_cache
            .current_repo_root = Some(dir_b.clone());
        app.reconcile_harpoon();
        app.state.active_project_mut().right.as_mut().unwrap().rows = vec![RowData {
            path: fb.clone(),
            display: "fb.txt".into(),
            kind: EntryKind::File,
            deleted: false,
            away: false,
            entry_id: None,
        }];
        app.state
            .active_project_mut()
            .right
            .as_mut()
            .unwrap()
            .cursor
            .index = 0;
        app.harpoon_append();

        let a = app
            .state
            .active_project()
            .left
            .harpoon
            .as_ref()
            .expect("a harpoon loaded");
        let b = app
            .state
            .active_project()
            .right
            .as_ref()
            .unwrap()
            .harpoon
            .as_ref()
            .expect("b harpoon loaded");
        assert!(
            a.contains(&fa) && !a.contains(&fb),
            "a's list = a's file only"
        );
        assert!(
            b.contains(&fb) && !b.contains(&fa),
            "b's list = b's file only — no cross-worktree bleed"
        );
        assert_ne!(
            a.project, b.project,
            "each column's harpoon keys to its OWN worktree root"
        );
    });
}

/// What column `side` lists, by file name.
fn listed(app: &App, side: state::Side) -> Vec<String> {
    let name = |r: &RowData| r.path.file_name().map(|n| n.to_string_lossy().into_owned());
    app.state.col(side).rows.iter().filter_map(name).collect()
}

/// A column under `=h` lists what its harpoon holds. `:project` outside a
/// repository gives both columns another list, and the one without the keyboard
/// went on drawing the entries of the list it no longer has.
#[test]
fn a_harpoon_filtered_column_follows_its_list_without_the_keyboard() {
    use crate::state::Harpoon;
    use state::Side;
    let tmp = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(tmp.path()).unwrap();
    crate::state::with_state_root(&root.join("state"), || {
        let (dir, home, other) = (root.join("work"), root.join("home"), root.join("other"));
        for d in [&dir, &home, &other] {
            std::fs::create_dir(d).unwrap();
        }
        for (project, name) in [(&home, "one.txt"), (&other, "two.txt")] {
            std::fs::write(dir.join(name), "").unwrap();
            let mut list = Harpoon::load(project);
            let _ = list.change(|l| l.append(dir.join(name))).unwrap();
        }
        let mut app = App::test_app(dir.clone());
        app.state.refresh_listing();
        app.open_second_commander_at(&dir);
        app.state.active_project_mut().home = Some(home);
        app.reconcile_harpoon();
        app.state.col_mut(Side::Left).temp_filter = Some("h".into());
        app.state.rebuild_rows_for(Side::Left);
        assert_eq!(app.focused_side(), Side::Right, "premise");
        assert_eq!(listed(&app, Side::Left), ["one.txt"], "premise");
        let others = listed(&app, Side::Right);

        app.dispatch_command(&format!("project {}", other.display()));
        app.reconcile_harpoon();

        assert_eq!(app.state.active_project().home, Some(other), "premise");
        assert_eq!(listed(&app, Side::Left), ["two.txt"]);
        assert_eq!(listed(&app, Side::Right), others);
    });
}

/// The inventory is everyone's, so a column showing it lists what a yank or a
/// removal in the other column left there.
#[test]
fn an_inventory_column_follows_the_inventory_without_the_keyboard() {
    use crate::app::inventory_ops::{InventoryOp, YankSource, run_inventory_op};
    use state::Side;
    let tmp = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(tmp.path()).unwrap();
    crate::state::with_state_root(&root.join("state"), || {
        let dir = root.join("work");
        std::fs::create_dir(&dir).unwrap();
        std::fs::write(dir.join("one.txt"), "").unwrap();
        let mut app = App::test_app(dir.clone());
        app.state.col_mut(Side::Left).view = View::Inventory;
        app.state.rebuild_rows_for(Side::Left);
        app.open_second_commander_at(&dir);
        assert_eq!(app.focused_side(), Side::Right, "premise");
        assert!(listed(&app, Side::Left).is_empty(), "premise");

        app.file_inventory_outcome(run_inventory_op(InventoryOp::Yank {
            sources: vec![YankSource::plain(dir.join("one.txt"))],
        }));
        app.apply_inventory_outcomes();
        assert_eq!(listed(&app, Side::Left), ["one.txt"]);
        assert_eq!(listed(&app, Side::Right), ["one.txt"]);

        app.file_inventory_outcome(run_inventory_op(InventoryOp::Clear));
        app.apply_inventory_outcomes();
        assert!(listed(&app, Side::Left).is_empty(), "the item is gone");
    });
}

/// A file in the inventory is marked as taken wherever it is listed: in the
/// column it was yanked from and in the other one, and in neither once it
/// has left the inventory.
#[test]
fn a_taken_file_is_marked_in_both_columns_listing_it() {
    use crate::app::inventory_ops::{InventoryOp, YankSource, run_inventory_op};
    let tmp = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(tmp.path()).unwrap();
    crate::state::with_state_root(&root.join("state"), || {
        let dir = root.join("work");
        std::fs::create_dir(&dir).unwrap();
        std::fs::write(dir.join("one.txt"), "").unwrap();
        let mut app = App::test_app(dir.clone());
        app.state.refresh_listing();
        app.open_second_commander_at(&dir);
        // The rows as drawn, column a's and column b's.
        let taken = |app: &mut App| {
            let mut terminal =
                ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 12)).unwrap();
            terminal.draw(|f| app.render(f)).unwrap();
            let drawn = app.view.project();
            [&drawn.cached_rows, &drawn.right_cached_rows].map(|rows| {
                let row = rows.iter().find(|r| r.display == "one.txt");
                row.expect("both columns list the file").taken
            })
        };
        assert_eq!(taken(&mut app), [false, false], "premise");

        app.file_inventory_outcome(run_inventory_op(InventoryOp::Yank {
            sources: vec![YankSource::plain(dir.join("one.txt"))],
        }));
        app.apply_inventory_outcomes();
        assert_eq!(taken(&mut app), [true, true], "yanked");

        app.file_inventory_outcome(run_inventory_op(InventoryOp::Clear));
        app.apply_inventory_outcomes();
        assert_eq!(taken(&mut app), [false, false], "dropped");
    });
}

/// The status bar's count of hidden entries, 0 without one.
pub(super) fn hidden_shown(app: &mut App) -> usize {
    let buf = super::clicks::drawn(app);
    let bar: String = (0..buf.area.width).map(|x| buf[(x, 0)].symbol()).collect();
    let Some((_, count)) = bar.split_once("hidden:") else {
        return 0;
    };
    let digits: String = count.chars().take_while(char::is_ascii_digit).collect();
    digits.parse().unwrap()
}

/// The row of a deleted tracked file is no entry of the directory, so it takes
/// none off the count of those hidden, whichever column is asked (#2651).
#[test]
fn deleted_files_take_nothing_off_the_hidden_count() {
    use crate::ui::list_view::{GitChange, GitFileStatus};
    use state::Side;
    let tmp = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(tmp.path()).unwrap();
    crate::state::with_state_root(&root.join("state"), || {
        let dir = root.join("work");
        std::fs::create_dir(&dir).unwrap();
        for name in [".one", ".two", ".three", "kept.txt"] {
            std::fs::write(dir.join(name), "").unwrap();
        }
        let mut app = App::test_app(dir.clone());
        app.view.term_size = (160, 24);
        app.state.refresh_listing();
        app.open_second_commander_at(&dir);
        for side in [Side::Left, Side::Right] {
            let project = app.state.active_project_mut();
            project.vsplit.as_mut().expect("two columns").focus = side;
            assert_eq!(app.focused_side(), side, "premise");
            for deleted in 0..=4 {
                app.state.col_mut(side).git.files = (0..deleted)
                    .map(|i| {
                        let status = GitFileStatus::unstaged(GitChange::Deleted);
                        (format!("gone{i}.txt"), status)
                    })
                    .collect();
                app.state.rebuild_rows_for(side);
                assert_eq!(listed(&app, side).len(), 1 + deleted, "premise");
                assert_eq!(hidden_shown(&mut app), 3, "{side:?}, {deleted} deleted");
            }
            // A filter hides the file that is there, and the rows left are of
            // files that aren't.
            app.state.col_mut(side).temp_filter = Some("gone*".into());
            app.state.rebuild_rows_for(side);
            assert_eq!(hidden_shown(&mut app), 4, "{side:?}, filtered");
        }
    });
}
