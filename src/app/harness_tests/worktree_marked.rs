//! What a removal could delete with nobody told: files that git is asked to
//! pass over and commits that nothing else holds. And what it must let go.

use super::worktree_unread::{add_submodule, has_branch, removed, w_d, with_tree};
use crate::git::test_support::{fresh_repo, run_git};
use crate::state::graveyard::Graveyard;
use std::path::Path;

/// `W d` refuses `tree`, and `remove_worktree` keeps `count` of its files in the
/// graveyard.
fn refused_then_archived(repo: &Path, tree: &Path, count: usize) {
    let why = w_d(tree).expect_err("W d");
    println!("{why}");
    assert!(tree.exists(), "{why}");
    let report = removed(repo, tree).expect("remove_worktree");
    assert_eq!(report.archived, count, "{report:?}");
    let label = report.label.expect("a label");
    let kept = Graveyard::load();
    assert!(kept.entries.iter().any(|e| e.filename == label));
}

/// Neither road removes `tree`, for a reason that has `named`.
pub(super) fn both_refuse(repo: &Path, tree: &Path, named: &str) {
    let strict = w_d(tree);
    let safe = removed(repo, tree).map(|report| format!("{report:?}"));
    println!("W d: {strict:?}\nremove_worktree: {safe:?}");
    for (road, said) in [("W d", strict), ("remove_worktree", safe)] {
        let why = said.expect_err(road);
        assert!(why.contains(named), "{road}: {why}");
    }
    assert!(tree.join("f.txt").exists(), "the tree is gone");
}

/// A commit in `dir` of a new file `name`: its id.
pub(super) fn commit(dir: &Path, name: &str) -> String {
    std::fs::write(dir.join(name), "work\n").unwrap();
    run_git(dir, &["add", "."]);
    run_git(dir, &["commit", "-q", "-m", name]);
    run_git(dir, &["rev-parse", "HEAD"]).trim().to_string()
}

/// `git add -N` leaves a file that is neither untracked nor staged.
#[test]
fn a_file_git_is_told_will_be_added_is_kept() {
    with_tree(|repo, tree| {
        std::fs::write(tree.join("work.txt"), "work\n").unwrap();
        run_git(tree, &["add", "-N", "work.txt"]);
        refused_then_archived(repo, tree, 1);
    });
}

/// The user marked it so that git doesn't show their own change to it.
#[test]
fn a_change_git_is_told_not_to_look_for_is_kept() {
    for mark in ["--assume-unchanged", "--skip-worktree"] {
        with_tree(|repo, tree| {
            run_git(tree, &["update-index", mark, "f.txt"]);
            std::fs::write(tree.join("f.txt"), "my own settings\n").unwrap();
            refused_then_archived(repo, tree, 1);
        });
    }
}

/// The mark alone is no work, nor is a file that a sparse checkout leaves out.
#[test]
fn a_marked_file_that_didnt_change_keeps_no_tree() {
    for mark in ["--assume-unchanged", "--skip-worktree"] {
        with_tree(|_, tree| {
            run_git(tree, &["update-index", mark, "f.txt"]);
            w_d(tree).expect(mark);
        });
    }
    with_tree(|_, tree| {
        run_git(tree, &["update-index", "--skip-worktree", "f.txt"]);
        std::fs::remove_file(tree.join("f.txt")).unwrap();
        w_d(tree).expect("left out");
    });
}

/// A name that isn't UTF-8, which a Mac's disk doesn't take, would be looked
/// for by another name, not found and deleted.
#[cfg(target_os = "linux")]
#[test]
fn a_file_whose_name_isnt_utf_8_keeps_the_tree() {
    use std::os::unix::ffi::OsStrExt;
    with_tree(|repo, tree| {
        let name = std::ffi::OsStr::from_bytes(b"caf\xe9.txt");
        std::fs::write(tree.join(name), "work\n").unwrap();
        w_d(tree).expect_err("W d");
        let why = removed(repo, tree).map(|report| format!("{report:?}"));
        assert!(why.unwrap_err().contains("UTF-8"));
        assert!(tree.join(name).exists());
    });
}

/// A repository set not to show untracked files has them still.
#[test]
fn untracked_files_a_setting_hides_are_kept() {
    with_tree(|repo, tree| {
        run_git(repo, &["config", "status.showUntrackedFiles", "no"]);
        std::fs::write(tree.join("work.txt"), "work\n").unwrap();
        refused_then_archived(repo, tree, 1);
    });
}

/// A new file beside tracked ones, in a folder that became a repository.
#[test]
fn a_new_file_in_a_folder_made_a_repository_is_kept() {
    with_tree(|repo, tree| {
        std::fs::create_dir(tree.join("part")).unwrap();
        commit(tree, "part/a.txt");
        run_git(&tree.join("part"), &["init", "-q"]);
        std::fs::write(tree.join("part/work.txt"), "work\n").unwrap();
        println!("{}", w_d(tree).expect_err("W d"));
        let report = removed(repo, tree).expect("remove_worktree");
        assert!(report.archived > 0, "{report:?}");
    });
}

/// A clone in the tree, added to it as git allows, holds its own history: at
/// the commit the tree names, it is still the only copy.
#[test]
fn a_repository_inside_the_tree_is_kept_with_its_history() {
    with_tree(|repo, tree| {
        let inner = tree.join("inner");
        std::fs::create_dir(&inner).unwrap();
        run_git(&inner, &["init", "-q", "--initial-branch=main"]);
        commit(&inner, "one.txt");
        run_git(tree, &["add", "inner"]);
        run_git(tree, &["commit", "-q", "-m", "the inner one"]);
        refused_then_archived(repo, tree, 1);
    });
}

