//! A worktree is removed when spyc has looked at all that would go with it, or
//! has kept it: `W d` refuses, `remove_worktree` keeps the work in the
//! graveyard or refuses. What it couldn't look at is named.

use crate::app::worktree_clean::{SafeRemoveReport, safe_remove_worktree};
use crate::app::worktree_ops::{WorktreeJob, run_worktree_job};
use crate::git::test_support::{fresh_repo, run_git};
use crate::git::worktree;
use crate::mcp_cmd::McpResponse;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

/// A repository with `f.txt` on `main`, `target/` ignored, and its worktree of
/// the branch `feat`.
pub(super) fn with_tree(test: impl FnOnce(&Path, &Path)) {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let repo = fresh_repo(&std::fs::canonicalize(tmp.path()).unwrap());
        std::fs::write(repo.join("f.txt"), "one\n").unwrap();
        std::fs::write(repo.join(".gitignore"), "target/\n").unwrap();
        run_git(&repo, &["add", "."]);
        run_git(&repo, &["commit", "-q", "-m", "one"]);
        let tree = worktree::add(&repo, "feat", None).expect("a worktree");
        test(&repo, &tree);
    });
}

/// `W d` of `tree`: what it says, or why it refused.
pub(super) fn w_d(tree: &Path) -> Result<String, String> {
    match run_worktree_job(WorktreeJob::RemoveClean(tree.to_path_buf())).response {
        McpResponse::Ok { message } => Ok(message),
        McpResponse::Error { message } => Err(message),
    }
}

/// `remove_worktree` of `tree`.
pub(super) fn removed(repo: &Path, tree: &Path) -> Result<SafeRemoveReport, String> {
    safe_remove_worktree(tree, Some(repo)).map_err(|e| e.to_string())
}

pub(super) fn has_branch(repo: &Path, name: &str) -> bool {
    run_git(repo, &["branch", "--list", name]).contains(name)
}

fn mode(path: &Path, mode: u32) {
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).expect("chmod");
}

/// A folder at `at` with a file in it, closed to this user.
fn closed_folder(at: &Path) {
    std::fs::create_dir_all(at).unwrap();
    std::fs::write(at.join("work.txt"), "work\n").unwrap();
    mode(at, 0o000);
}

/// Whether this process lists a folder closed to it, as root does.
fn lists_anything(folder: &Path) -> bool {
    std::fs::read_dir(folder).is_ok()
}

/// Both roads refuse `tree` for a reason that has `named`, and leave it and its
/// branch.
fn both_refuse(repo: &Path, tree: &Path, named: &str) {
    let safe = |tree| removed(repo, tree).map(|report| format!("{report:?}"));
    for (road, said) in [("W d", w_d(tree)), ("remove_worktree", safe(tree))] {
        println!("{road}: {said:?}");
        let why = said.expect_err(road);
        assert!(why.contains(named), "{road}: {why}");
        assert!(tree.join("f.txt").exists(), "{road}: the tree is gone");
        assert!(has_branch(repo, "feat"), "{road}: the branch is gone");
    }
}

/// gix leaves such a folder out of what it lists, with no error.
#[test]
fn a_folder_that_cant_be_listed_keeps_the_tree() {
    for at in ["notes", "deep/er/notes"] {
        with_tree(|repo, tree| {
            let folder = tree.join(at);
            closed_folder(&folder);
            if !lists_anything(&folder) {
                both_refuse(repo, tree, at);
            }
            mode(&folder, 0o755);
        });
    }
}

/// One that git ignores, as a container's `target/` can be, keeps no tree. What
/// couldn't be deleted is said to be left, and isn't put on a program.
#[test]
fn an_ignored_folder_that_cant_be_listed_is_left_and_said() {
    with_tree(|_, tree| {
        let folder = tree.join("target");
        closed_folder(&folder);
        if lists_anything(&folder) {
            return;
        }
        let said = w_d(tree).expect("git calls it clean");
        println!("{said}");
        assert!(!tree.exists(), "{said}");
        let beside = std::fs::read_dir(tree.parent().unwrap()).unwrap();
        let left: Vec<PathBuf> = beside.map(|e| e.unwrap().path()).collect();
        let [left] = left.as_slice() else {
            panic!("one folder is left: {left:?}");
        };
        mode(&left.join("target"), 0o755);
        assert!(said.contains(&left.display().to_string()), "{said}");
        assert!(!said.contains("a process was still writing"), "{said}");
        assert!(left.join("target/work.txt").exists());
    });
}

/// A repository git can't open has told nothing of the work in its worktrees.
#[test]
fn a_repository_that_cant_be_opened_keeps_the_tree() {
    with_tree(|repo, tree| {
        std::fs::write(tree.join("work.txt"), "work\n").unwrap();
        let config = repo.join(".git/config");
        let sound = std::fs::read(&config).unwrap();
        std::fs::write(&config, "[core\n").unwrap();
        let (strict, safe) = (w_d(tree), removed(repo, tree).map(|r| format!("{r:?}")));
        std::fs::write(&config, sound).unwrap();
        println!("{strict:?}\n{safe:?}");
        for why in [strict.unwrap_err(), safe.unwrap_err()] {
            assert!(why.contains(&tree.display().to_string()), "{why}");
        }
        assert!(tree.join("work.txt").exists());
        assert!(has_branch(repo, "feat"));
    });
}

