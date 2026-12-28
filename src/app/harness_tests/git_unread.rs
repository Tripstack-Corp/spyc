//! A git view of a repository that can't be read says why: which object, which
//! file, or that the index is at fault. It never calls the repository none, nor
//! every file in it new.

use super::*;
use crate::app::git_view_session::{DiffScope, GitViewKind};
use crate::git::test_support::{
    COMMIT_GONE, FILE_CLOSED, Harm, INDEX_DAMAGED, TREE_CUT, TREE_GONE, harmed_repo,
    opens_anything, run_git,
};

use std::path::Path;

const VIEWS: [&str; 6] = ["gd", "gD", "gu", "gm", "gb", "show"];

/// The view `key` opens for all of `repo`, or for its `f.txt`.
fn kind(key: &str, repo: &Path) -> GitViewKind {
    let repo_root = repo.to_path_buf();
    let diff = |scope| GitViewKind::Diff {
        repo_root: repo.to_path_buf(),
        paths: Vec::new(),
        scope,
    };
    match key {
        "gd" => diff(DiffScope::HeadToWorktree),
        "gD" => diff(DiffScope::Cached),
        "gu" => diff(DiffScope::IndexToWorktree),
        "gm" => GitViewKind::SinceBase {
            repo_root,
            paths: Vec::new(),
            base: None,
        },
        "gb" => GitViewKind::Blame {
            repo_root,
            path: "f.txt".into(),
        },
        "show" => GitViewKind::Show {
            repo_root,
            rev: "HEAD".into(),
        },
        _ => unreachable!("{key}"),
    }
}

/// What `key` shows of `repo`, or the error it flashes instead.
fn shown(repo: &Path, key: &str) -> Result<String, String> {
    let mut app = App::test_app(repo.to_path_buf());
    app.open_git_view(kind(key, repo), "a view".into());
    match app.land_git_view() {
        Some((_, text)) => Ok(text),
        None => Err(app.flash_text().unwrap_or_default().to_owned()),
    }
}

/// `test` with a repository `harm` was done to, and what a reason must name.
fn with_harm(harm: Harm, test: impl FnOnce(&Path, &str)) {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let (repo, named) = harmed_repo(tmp.path(), harm.1);
        test(&repo, &named);
    });
}

/// Each view but `reads` says what it couldn't read of a repository with `harm`.
fn says_why(harm: Harm, reads: &[&str]) {
    with_harm(harm, |repo, named| {
        let mut wrong = Vec::new();
        for key in VIEWS {
            let shown = shown(repo, key);
            println!("{}: {key}: {shown:?}", harm.0);
            let right = match &shown {
                Ok(_) => reads.contains(&key),
                Err(why) => !reads.contains(&key) && why.contains(named),
            };
            if !right {
                wrong.push(format!("{key}: {shown:?}"));
            }
        }
        assert!(wrong.is_empty(), "{}, {named}: {wrong:#?}", harm.0);
    });
}

#[test]
fn a_view_names_the_tree_that_is_gone() {
    says_why(TREE_GONE, &[]);
}

#[test]
fn a_view_names_the_tree_that_is_cut_short() {
    says_why(TREE_CUT, &[]);
}

#[test]
fn a_view_names_the_commit_that_is_gone() {
    says_why(COMMIT_GONE, &[]);
}

/// Blame and a commit read no index.
#[test]
fn a_view_says_the_index_is_damaged() {
    says_why(INDEX_DAMAGED, &["gb", "show"]);
}

/// `f.txt` staged with more in it, as `update-index --cacheinfo` takes it.
fn longer(repo: &Path) -> String {
    std::fs::write(repo.join("longer"), "a longer text\n").unwrap();
    let id = run_git(repo, &["hash-object", "-w", "longer"]);
    std::fs::remove_file(repo.join("longer")).unwrap();
    format!("100644,{},f.txt", id.trim())
}

#[test]
fn a_view_names_the_file_that_cant_be_opened() {
    with_harm(FILE_CLOSED, |repo, _| {
        if opens_anything(repo) {
            return;
        }
        for key in ["gd", "gu", "gm"] {
            let why = shown(repo, key).expect_err(key);
            println!("{key}: {why}");
            assert!(
                why.contains("f.txt") && why.contains("ermission denied"),
                "{key}: {why}"
            );
        }
    });
}

