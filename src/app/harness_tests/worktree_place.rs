//! Which folder a removal takes for a worktree, and which part of the
//! repository for its own.

use super::worktree_unread::{add_submodule, has_branch, removed, w_d, with_tree};
use crate::git::test_support::{fresh_repo, run_git};
use crate::git::worktree;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

/// A worktree of `repo` that names it by a relative path, as git can be set to.
fn relative(repo: &Path) -> PathBuf {
    let tree = repo.with_file_name("near");
    let at = tree.display().to_string();
    let add = [
        "worktree",
        "add",
        "-q",
        "--relative-paths",
        "-b",
        "near",
        &at,
    ];
    run_git(repo, &add);
    let named = std::fs::read_to_string(tree.join(".git")).unwrap();
    assert!(named.starts_with("gitdir: ../"), "{named}");
    tree
}

/// Neither road removes `tree`: what each says.
fn refused(repo: &Path, tree: &Path) -> [String; 2] {
    let safe = removed(repo, tree).map(|report| format!("{report:?}"));
    let said = [w_d(tree), safe];
    println!("{said:?}");
    said.map(|said| said.expect_err("refused"))
}

/// The path is from the worktree, not from where spyc stands: the claim is
/// found, and the repository forgets the tree.
#[test]
fn a_worktree_with_a_relative_path_is_found() {
    with_tree(|repo, _| {
        let tree = relative(repo);
        run_git(repo, &["worktree", "lock", "--reason", "mine", "near"]);
        for why in refused(repo, &tree) {
            assert!(why.contains("mine"), "{why}");
        }
        assert!(tree.join("f.txt").exists());
        run_git(repo, &["worktree", "unlock", "near"]);
        w_d(&tree).expect("released");
        assert!(!tree.exists() && !repo.join(".git/worktrees/near").exists());
    });
}

/// A removal cut short is found by the same kind of path.
#[test]
fn a_relative_worktree_without_its_git_file_is_finished() {
    with_tree(|repo, _| {
        let tree = relative(repo);
        std::fs::remove_file(tree.join(".git")).unwrap();
        std::fs::write(tree.join("work.txt"), "work\n").unwrap();
        let report = removed(repo, &tree).expect("finished");
        assert!(report.resumed && report.archived == 1, "{report:?}");
        assert!(!repo.join(".git/worktrees/near").exists());
    });
}

/// A copy of a worktree names the first one's part of the repository, which
/// isn't the copy's to delete.
#[test]
fn a_copy_of_a_worktree_takes_nothing_from_the_first() {
    with_tree(|repo, tree| {
        let copy = tree.with_file_name("copy");
        crate::fs::ops::copy_tree(tree, &copy).unwrap();
        for why in refused(repo, &copy) {
            assert!(why.contains(&tree.display().to_string()), "{why}");
        }
        assert_eq!(run_git(tree, &["status", "--porcelain"]), "");
        assert!(has_branch(repo, "feat"));
    });
}

/// One that was moved by hand has nobody else to take from.
#[test]
fn a_worktree_moved_by_hand_goes() {
    with_tree(|repo, tree| {
        let moved = tree.with_file_name("moved");
        std::fs::rename(tree, &moved).unwrap();
        w_d(&moved).expect("it is the only one");
        assert!(!moved.exists() && !repo.join(".git/worktrees/feat").exists());
    });
}

/// A submodule has a `.git` file too, and names its whole repository.
#[test]
fn a_submodule_is_no_worktree() {
    with_tree(|repo, _| {
        add_submodule(repo, repo, "");
        let sub = repo.join("sub");
        let whole = repo.join(".git/modules/sub");
        for named in ["../.git/modules/sub".into(), whole.display().to_string()] {
            std::fs::write(sub.join(".git"), format!("gitdir: {named}\n")).unwrap();
            refused(repo, &sub);
            assert!(sub.join("f.txt").exists() && whole.join("HEAD").exists());
        }
    });
}

/// What is put back is what git had there, so that a refusal leaves a worktree
/// that git and spyc take for one.
#[test]
fn a_git_file_put_back_is_gits_own() {
    with_tree(|repo, tree| {
        let own = std::fs::read(tree.join(".git")).unwrap();
        std::fs::remove_file(tree.join(".git")).unwrap();
        std::fs::write(repo.join(".git/worktrees/feat/locked"), "mine").unwrap();
        let why = removed(repo, tree).map(|r| format!("{r:?}")).unwrap_err();
        assert!(why.contains("mine"), "{why}");
        assert_eq!(std::fs::read(tree.join(".git")).unwrap(), own);
        assert_eq!(run_git(tree, &["status", "--porcelain"]), "");
    });
}

/// A link in its place isn't written through.
#[test]
fn a_git_file_isnt_put_back_through_a_link() {
    with_tree(|repo, tree| {
        let far = repo.with_file_name("far.txt");
        std::fs::remove_file(tree.join(".git")).unwrap();
        std::os::unix::fs::symlink(&far, tree.join(".git")).unwrap();
        println!("{:?}", removed(repo, tree));
        assert!(!far.exists(), "a file was made elsewhere");
    });
}

/// Two at once: the tree goes, and its work is archived by one of them.
#[test]
fn two_removals_at_once_lose_nothing() {
    for _ in 0..10 {
        with_tree(|repo, tree| {
            std::fs::write(tree.join("work.txt"), "work\n").unwrap();
            let one = || crate::state::on_this_root(|| removed(repo, tree));
            let both = std::thread::scope(|s| {
                let (a, b) = (s.spawn(one()), s.spawn(one()));
                [a, b].map(|t| t.join().unwrap())
            });
            println!("{both:?}");
            let kept: usize = both.iter().flatten().map(|r| r.archived).sum();
            assert!(kept >= 1, "the work is gone: {both:?}");
            assert!(!tree.exists(), "{both:?}");
            assert!(!repo.join(".git/worktrees/feat").exists(), "{both:?}");
        });
    }
}

/// A view of a commit names a submodule, a mode and a folder that became a
/// file, and fails at none.
#[test]
fn a_commit_shows_what_isnt_a_plain_file() {
    let tmp = tempfile::tempdir().unwrap();
    let repo = fresh_repo(tmp.path());
    let write = |path: &str| {
        let path = repo.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, "one\n").unwrap();
    };
    let shown = |what: &str| {
        run_git(&repo, &["add", "-A"]);
        run_git(&repo, &["commit", "-q", "-m", what]);
        let model = crate::git::diff_model::show_model(&repo, "HEAD").expect(what);
        let text = format!("{:?}", model.1);
        println!("{what}: {text}");
        assert!(!text.contains("Error("), "{what}: {text}");
        text
    };
    write("a/one.txt");
    write("run.sh");
    shown("files");
    let runs = std::fs::Permissions::from_mode(0o755);
    std::fs::set_permissions(repo.join("run.sh"), runs).unwrap();
    assert!(shown("a mode").contains("run.sh"));
    std::fs::remove_dir_all(repo.join("a")).unwrap();
    std::fs::write(repo.join("a"), "a file\n").unwrap();
    assert!(shown("a folder made a file").contains("a/one.txt"));
    std::fs::remove_file(repo.join("a")).unwrap();
    write("a/two.txt");
    assert!(shown("a file made a folder").contains("a/two.txt"));
    let inner = repo.join("inner");
    std::fs::create_dir(&inner).unwrap();
    run_git(&inner, &["init", "-q"]);
    for what in ["a submodule", "a submodule moved on"] {
        run_git(&inner, &["commit", "-q", "--allow-empty", "-m", what]);
        assert!(shown(what).contains("inner"));
    }
}
