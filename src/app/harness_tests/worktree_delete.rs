//! #2687: `W d` names the worktree it removes, asked from any folder of it, and
//! leaves the column in the repository's main checkout.

use super::*;
use crate::git::test_support::run_git;
use std::path::{Path, PathBuf};

/// A repository `repo` with a commit, and its worktree `repo.worktrees/feat/x`
/// with a folder `sub`: `(repo, worktree)`.
fn repository(root: &Path) -> (PathBuf, PathBuf) {
    let repo = root.join("repo");
    std::fs::create_dir_all(repo.join("sub")).unwrap();
    std::fs::write(repo.join("sub/f.txt"), "v1\n").unwrap();
    run_git(&repo, &["init", "-q", "--initial-branch=main"]);
    run_git(&repo, &["add", "."]);
    run_git(&repo, &["commit", "-q", "-m", "v1"]);
    let tree = root.join("repo.worktrees/feat/x");
    let at = tree.display().to_string();
    run_git(&repo, &["worktree", "add", "-q", "-b", "feat/x", &at]);
    (repo, tree)
}

fn with_root(test: impl FnOnce(&Path)) {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        test(&std::fs::canonicalize(tmp.path()).unwrap());
    });
}

/// An app whose column lists `dir`, its git looked at.
fn app_in(dir: &Path) -> App {
    let mut app = App::test_app(dir.to_path_buf());
    app.state.chdir(dir).unwrap();
    assert!(app.state.cur().git.info.is_some(), "premise: in git");
    app
}

fn question(app: &App) -> String {
    match &app.state.mode {
        Mode::Prompting(p) => p.prefix.clone(),
        Mode::Normal => panic!("no question: {:?}", app.flash_text()),
    }
}

/// `W d`, then `y`: the worker is on its way.
fn ask_and_say_yes(app: &mut App) {
    let _ = app.apply(&Action::WorktreeDelete);
    for code in [KeyCode::Char('y'), KeyCode::Enter] {
        for effect in app
            .handle_key(KeyEvent::new(code, KeyModifiers::NONE))
            .unwrap()
        {
            if let Effect::Worktree(answer) = effect {
                app.spawn_worktree_answer(answer);
                return;
            }
        }
    }
    panic!("nothing asks for the removal");
}

fn land(app: &mut App) {
    let results = &mut app.runtime.worktree_results;
    assert!(
        results.wait(std::time::Duration::from_secs(60)),
        "no removal"
    );
    app.apply_worktree_outcomes();
    app.land_open_folders();
}

/// The worktree is named, not the folder of it the column is in, and it is the
/// worktree that goes.
#[test]
fn w_d_names_the_worktree_and_leaves_for_the_main_checkout() {
    for from in ["", "sub"] {
        with_root(|root| {
            let (repo, tree) = repository(root);
            let mut app = app_in(&tree.join(from).components().collect::<PathBuf>());
            let _ = app.apply(&Action::WorktreeDelete);
            let asked = format!("remove worktree {}? (y/N): ", tree.display());
            assert_eq!(question(&app), asked, "from {from:?}");
            app.state.mode = Mode::Normal;

            ask_and_say_yes(&mut app);
            land(&mut app);
            assert!(!tree.exists(), "{from:?}: {:?}", app.flash_text());
            assert_eq!(app.state.cur().listing.dir, repo, "from {from:?}");
            let said = app.flash_text().unwrap_or_default();
            assert!(said.starts_with("removed worktree"), "{said}");
        });
    }
}

/// Another column anywhere in the worktree keeps it, asked from its subfolder
/// too.
#[test]
fn a_column_elsewhere_in_the_worktree_keeps_it() {
    with_root(|root| {
        let (_, tree) = repository(root);
        let mut app = app_in(&tree.join("sub"));
        app.open_second_commander_at(&tree);
        app.state
            .active_project_mut()
            .vsplit
            .as_mut()
            .unwrap()
            .focus = state::Side::Left;
        let _ = app.apply(&Action::WorktreeDelete);
        let said = app.flash_text().unwrap_or_default();
        assert!(said.contains("move it out first"), "{said:?}");
        assert!(matches!(app.state.mode, Mode::Normal), "nothing is asked");
    });
}

/// The user who went elsewhere while the removal ran is left there.
#[test]
fn a_column_that_left_meanwhile_stays_where_it_is() {
    with_root(|root| {
        let (_, tree) = repository(root);
        let away = root.join("away");
        std::fs::create_dir(&away).unwrap();
        let mut app = app_in(&tree);
        ask_and_say_yes(&mut app);
        app.state.change_dir(&away, None, None, "chdir");
        land(&mut app);
        assert!(!tree.exists(), "{:?}", app.flash_text());
        assert_eq!(app.state.cur().listing.dir, away);
    });
}

/// A bare repository has no main checkout: the folder that held the worktree.
#[test]
fn with_no_main_checkout_the_folder_that_held_the_tree_is_listed() {
    with_root(|root| {
        let (repo, _) = repository(root);
        let bare = root.join("bare.git");
        let (from, to) = (repo.display().to_string(), bare.display().to_string());
        run_git(root, &["clone", "-q", "--bare", &from, &to]);
        let tree = root.join("trees/feat/y");
        let at = tree.display().to_string();
        run_git(&bare, &["worktree", "add", "-q", "-b", "feat/y", &at]);
        let mut app = app_in(&tree);
        ask_and_say_yes(&mut app);
        land(&mut app);
        assert!(!tree.exists(), "{:?}", app.flash_text());
        assert_eq!(app.state.cur().listing.dir, root.join("trees/feat"));
    });
}