/// Nor has one that was moved or deleted.
#[test]
fn a_tree_whose_repository_went_is_kept() {
    with_tree(|repo, tree| {
        std::fs::rename(repo, repo.with_extension("moved")).unwrap();
        let why = w_d(tree).unwrap_err();
        println!("{why}");
        assert!(why.contains(&tree.display().to_string()), "{why}");
        assert!(tree.join("f.txt").exists());
    });
}

/// A submodule `sub` in `tree`, committed there with `settings` in
/// `.gitmodules`.
pub(super) fn add_submodule(repo: &Path, tree: &Path, settings: &str) {
    let from = repo.display().to_string();
    let local = ["-c", "protocol.file.allow=always"];
    let add = ["submodule", "--quiet", "add", &from, "sub"];
    run_git(tree, &[&local[..], &add].concat());
    let modules = tree.join(".gitmodules");
    let had = std::fs::read_to_string(&modules).unwrap();
    std::fs::write(&modules, format!("{had}{settings}")).unwrap();
    run_git(tree, &["add", "."]);
    run_git(tree, &["commit", "-q", "-m", "a submodule"]);
}

/// A repository can have git pass over what changed in a submodule, which is no
/// leave to delete it.
#[test]
fn work_in_a_submodule_git_is_told_to_ignore_is_kept() {
    with_tree(|repo, tree| {
        add_submodule(repo, tree, "\tignore = all\n");
        std::fs::write(tree.join("sub/work.txt"), "work\n").unwrap();
        let why = w_d(tree).unwrap_err();
        println!("{why}");
        assert!(tree.join("sub/work.txt").exists());
        let report = removed(repo, tree).expect("it is kept in the graveyard");
        assert_eq!(report.archived, 1, "{report:?}");
    });
}

/// The folder closed to the user can be a submodule's too.
#[test]
fn a_closed_folder_in_a_submodule_keeps_the_tree() {
    with_tree(|repo, tree| {
        add_submodule(repo, tree, "");
        let folder = tree.join("sub/notes");
        closed_folder(&folder);
        if !lists_anything(&folder) {
            both_refuse(repo, tree, "sub");
        }
        mode(&folder, 0o755);
    });
}

/// The commits made in a worktree's submodule are in the worktree's part of the
/// repository, which goes with it: git refuses such a worktree, and so does
/// `W d`.
#[test]
fn w_d_keeps_a_tree_with_a_submodules_own_history() {
    with_tree(|repo, tree| {
        add_submodule(repo, tree, "");
        let why = w_d(tree).unwrap_err();
        println!("{why}");
        assert!(why.contains("submodule"), "{why}");
        assert!(tree.join("sub/f.txt").exists());
    });
}

/// A link that leads nowhere is work as another is.
#[test]
fn a_link_that_leads_nowhere_is_archived() {
    with_tree(|repo, tree| {
        std::os::unix::fs::symlink("not/yet", tree.join("link")).unwrap();
        w_d(tree).unwrap_err();
        let report = removed(repo, tree).expect("removed");
        assert_eq!(report.archived, 1, "{report:?}");
    });
}

/// git doesn't list a socket, and nothing is lost with one.
#[test]
fn a_socket_keeps_no_tree() {
    with_tree(|_, tree| {
        // Made at a short name, as a socket's path is limited.
        let short = tempfile::tempdir_in("/tmp").unwrap();
        let socket = short.path().join("s");
        let _listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
        if std::fs::rename(&socket, tree.join("s")).is_err() {
            return; // Another disk.
        }
        let said = w_d(tree).expect("it is clean");
        assert!(!tree.exists(), "{said}");
    });
}

/// A tag of the branch's name says nothing of the branch.
#[test]
fn a_branch_isnt_deleted_for_a_merged_tag_of_its_name() {
    with_tree(|repo, tree| {
        run_git(repo, &["tag", "feat"]);
        std::fs::write(tree.join("f.txt"), "two\n").unwrap();
        run_git(tree, &["commit", "-q", "-a", "-m", "two"]);
        let report = removed(repo, tree).expect("removed");
        assert!(!report.branch_deleted, "{report:?}");
        assert!(has_branch(repo, "feat"));
    });
}

/// A commit that can't be read isn't one the base has.
#[test]
fn a_branch_whose_commit_is_gone_isnt_called_merged() {
    with_tree(|repo, tree| {
        run_git(tree, &["commit", "-q", "--allow-empty", "-m", "two"]);
        let id = run_git(tree, &["rev-parse", "HEAD"]);
        let (dir, file) = id.trim().split_at(2);
        std::fs::remove_file(repo.join(".git/objects").join(dir).join(file)).unwrap();
        let status = crate::git::branch::branch_status(repo, "feat", "main");
        assert_eq!(status, None);
    });
}

/// A tree that lost its `.git` may still have work in it, whatever took that.
#[test]
fn work_in_a_tree_without_its_git_file_is_archived() {
    with_tree(|repo, tree| {
        std::fs::remove_file(tree.join(".git")).unwrap();
        std::fs::write(tree.join("f.txt"), "changed\n").unwrap();
        std::fs::write(tree.join("work.txt"), "work\n").unwrap();
        let report = removed(repo, tree).expect("finished");
        assert_eq!(report.archived, 2, "{report:?}");
        assert!(report.resumed && !tree.exists());
    });
}