/// Another size tells git of the change without a look inside, so the rest is
/// shown, and the reason in the file's place.
#[test]
fn a_view_shows_the_rest_beside_a_file_that_cant_be_opened() {
    with_harm(FILE_CLOSED, |repo, _| {
        if opens_anything(repo) {
            return;
        }
        std::fs::write(repo.join("other.txt"), "beside it\n").unwrap();
        run_git(repo, &["update-index", "--cacheinfo", &longer(repo)]);
        for key in ["gd", "gu", "gm"] {
            let text = shown(repo, key).expect(key);
            println!("{key}: {text}");
            assert!(text.contains("beside it"), "{key}: {text}");
            assert!(text.contains("ermission denied"), "{key}: {text}");
        }
    });
}

/// A folder in no repository is named.
#[test]
fn a_view_of_no_repository_names_the_folder() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let plain = tmp.path().join("plain");
        std::fs::create_dir(&plain).unwrap();
        for key in VIEWS {
            let why = shown(&plain, key).expect_err(key);
            println!("{key}: {why}");
            assert!(why.contains("plain"), "{key}: {why}");
        }
    });
}

/// `gr` of a file whose index or tree can't be read doesn't call it untracked.
#[test]
fn a_file_isnt_called_untracked_when_git_cant_be_read() {
    for harm in [INDEX_DAMAGED, TREE_CUT] {
        with_harm(harm, |repo, named| {
            std::fs::remove_file(repo.join("f.txt")).unwrap();
            if harm.0 == TREE_CUT.0 {
                run_git(repo, &["update-index", "--force-remove", "f.txt"]);
            }
            let why = crate::git::restore::restore_to_worktree(repo, "f.txt").unwrap_err();
            println!("{}: {why}", harm.0);
            assert!(why.contains(named), "{why}");
        });
    }
}

/// Before the first commit everything is new, and that is no fault.
#[test]
fn before_the_first_commit_everything_is_new() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let repo = std::fs::canonicalize(tmp.path()).unwrap().join("repo");
        std::fs::create_dir(&repo).unwrap();
        run_git(&repo, &["init", "-q", "--initial-branch=main"]);
        std::fs::write(repo.join("f.txt"), "staged\n").unwrap();
        run_git(&repo, &["add", "."]);
        for key in ["gd", "gD"] {
            let text = shown(&repo, key).expect(key);
            assert!(text.contains("staged"), "{key}: {text}");
        }
        assert_eq!(
            shown(&repo, "gb").unwrap_err(),
            "git blame: not tracked at HEAD"
        );
    });
}

/// A commit whose parent is gone isn't shown as if it had made every file. One
/// at the edge of a shallow clone is, as git shows it.
#[test]
fn a_commit_whose_parent_is_gone_isnt_all_new() {
    with_harm(("nothing", |_| String::new()), |repo, _| {
        run_git(repo, &["commit", "-q", "-m", "two"]);
        let parent = run_git(repo, &["rev-parse", "HEAD~1"]).trim().to_owned();
        let head = run_git(repo, &["rev-parse", "HEAD"]);
        let (dir, file) = parent.split_at(2);
        std::fs::remove_file(repo.join(".git/objects").join(dir).join(file)).unwrap();
        let why = shown(repo, "show").unwrap_err();
        println!("{why}");
        assert!(why.contains(&parent), "{why}");

        std::fs::write(repo.join(".git/shallow"), head).unwrap();
        let text = shown(repo, "show").unwrap();
        assert!(text.contains("two"), "{text}");
    });
}

/// A commit whose file is gone from git's store shows the file with the reason
/// in its place, and doesn't leave it out.
#[test]
fn a_commit_shows_a_file_that_cant_be_read() {
    with_harm(("nothing", |_| String::new()), |repo, _| {
        std::fs::write(repo.join("other.txt"), "beside it\n").unwrap();
        run_git(repo, &["add", "other.txt"]);
        run_git(repo, &["commit", "-q", "-m", "two"]);
        let blob = run_git(repo, &["rev-parse", "HEAD:f.txt"]);
        let (dir, file) = blob.trim().split_at(2);
        std::fs::remove_file(repo.join(".git/objects").join(dir).join(file)).unwrap();
        let text = shown(repo, "show").unwrap();
        println!("{text}");
        assert!(text.contains("beside it"), "{text}");
        assert!(
            text.contains("f.txt") && text.contains(blob.trim()),
            "{text}"
        );
    });
}
