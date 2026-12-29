//! Which commits a removal keeps a tree for: those made there that nothing else
//! has, and none that came from a remote.

use super::worktree_marked::{both_refuse, commit};
use super::worktree_unread::{add_submodule, removed, w_d, with_tree};
use crate::git::test_support::{fresh_repo, run_git};
use std::path::{Path, PathBuf};

/// Both roads take a tree like the one `make` gives, and nothing is archived.
fn both_take(what: &str, make: impl Fn(&Path, &Path) -> PathBuf) {
    with_tree(|repo, tree| {
        let tree = make(repo, tree);
        let said = w_d(&tree);
        println!("{what}: W d: {said:?}");
        assert!(said.is_ok() && !tree.exists(), "{what}: W d: {said:?}");
    });
    with_tree(|repo, tree| {
        let tree = make(repo, tree);
        let said = removed(repo, &tree);
        println!("{what}: remove_worktree: {said:?}");
        let report = said.expect(what);
        assert!(report.archived == 0 && !tree.exists(), "{what}: {report:?}");
    });
}

/// A commit of `repo` that no branch has: its id.
fn beside_main(repo: &Path) -> String {
    let made = ["commit-tree", "HEAD^{tree}", "-p", "HEAD", "-m", "beside"];
    run_git(repo, &made).trim().to_string()
}

/// `tree` with the submodule `sub` at the tag `v1`, which no branch of its
/// remote has, as a release often is.
fn at_a_tag(repo: &Path, tree: &Path) -> PathBuf {
    run_git(repo, &["tag", "v1", &beside_main(repo)]);
    add_submodule(repo, tree, "");
    run_git(&tree.join("sub"), &["checkout", "-q", "v1"]);
    run_git(tree, &["commit", "-q", "-a", "-m", "at v1"]);
    tree.to_path_buf()
}

/// A worktree beside `tree` whose submodule was fetched with `how`, at a commit
/// its remote's branch has left behind.
fn fetched(repo: &Path, tree: &Path, how: &[&str]) -> PathBuf {
    for allowed in ["allowAnySHA1InWant", "allowFilter"] {
        run_git(repo, &["config", &format!("uploadpack.{allowed}"), "true"]);
    }
    let from = format!("file://{}", repo.display());
    let local = ["-c", "protocol.file.allow=always", "submodule", "--quiet"];
    run_git(tree, &[&local[..], &["add", &from, "sub"]].concat());
    run_git(tree, &["commit", "-q", "-m", "a submodule"]);
    let left = run_git(&tree.join("sub"), &["rev-parse", "HEAD"]);
    commit(repo, "later.txt");
    let other = crate::git::worktree::add(repo, "other", Some("feat")).unwrap();
    run_git(&other, &[&local[..], &["update", "--init"], how].concat());
    assert_eq!(run_git(&other.join("sub"), &["rev-parse", "HEAD"]), left);
    other
}

/// The remote has the tag, and git fetched it from there.
#[test]
fn a_submodule_at_a_tag_of_its_remote_keeps_no_tree() {
    both_take("at a tag", at_a_tag);
}

/// git fetches the commit alone, so no branch here leads to it.
#[test]
fn a_shallow_submodule_keeps_no_tree() {
    both_take("depth 1", |repo, tree| {
        fetched(repo, tree, &["--depth", "1"])
    });
}

/// One without its files' old versions has all its commits.
#[test]
fn a_partial_submodule_keeps_no_tree() {
    both_take("partial", |repo, tree| {
        fetched(repo, tree, &["--filter=blob:none"])
    });
}

/// A commit made in one that was fetched is still the only one, on no branch
/// and with `HEAD` moved on from it to a tag.
#[test]
fn a_commit_made_in_a_fetched_submodule_keeps_the_tree() {
    with_tree(|repo, tree| {
        let tree = fetched(repo, tree, &["--depth", "1"]);
        let id = commit(&tree.join("sub"), "work.txt");
        run_git(&tree, &["commit", "-q", "-a", "-m", "its commit"]);
        both_refuse(repo, &tree, &id[..7]);
    });
    with_tree(|repo, tree| {
        let tree = at_a_tag(repo, tree);
        let sub = tree.join("sub");
        run_git(&sub, &["checkout", "-q", "-b", "side", "main"]);
        let id = commit(&sub, "work.txt");
        run_git(&sub, &["checkout", "-q", "v1"]);
        both_refuse(repo, &tree, "submodule");
        // What the refusal tells the user to do.
        let push = format!("{id}:refs/heads/kept");
        run_git(&sub, &["push", "-q", "origin", &push]);
        w_d(&tree).expect_err("v1 may have been made here");
        let tags = "refs/tags/*:refs/remotes/origin/tags/*";
        run_git(&sub, &["fetch", "-q", "origin", tags]);
        w_d(&tree).expect("the remote has both");
    });
}

/// A stash is no move of `HEAD`, and a worktree of the submodule has its own.
#[test]
fn a_stash_or_a_worktree_of_a_fetched_submodule_keeps_the_tree() {
    with_tree(|repo, tree| {
        let sub = at_a_tag(repo, tree).join("sub");
        std::fs::write(sub.join("f.txt"), "work\n").unwrap();
        run_git(&sub, &["stash", "-q"]);
        both_refuse(repo, tree, "submodule");
    });
    with_tree(|repo, tree| {
        let sub = at_a_tag(repo, tree).join("sub");
        let beside = repo.with_file_name("beside");
        let at = beside.display().to_string();
        run_git(&sub, &["worktree", "add", "-q", "-b", "side", &at]);
        commit(&beside, "work.txt");
        both_refuse(repo, tree, "submodule");
    });
}

