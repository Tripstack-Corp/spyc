//! The looks at a repository's own files (`app::git_look`), through the loop's
//! own steps.

use std::path::{Path, PathBuf};

use super::claude_home::tick;
use super::*;
use crate::app::state::Side;
use crate::git::test_support::run_git;

/// spyc in a repository on `main`, its markers read, with a git worker to ask,
/// and the loop's state.
fn in_a_repository(test: impl FnOnce(&mut App, &mut RunCtx, &Path)) {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let root = repository(tmp.path(), "r");
        let mut app = App::test_app(root.clone());
        app.state.chdir(&root).unwrap();
        app.wire_git_worker();
        let (walks, _asked) = std::sync::mpsc::channel();
        app.runtime.git_worker.requests = Some(walks);
        test(&mut app, &mut RunCtx::for_test(), &root);
    });
}

/// A repository at `name` in `tmp`, one file committed on `main`.
fn repository(tmp: &Path, name: &str) -> PathBuf {
    let root = std::fs::canonicalize(tmp).unwrap().join(name);
    std::fs::create_dir(&root).unwrap();
    std::fs::write(root.join("a.txt"), "one\n").unwrap();
    run_git(&root, &["init", "-q", "--initial-branch=main"]);
    run_git(&root, &["add", "."]);
    run_git(&root, &["commit", "-q", "-m", "c1"]);
    root
}

/// Switch to a new branch `name`, past the file times' granularity.
fn switch(root: &Path, name: &str) {
    std::thread::sleep(std::time::Duration::from_millis(50));
    run_git(root, &["checkout", "-q", "-b", name]);
}

fn branch(app: &App) -> Option<&str> {
    app.state.cur().git.info.as_deref()
}

/// With no thread to be had, as at the user's limit on processes, a look isn't
/// made and spyc goes on: a later poll asks for it again.
#[test]
fn a_look_with_no_thread_to_be_had_is_left_to_a_later_poll() {
    in_a_repository(|app, ctx, root| {
        switch(root, "other");
        app.state.poll_git_state();
        crate::app::landing::tests::with_no_threads(|| app.start_git_looks());
        tick(app, ctx);
        assert_eq!(branch(app), Some("main"));

        app.state.poll_git_state();
        crate::patience::until("the branch", std::time::Duration::from_millis(5), || {
            tick(app, ctx);
            branch(app) == Some("other")
        });
    });
}
