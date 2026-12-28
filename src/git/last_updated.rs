//! When a worktree was last updated: the newest modification time among its
//! files and directories that git doesn't ignore, and its own git dir's
//! `HEAD`, `index` and `logs/HEAD`.
//!
//! The files are the truth for work not yet committed: git's own records only
//! move on a commit, a checkout or an `add`. A directory's time moves when an
//! entry in it is created, renamed or deleted, which a deleted file leaves no
//! other trace of. Ignored paths (`target/`, caches) are skipped, so a build
//! is not an update. The git dir's files carry a commit or a checkout that
//! touched no tracked file.
//!
//! Only a look at every file tells it. The git dir's files alone are cheap, a
//! few to a tree ([`records_updated`]), and say when it was updated at the
//! earliest: an edit in place of a tracked file moves neither them nor any
//! directory. Asking git which files changed looks at each of them too, and
//! misses an edit since undone and a file deleted that was never added.

use std::path::Path;
use std::time::SystemTime;

/// When `worktree` was last updated, or `None` when it has no directory to
/// read (a worktree whose checkout was moved or deleted).
pub fn last_updated(worktree: &Path) -> Option<SystemTime> {
    let git_dir = gix::open(worktree).ok();
    let git_dir = git_dir.as_ref().map(gix::Repository::git_dir);
    last_updated_while(worktree, git_dir, || true)
}

/// [`last_updated`] for the worktree whose git dir is `git_dir`, asking
/// `go_on` at each file and directory: once it says no the walk ends there,
/// and what it returns tells nothing.
pub fn last_updated_while(
    worktree: &Path,
    git_dir: Option<&Path>,
    go_on: impl Fn() -> bool,
) -> Option<SystemTime> {
    if !worktree.is_dir() {
        return None;
    }
    let files = ignore::WalkBuilder::new(worktree)
        .hidden(false)
        .parents(false)
        .require_git(false)
        .filter_entry(|entry| entry.file_name() != ".git")
        .build()
        .take_while(|_| go_on())
        .filter_map(Result::ok)
        .filter_map(|entry| modified(entry.path()));
    files.chain(git_dir.and_then(records_updated)).max()
}

/// The newest time among what git writes in a worktree's git dir on a commit,
/// a checkout or an `add`: never later than [`last_updated`].
pub fn records_updated(git_dir: &Path) -> Option<SystemTime> {
    ["HEAD", "index", "logs/HEAD"]
        .into_iter()
        .filter_map(|name| modified(&git_dir.join(name)))
        .max()
}

/// `path`'s own modification time, not its symlink target's.
fn modified(path: &Path) -> Option<SystemTime> {
    std::fs::symlink_metadata(path)
        .and_then(|m| m.modified())
        .ok()
}

#[cfg(test)]
mod tests {
    use super::{last_updated, last_updated_while, records_updated};
    use std::path::Path;
    use std::time::{Duration, SystemTime};

    fn set_mtime(path: &Path, at: SystemTime) {
        std::fs::File::options()
            .write(true)
            .open(path)
            .or_else(|_| std::fs::File::open(path))
            .unwrap()
            .set_modified(at)
            .unwrap();
    }

    fn ago(secs: u64) -> SystemTime {
        SystemTime::now() - Duration::from_secs(secs)
    }

    /// A tree whose every file and directory, `.git` included, is `secs` old.
    fn aged_tree(secs: u64) -> tempfile::TempDir {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        std::fs::create_dir_all(root.join(".git")).unwrap();
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::create_dir_all(root.join("target")).unwrap();
        std::fs::write(root.join(".gitignore"), "target/\n").unwrap();
        std::fs::write(root.join("src/lib.rs"), "").unwrap();
        std::fs::write(root.join("target/out"), "").unwrap();
        std::fs::write(root.join(".git/index"), "").unwrap();
        for path in [
            ".gitignore",
            "src/lib.rs",
            "target/out",
            ".git/index",
            "src",
            "target",
            ".git",
            ".",
        ] {
            set_mtime(&root.join(path), ago(secs));
        }
        tmp
    }

    fn age_of(root: &Path) -> u64 {
        SystemTime::now()
            .duration_since(last_updated(root).expect("a tree has a time"))
            .unwrap_or_default()
            .as_secs()
    }

    #[test]
    fn an_edited_file_dates_the_tree() {
        let tree = aged_tree(86_400);
        set_mtime(&tree.path().join("src/lib.rs"), ago(60));
        assert!(
            (59..=70).contains(&age_of(tree.path())),
            "{}",
            age_of(tree.path())
        );
    }

    #[test]
    fn a_deleted_file_dates_the_tree_through_its_directory() {
        let tree = aged_tree(86_400);
        std::fs::remove_file(tree.path().join("src/lib.rs")).unwrap();
        assert!(age_of(tree.path()) < 10);
    }

    #[test]
    fn ignored_build_output_does_not_date_the_tree() {
        let tree = aged_tree(86_400);
        std::fs::write(tree.path().join("target/out"), "rebuilt").unwrap();
        set_mtime(&tree.path().join("target"), SystemTime::now());
        assert!(age_of(tree.path()) >= 86_400);
    }

    #[test]
    fn a_tree_with_no_directory_has_no_time() {
        let tmp = tempfile::tempdir().unwrap();
        assert_eq!(last_updated(&tmp.path().join("gone")), None);
    }

    #[test]
    fn a_walk_told_to_stop_ends_there() {
        let tree = aged_tree(60);
        let asked = std::cell::Cell::new(0);
        last_updated_while(tree.path(), None, || {
            asked.set(asked.get() + 1);
            asked.get() < 2
        });
        assert_eq!(asked.get(), 2, "it went on past the no");
    }

    /// Why the records alone can't date a tree: an edit in place moves none of
    /// them.
    #[test]
    fn an_edit_in_place_leaves_the_records_behind() {
        let tree = aged_tree(86_400);
        set_mtime(&tree.path().join("src/lib.rs"), ago(60));
        let records = records_updated(&tree.path().join(".git")).unwrap();
        assert!(records < last_updated(tree.path()).unwrap() - Duration::from_secs(86_000));
    }

    /// A commit touches no file in the tree, only the worktree's git dir.
    #[test]
    fn a_commit_dates_the_tree_through_its_git_dir() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().join("repo");
        let git = |args: &[&str]| crate::git::test_support::run_git(&repo, args);
        std::fs::create_dir_all(&repo).unwrap();
        git(&["init", "-q"]);
        std::fs::write(repo.join("f.txt"), "v1\n").unwrap();
        git(&["add", "f.txt"]);
        let old = ago(86_400);
        for path in [
            repo.join("f.txt"),
            repo.join(".git/index"),
            repo.join(".git/HEAD"),
            repo.clone(),
        ] {
            set_mtime(&path, old);
        }
        assert!(age_of(&repo) >= 86_400, "the tree starts a day old");
        git(&["commit", "-q", "-m", "c1"]);
        assert!(age_of(&repo) < 10);
    }
}