/// A submodule with nothing in it that its remote lacks is no reason to stay.
#[test]
fn a_submodule_all_pushed_keeps_no_tree() {
    with_tree(|repo, tree| {
        add_submodule(repo, tree, "");
        let said = w_d(tree).expect("nothing is lost with it");
        assert!(!tree.exists(), "{said}");
    });
    with_tree(|repo, tree| {
        add_submodule(repo, tree, "");
        let report = removed(repo, tree).expect("nothing is lost with it");
        assert_eq!(report.archived, 0, "{report:?}");
    });
}

/// Its repository is in the worktree's part of the main one, so a commit, a
/// branch or a stash that its remote lacks goes with the tree.
#[test]
fn a_submodules_commits_nobody_else_has_keep_the_tree() {
    let on_head: fn(&Path) = |sub| {
        commit(sub, "work.txt");
    };
    let on_no_branch: fn(&Path) = |sub| {
        run_git(sub, &["checkout", "-q", "--detach"]);
        commit(sub, "work.txt");
    };
    let on_another_branch: fn(&Path) = |sub| {
        run_git(sub, &["checkout", "-q", "-b", "side"]);
        commit(sub, "work.txt");
        run_git(sub, &["checkout", "-q", "main"]);
    };
    let stashed: fn(&Path) = |sub| {
        std::fs::write(sub.join("f.txt"), "work\n").unwrap();
        run_git(sub, &["stash", "-q"]);
    };
    for work in [on_head, on_no_branch, on_another_branch, stashed] {
        with_tree(|repo, tree| {
            add_submodule(repo, tree, "");
            work(&tree.join("sub"));
            run_git(tree, &["add", "."]);
            run_git(tree, &["commit", "-q", "--allow-empty", "-m", "its commit"]);
            both_refuse(repo, tree, "submodule");
        });
    }
}

/// And so with a submodule of a submodule, whatever folder it is in.
#[test]
fn a_nested_submodules_commits_keep_the_tree() {
    with_tree(|repo, tree| {
        let beside = repo.with_file_name("o");
        std::fs::create_dir(&beside).unwrap();
        let outer = fresh_repo(&beside);
        commit(&outer, "o.txt");
        add_submodule(repo, &outer, "");
        let from = outer.display().to_string();
        let submodule = |args: &[&str]| {
            let local = ["-c", "protocol.file.allow=always", "submodule", "--quiet"];
            run_git(tree, &[&local[..], args].concat());
        };
        submodule(&["add", &from, "lib/outer"]);
        submodule(&["update", "--init", "--recursive"]);
        run_git(tree, &["commit", "-q", "-m", "a submodule"]);
        let inner = tree.join("lib/outer/sub");
        run_git(&inner, &["checkout", "-q", "-B", "side"]);
        commit(&inner, "work.txt");
        run_git(&inner, &["checkout", "-q", "--detach", "HEAD~1"]);
        assert_eq!(run_git(tree, &["status", "--porcelain"]), "");
        both_refuse(repo, tree, "submodule");
    });
}

/// One that was never fetched has nothing in it.
#[test]
fn a_submodule_never_checked_out_keeps_no_tree() {
    with_tree(|repo, tree| {
        add_submodule(repo, tree, "\tignore = all\n");
        run_git(repo, &["merge", "-q", "feat"]);
        let other = crate::git::worktree::add(repo, "other", Some("main")).unwrap();
        w_d(&other).expect("it is empty");
        assert!(!other.exists());
    });
}

/// `HEAD` on no branch is the only name of the commits made there.
#[test]
fn commits_on_no_branch_keep_the_tree() {
    with_tree(|repo, tree| {
        run_git(tree, &["checkout", "-q", "--detach"]);
        let id = commit(tree, "work.txt");
        both_refuse(repo, tree, &id[..7]);
        // A name anywhere keeps them.
        run_git(repo, &["tag", "kept", &id]);
        w_d(tree).expect("the tag has them");
    });
    with_tree(|repo, tree| {
        run_git(tree, &["checkout", "-q", "--detach", "main"]);
        commit(repo, "later.txt");
        w_d(tree).expect("main has it");
    });
}

/// The everyday removal asks for nothing, whatever was done to a tree that has
/// no work in it: ten times, five by each road.
#[test]
fn a_clean_merged_worktree_goes_ten_times() {
    let nothing: fn(&Path, &Path) = |_, _| {};
    let built: fn(&Path, &Path) = |_, tree| {
        std::fs::create_dir_all(tree.join("target/debug")).unwrap();
        std::fs::write(tree.join("target/debug/out"), "built\n").unwrap();
    };
    let touched: fn(&Path, &Path) = |_, tree| {
        std::fs::write(tree.join("f.txt"), "one\n").unwrap();
    };
    let empty_folder: fn(&Path, &Path) = |_, tree| {
        std::fs::create_dir(tree.join("empty")).unwrap();
    };
    let merged: fn(&Path, &Path) = |repo, tree| {
        commit(tree, "done.txt");
        run_git(repo, &["merge", "-q", "--no-ff", "-m", "in", "feat"]);
    };
    for made in [nothing, built, touched, empty_folder, merged] {
        with_tree(|repo, tree| {
            made(repo, tree);
            let said = w_d(tree).expect("W d");
            assert_eq!(said, format!("removed worktree: {}", tree.display()));
            assert!(!tree.exists() && has_branch(repo, "feat"));
            assert!(!repo.join(".git/worktrees/feat").exists());
        });
        with_tree(|repo, tree| {
            made(repo, tree);
            let report = removed(repo, tree).expect("remove_worktree");
            assert!(report.branch_deleted && report.archived == 0, "{report:?}");
            assert!(report.leftovers.is_empty() && !tree.exists());
            assert!(!has_branch(repo, "feat"));
        });
    }
}
