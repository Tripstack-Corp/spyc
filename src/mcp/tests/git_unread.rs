//! The git tools over a repository that can't be read whole: the reply is an
//! error that names what couldn't be, never a list or a patch with less in it.

use serde_json::json;

use super::git_below_top::call;
use super::git_diff_base::context_beside;
use crate::git::test_support::{
    COMMIT_GONE, FILE_CLOSED, Harm, INDEX_DAMAGED, TREE_CUT, TREE_GONE, harmed_repo,
    opens_anything, run_git,
};

/// Each call but `reads` says what it couldn't read of a repository with `harm`.
fn says_why(harm: Harm, reads: &[&str]) {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let top = std::fs::canonicalize(tmp.path()).unwrap();
        let (repo, named) = harmed_repo(&top, harm.1);
        if harm.0 == FILE_CLOSED.0 && opens_anything(&repo) {
            return;
        }
        let ctx_path = context_beside(&top);
        let root = repo.display().to_string();
        let calls = [
            ("status", "git_status", json!({"root": root})),
            ("log", "git_log", json!({"root": root})),
            ("diff", "git_diff", json!({"root": root})),
            ("cached", "git_diff", json!({"root": root, "cached": true})),
            (
                "unstaged",
                "git_diff",
                json!({"root": root, "unstaged": true}),
            ),
            ("base", "git_diff", json!({"root": root, "base": "main"})),
        ];
        let mut wrong = Vec::new();
        for (what, tool, args) in calls {
            let said = call(&ctx_path, tool, &args);
            println!("{}: {what}: {said:?}", harm.0);
            let right = match &said {
                Ok(_) => reads.contains(&what),
                Err(why) => !reads.contains(&what) && why.contains(&named),
            };
            if !right {
                wrong.push(format!("{what}: {said:?}"));
            }
        }
        assert!(wrong.is_empty(), "{}, {named}: {wrong:#?}", harm.0);
    });
}

/// The log reads the commits alone.
#[test]
fn a_reply_names_the_tree_that_is_gone() {
    says_why(TREE_GONE, &["log"]);
}

#[test]
fn a_reply_names_the_tree_that_is_cut_short() {
    says_why(TREE_CUT, &["log"]);
}

#[test]
fn a_reply_names_the_commit_that_is_gone() {
    says_why(COMMIT_GONE, &[]);
}

#[test]
fn a_reply_says_the_index_is_damaged() {
    says_why(INDEX_DAMAGED, &["log"]);
}

/// The history doesn't end where a commit is gone.
#[test]
fn a_log_names_the_commit_that_is_gone_from_it() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let top = std::fs::canonicalize(tmp.path()).unwrap();
        let (repo, _) = harmed_repo(&top, |_| String::new());
        run_git(&repo, &["commit", "-q", "-m", "two"]);
        let first = run_git(&repo, &["rev-parse", "HEAD~1"]);
        let (dir, file) = first.trim().split_at(2);
        std::fs::remove_file(repo.join(".git/objects").join(dir).join(file)).unwrap();
        let args = json!({"root": repo.display().to_string()});
        let why = call(&context_beside(&top), "git_log", &args).expect_err("a commit is gone");
        println!("{why}");
        assert!(why.contains(first.trim()), "{why}");
    });
}

/// What is staged is read from git's own store.
#[test]
fn a_reply_names_the_file_that_cant_be_opened() {
    says_why(FILE_CLOSED, &["log", "cached"]);
}
