//! Repository discovery via gix: resolve the real git directory (following
//! a linked worktree's `.git` *file* to its per-worktree gitdir) and read
//! the current branch for the status-bar display. Replaces the hand-rolled
//! pure-fs `sysinfo::resolve_gitdir` / `read_head_branch` — gix handles
//! detached HEAD, packed refs, submodule/worktree gitlinks and bare repos
//! more robustly.
//!
//! HOT-PATH NOTE: opening a gix `Repository` parses config and sets up the
//! object/ref stores, so it is heavier than a single file read. Callers keep
//! the open off the per-event path: `gitdir` runs only at chdir-into-a-*new*-
//! repo (`RepoPlace::read`, which a chdir inside one repo never reaches), and
//! `head_branch`'s caller (`read_head_branch`, for a folder's read and for
//! `AppState::compute_git_info_fast`) memoizes the result by `HEAD`'s mtime —
//! so although `refresh_listing` *calls* it on every fs-event, the gix open
//! only fires when `HEAD` is actually rewritten (checkout / branch-switch).
//! Neither runs
//! on the 1 Hz idle mtime poll, which stats the cached `current_gitdir`
//! directly. The cheap ancestor-walk that finds the repo *root*
//! (`find_repo_root`) stays pure-fs and runs every chdir.

use std::path::{Path, PathBuf};

use anyhow::Context;

/// The repository at `root` for something the user asked of it, or why it can't
/// be opened, with its name. gix asks for the process's own directory at each
/// open and fails without one, wherever `root` is, so that is told apart.
pub fn open(root: &Path) -> anyhow::Result<gix::Repository> {
    gix::open(root).with_context(|| {
        let lost = match std::env::current_dir() {
            Ok(_) => "",
            Err(_) => " with spyc's own working directory gone",
        };
        format!("opening the git repository at {}{lost}", root.display())
    })
}

/// The commit `HEAD` is at; `None` before the first one. A `HEAD` that is there
/// and can't be read is an error.
pub fn head_commit(repo: &gix::Repository) -> anyhow::Result<Option<gix::Commit<'_>>> {
    let head = repo.head().context("reading HEAD")?;
    if head.is_unborn() {
        return Ok(None);
    }
    let at = head.id().map_or_default(|id| format!(" {id}"));
    let commit = (repo.head_commit()).with_context(|| format!("reading HEAD's commit{at}"))?;
    Ok(Some(commit))
}

/// The tree of [`head_commit`]; `None` before the first one.
pub fn head_tree(repo: &gix::Repository) -> anyhow::Result<Option<gix::Tree<'_>>> {
    head_commit(repo)?
        .map(|commit| tree_of(&commit).context("reading HEAD"))
        .transpose()
}

/// The tree of `commit`, both named where it can't be read.
pub fn tree_of<'repo>(commit: &gix::Commit<'repo>) -> anyhow::Result<gix::Tree<'repo>> {
    let id = (commit.tree_id()).with_context(|| format!("reading commit {}", commit.id))?;
    (commit.tree()).with_context(|| format!("reading the tree {id} of commit {}", commit.id))
}

/// Resolve the git directory for the repository whose working tree is
/// rooted at `repo_root` — for a normal repo `<root>/.git`, for a linked
/// worktree the per-worktree gitdir (`<main>/.git/worktrees/<name>`) where
/// `HEAD` and `index` live (those are what the mtime poll stats). `None`
/// if `repo_root` isn't a repository gix can open.
pub fn gitdir(repo_root: &Path) -> Option<PathBuf> {
    let repo = gix::open(repo_root).ok()?;
    Some(repo.git_dir().to_path_buf())
}

/// The folder the worktree `dir` is in starts at, links followed, or the
/// repository itself for a bare one. `None` where `dir` is in no repository,
/// and an error for one gix can't open.
pub fn top_of(dir: &Path) -> Result<Option<PathBuf>, String> {
    let dir = std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
    match gix::discover(&dir) {
        Ok(repo) => Ok(Some(
            repo.workdir().unwrap_or_else(|| repo.git_dir()).into(),
        )),
        Err(e) if dir.ancestors().any(|at| at.join(".git").exists()) => Err(format!(
            "the git repository {} is in: {}",
            dir.display(),
            crate::git::error_chain(&e)
        )),
        Err(_) => Ok(None),
    }
}

/// Whether the index or `HEAD` of the repository at `top` has a file at `path`
/// (by `top`, forward-slash) or under it. One that can't be read may.
pub fn is_tracked(top: &Path, path: &str) -> bool {
    gix::open(top).map_or(true, |repo| tracks(&repo, path))
}

/// [`is_tracked`], of an open repository.
pub fn tracks(repo: &gix::Repository, path: &str) -> bool {
    let in_index = repo
        .index_or_load_from_head_or_empty()
        .map_or(true, |index| {
            index.prefixed_entries(path.into()).is_some_and(|entries| {
                entries.iter().any(|entry| {
                    let rest = &entry.path(&index)[path.len()..];
                    rest.is_empty() || rest.starts_with(b"/")
                })
            })
        });
    let in_head = || {
        repo.head_tree()
            .is_ok_and(|tree| !matches!(tree.lookup_entry_by_path(path), Ok(None)))
    };
    in_index || in_head()
}

/// The git directory every worktree of the repository at `repo_root` shares,
/// links followed: the same path from each of them.
pub fn common_dir(repo_root: &Path) -> Option<PathBuf> {
    let repo = gix::open(repo_root).ok()?;
    std::fs::canonicalize(repo.common_dir()).ok()
}

