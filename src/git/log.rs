//! Recent-commit log — a thin gix rev-walk over HEAD, reusing the diff/show
//! view's [`CommitMeta`]. Backs the `git_log` MCP read tool.
//!
//! Pure facade, in-process gix: paths in, owned `Send` data out, no `App`
//! dependency — same contract as the rest of `src/git/`.

use std::path::Path;

use anyhow::Context;

use crate::git::discovery::{head_commit, open};
use crate::git::model::CommitMeta;

/// The most recent `limit` commits reachable from HEAD, newest first. Empty when
/// HEAD is unborn. A commit that isn't there is an error, as the history before
/// it would look like none; one whose author or message can't be made out is
/// left out.
pub fn recent(repo_root: &Path, limit: usize) -> anyhow::Result<Vec<CommitMeta>> {
    recent_of(&open(repo_root)?, limit)
}

/// [`recent`] of a repository already open.
pub fn recent_of(repo: &gix::Repository, limit: usize) -> anyhow::Result<Vec<CommitMeta>> {
    const WALKING: &str = "walking the history";
    let Some(head) = head_commit(repo)? else {
        return Ok(Vec::new());
    };
    let mut log = Vec::new();
    for info in repo.rev_walk([head.id]).all().context(WALKING)?.take(limit) {
        let id = info.context(WALKING)?.id;
        let commit = (repo.find_commit(id)).with_context(|| format!("reading commit {id}"))?;
        log.extend(crate::git::diff_model::commit_meta(&commit).ok());
    }
    Ok(log)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::test_support::run_git;

    fn init_repo() -> (tempfile::TempDir, std::path::PathBuf) {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("repo");
        std::fs::create_dir(&root).unwrap();
        run_git(&root, &["init", "-q", "--initial-branch=main"]);
        (tmp, root)
    }

    fn commit(root: &Path, file: &str, msg: &str) {
        std::fs::write(root.join(file), "x\n").unwrap();
        run_git(root, &["add", "."]);
        run_git(root, &["commit", "-q", "-m", msg]);
    }

    #[test]
    fn recent_returns_commits_newest_first() {
        let (_t, root) = init_repo();
        commit(&root, "a.txt", "first");
        commit(&root, "b.txt", "second");
        commit(&root, "c.txt", "third");

        let log = recent(&root, 10).expect("a log");
        assert_eq!(log.len(), 3);
        assert_eq!(log[0].subject, "third", "newest first");
        assert_eq!(log[2].subject, "first");
        assert_eq!(log[0].short_id.len(), 7, "short id is 7 hex chars");
        assert_eq!(log[0].author, "Ada", "test_support author");
    }

    #[test]
    fn recent_respects_the_limit() {
        let (_t, root) = init_repo();
        for i in 0..5 {
            commit(&root, &format!("f{i}.txt"), &format!("c{i}"));
        }
        let log = recent(&root, 2).expect("a log");
        assert_eq!(log.len(), 2, "capped at the limit");
    }

    #[test]
    fn recent_is_empty_before_the_first_commit_alone() {
        let (tmp, root) = init_repo();
        assert_eq!(recent(&root, 10).expect("a log").len(), 0);
        assert!(recent(tmp.path(), 10).is_err(), "a folder in no repository");
    }

    /// The history doesn't end where a commit is gone, but it does at the edge
    /// of a shallow clone.
    #[test]
    fn a_commit_gone_from_the_history_is_named() {
        let (_t, root) = init_repo();
        commit(&root, "a.txt", "first");
        let first = run_git(&root, &["rev-parse", "HEAD"]).trim().to_owned();
        commit(&root, "b.txt", "second");
        let second = run_git(&root, &["rev-parse", "HEAD"]);
        let (dir, file) = first.split_at(2);
        std::fs::remove_file(root.join(".git/objects").join(dir).join(file)).unwrap();

        let why = format!("{:#}", recent(&root, 10).expect_err("a commit is gone"));
        assert!(why.contains(&first), "{why}");
        std::fs::write(root.join(".git/shallow"), second).unwrap();
        assert_eq!(recent(&root, 10).expect("a log").len(), 1);
    }
}