/// Changes that `git rebase --autostash` or `git merge --autostash` set aside
/// are in the worktree's part of the repository, and the tree looks clean.
#[test]
fn changes_set_aside_for_a_rebase_keep_the_tree() {
    with_tree(|repo, tree| {
        commit(tree, "one.txt");
        commit(tree, "two.txt");
        std::fs::write(tree.join("f.txt"), "work\n").unwrap();
        let stop = "sequence.editor=printf 'break\\n' >";
        let rebase = ["-c", stop, "rebase", "-q", "-i", "--autostash", "HEAD~1"];
        run_git(tree, &rebase);
        assert_eq!(run_git(tree, &["status", "--porcelain"]), "");
        both_refuse(repo, tree, "rebase");
        run_git(tree, &["rebase", "--abort"]);
        let back = std::fs::read_to_string(tree.join("f.txt")).unwrap();
        assert_eq!(back, "work\n", "what the refusal tells the user to do");
    });
    with_tree(|repo, tree| {
        commit(repo, "main.txt");
        commit(tree, "one.txt");
        std::fs::write(tree.join("f.txt"), "work\n").unwrap();
        let merge = ["merge", "-q", "--no-commit", "--autostash", "main"];
        run_git(tree, &merge);
        let why = removed(repo, tree).map(|report| format!("{report:?}"));
        println!("{why:?}");
        assert!(why.unwrap_err().contains("merge") && tree.exists());
    });
}

/// What only this tree's bisect, a note or another's log names isn't kept by it.
#[test]
fn a_name_that_holds_no_commit_isnt_taken_for_one() {
    let bisect: fn(&Path, &str) = |tree, id| {
        run_git(tree, &["update-ref", "refs/bisect/bad", id]);
    };
    let note: fn(&Path, &str) = |tree, id| {
        run_git(tree, &["notes", "add", "-m", "a note", id]);
    };
    let log: fn(&Path, &str) = |tree, id| {
        run_git(tree, &["update-ref", "--create-reflog", "refs/heads/x", id]);
        run_git(tree, &["update-ref", "refs/heads/x", "main"]);
    };
    for name in [bisect, note, log] {
        with_tree(|repo, tree| {
            run_git(tree, &["checkout", "-q", "--detach"]);
            let id = commit(tree, "work.txt");
            name(tree, &id);
            both_refuse(repo, tree, &id[..7]);
        });
    }
}

/// A bisect of commits that a branch has goes, and leaves the branch.
#[test]
fn a_bisect_under_way_keeps_no_tree() {
    both_take("bisect", |_, tree| {
        for name in ["one.txt", "two.txt", "three.txt"] {
            commit(tree, name);
        }
        run_git(tree, &["bisect", "start", "HEAD", "main"]);
        tree.to_path_buf()
    });
}

/// A commit that a remote's branch or a tag has.
#[test]
fn a_detached_checkout_of_a_named_commit_keeps_no_tree() {
    for name in ["refs/remotes/origin/feature", "refs/tags/v1"] {
        both_take(name, |repo, tree| {
            run_git(repo, &["update-ref", name, &beside_main(repo)]);
            run_git(tree, &["checkout", "-q", "--detach", name]);
            tree.to_path_buf()
        });
    }
}

/// How the main repository is kept changes neither answer.
#[test]
fn a_repository_of_another_kind_keeps_and_lets_go_alike() {
    // A shallow clone's `git worktree add` is as another's; so is one that
    // borrows its objects, a bare one, and one with settings by worktree.
    let kinds: [(&str, &[&str]); 4] = [
        ("shallow", &["--depth", "1"]),
        ("alternates", &["--shared"]),
        ("bare", &["--bare"]),
        ("worktreeConfig", &[]),
    ];
    for (kind, how) in kinds {
        for work in [false, true] {
            with_tree(|repo, _| {
                commit(repo, "later.txt");
                let from = match kind {
                    "shallow" => format!("file://{}", repo.display()),
                    _ => repo.display().to_string(),
                };
                let clone = repo.with_file_name("clone");
                let to = clone.display().to_string();
                let local = ["-c", "protocol.file.allow=always", "clone", "-q"];
                run_git(repo, &[&local[..], how, &[&from, &to]].concat());
                if kind == "worktreeConfig" {
                    run_git(&clone, &["config", "extensions.worktreeConfig", "true"]);
                }
                let tree = repo.with_file_name("tree");
                let at = tree.display().to_string();
                run_git(&clone, &["worktree", "add", "-q", "--detach", &at]);
                if kind == "worktreeConfig" {
                    let hide = ["config", "--worktree", "status.showUntrackedFiles", "no"];
                    run_git(&tree, &hide);
                }
                if work {
                    let id = commit(&tree, "work.txt");
                    both_refuse(&clone, &tree, &id[..7]);
                } else {
                    let said = w_d(&tree);
                    assert!(said.is_ok() && !tree.exists(), "{kind}: {said:?}");
                }
            });
        }
    }
}

/// A repository in the tree that was cloned and not worked in has nothing of
/// the user's.
#[test]
fn a_clone_in_the_tree_at_a_tag_keeps_no_tree() {
    both_take("a clone", |repo, tree| {
        let beside = repo.with_file_name("o");
        std::fs::create_dir(&beside).unwrap();
        let other = fresh_repo(&beside);
        commit(&other, "o.txt");
        run_git(&other, &["tag", "v1", &beside_main(&other)]);
        let from = other.display().to_string();
        run_git(tree, &["clone", "-q", &from, "inner"]);
        run_git(&tree.join("inner"), &["checkout", "-q", "v1"]);
        run_git(tree, &["add", "inner"]);
        run_git(tree, &["commit", "-q", "-m", "the inner one"]);
        tree.to_path_buf()
    });
}