/// Path of the repo's **shared** git config. A linked worktree's gitdir has
/// no `config` of its own — the real one lives in the common dir named by its
/// `commondir` file, and worktrees share it. Resolved from the gitdir alone so
/// the 1 Hz poll can stat it without opening the repo.
pub fn shared_config_path(gitdir: &Path) -> Option<PathBuf> {
    let own = gitdir.join("config");
    if own.is_file() {
        return Some(own);
    }
    let commondir = std::fs::read_to_string(gitdir.join("commondir")).ok()?;
    let common = gitdir.join(commondir.trim());
    Some(common.join("config"))
}

/// Whether `dir` is a git folder, whatever its name: a bare repository, a
/// `.git`, or a worktree's own part of one. A `HEAD` alone doesn't make one, as
/// a file may have that name.
pub fn is_git_folder(dir: &Path) -> bool {
    let there = |name: &str| dir.join(name).symlink_metadata();
    there("HEAD").is_ok_and(|meta| !meta.is_dir())
        && ["objects", "refs", "commondir"]
            .iter()
            .any(|name| there(name).is_ok())
}

/// Branch display string for the repo at `repo_root`: the short branch
/// name for an attached HEAD (`refs/heads/main` → `main`), or a 7-char
/// commit prefix for a detached HEAD (matching git's `--short` default and
/// the prior `read_head_branch` behaviour). `None` if not a repository or
/// HEAD can't be resolved.
pub fn head_branch(repo_root: &Path) -> Option<String> {
    let repo = gix::open(repo_root).ok()?;
    if let Some(name) = repo.head_name().ok()? {
        Some(name.shorten().to_string())
    } else {
        // Detached HEAD — short commit hash.
        let id = repo.head_id().ok()?;
        Some(id.to_hex_with_len(7).to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::test_support::run_git;

    fn init_repo() -> (tempfile::TempDir, PathBuf) {
        let tmp = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(tmp.path()).unwrap_or_else(|_| tmp.path().to_path_buf());
        run_git(&root, &["init", "-q", "--initial-branch=main"]);
        std::fs::write(root.join("f.txt"), "v1\n").unwrap();
        run_git(&root, &["add", "f.txt"]);
        run_git(&root, &["commit", "-q", "-m", "c1"]);
        (tmp, root)
    }

    #[test]
    fn gitdir_normal_repo_is_dot_git() {
        let (_tmp, root) = init_repo();
        assert_eq!(gitdir(&root).unwrap(), root.join(".git"));
    }

    #[test]
    fn gitdir_none_outside_repo() {
        let tmp = tempfile::tempdir().unwrap();
        assert!(gitdir(tmp.path()).is_none());
    }

    /// LOAD-BEARING: for a linked worktree, `gitdir` must return the
    /// *per-worktree* gitdir (`<main>/.git/worktrees/<name>`), NOT the shared
    /// common `.git`. The 1 Hz git poll + the fs-watch both stat this path's
    /// `index`/`HEAD`; a worktree commit moves the per-worktree `index` but not
    /// the common one, so if this collapsed to the common dir, column b's
    /// markers would freeze at open-time state and never refresh.
    #[test]
    fn gitdir_linked_worktree_is_per_worktree_not_common() {
        let (_tmp, root) = init_repo();
        let wt_parent = tempfile::tempdir().unwrap();
        let wt = std::fs::canonicalize(wt_parent.path())
            .unwrap_or_else(|_| wt_parent.path().to_path_buf())
            .join("wt");
        run_git(
            &root,
            &["worktree", "add", "-b", "feature", wt.to_str().unwrap()],
        );

        let common = gitdir(&root).expect("main gitdir"); // <root>/.git
        let per_wt = gitdir(&wt).expect("worktree gitdir");
        assert_ne!(
            per_wt, common,
            "a linked worktree's gitdir must differ from the common .git"
        );
        assert!(
            per_wt.components().any(|c| c.as_os_str() == "worktrees"),
            "expected a per-worktree gitdir under .git/worktrees, got {per_wt:?}"
        );
        assert!(
            per_wt.join("index").exists(),
            "the per-worktree gitdir should hold the worktree's own index at {per_wt:?}"
        );
    }

    #[test]
    fn head_branch_attached_is_branch_name() {
        let (_tmp, root) = init_repo();
        assert_eq!(head_branch(&root).as_deref(), Some("main"));
    }

    #[test]
    fn head_branch_detached_is_short_hash() {
        let (_tmp, root) = init_repo();
        // Detach onto the commit itself.
        run_git(&root, &["checkout", "-q", "--detach"]);
        let b = head_branch(&root).expect("detached head still resolves");
        assert_eq!(b.len(), 7, "expected 7-char short hash, got {b:?}");
        assert!(b.chars().all(|c| c.is_ascii_hexdigit()), "not hex: {b:?}");
    }

    // Linked-worktree gitdir resolution (gix following a worktree's `.git`
    // *file* to `<main>/.git/worktrees/<name>`) is gix's own well-tested
    // feature; a unit test for it here would need `git worktree add`, which
    // is non-idempotent and flaked under the suite's parallel-spawn load
    // (sibling tests `set_current_dir` + drop tempdirs, transiently
    // invalidating the process CWD). It's covered by the PR-3 smoke-test
    // (cd into a real worktree) instead.
}
