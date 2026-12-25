//! The looks at a repository's own files (`app::git_look`), through the loop's
//! own steps.

use std::path::{Path, PathBuf};

use ratatui::backend::CrosstermBackend;
use ratatui::layout::Rect;
use ratatui::{Terminal, TerminalOptions, Viewport};

use super::*;
use crate::git::test_support::run_git;
use crate::ui::list_view::{GitChange, GitFileStatus};

/// Drain what landed and start what that asks for, as a pass of the loop does.
/// Not all it settles: that moves the process cwd, which is every test's.
fn tick(app: &mut App, ctx: &mut RunCtx) {
    let mut terminal = Terminal::with_options(
        CrosstermBackend::new(crate::term_out::TermOut::default()),
        TerminalOptions {
            viewport: Viewport::Fixed(Rect::new(0, 0, 100, 32)),
        },
    )
    .unwrap();
    let fg = crate::app::ForegroundExec {
        park: std::sync::Arc::default(),
        acked: std::sync::Arc::default(),
        reader_done: std::sync::Arc::default(),
        reader: std::thread::current(),
    };
    app.drain_landed_work(ctx, &mut terminal, &fg);
    app.flush_git_requests();
}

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

/// The loop takes what a look found with what else has landed: the branch and
/// the context file agents read then follow.
#[test]
fn a_pass_of_the_loop_takes_what_a_look_found() {
    in_a_repository(|app, ctx, root| {
        switch(root, "other");
        app.state.poll_git_state();
        app.start_git_looks();
        app.runtime.git_looks.wait_for_one();
        app.view.project_mut().context_dirty = false;
        tick(app, ctx);
        assert_eq!(branch(app), Some("other"));
        assert!(app.view.project().context_dirty);
    });
}

/// A change heard under the gitdir while a look is out may be one it missed:
/// another look follows it, and doesn't wait for the poll.
#[test]
fn a_git_event_during_a_look_has_another_follow() {
    in_a_repository(|app, ctx, root| {
        app.state.poll_git_state();
        let held = app.state.git_looks.take().remove(0);
        let head = notify::Event::new(notify::EventKind::Any).add_path(root.join(".git/HEAD"));
        ctx.fs_pending.push(head);
        app.ingest_fs_and_maybe_refresh(std::time::Instant::now(), ctx);
        let mut looks = 0;
        held.make(|_| looks += 1, |_| {});
        assert_eq!(looks, 1);
    });
}

/// A deleted file's row goes with its mark, when a look has the column shown
/// afresh.
#[test]
fn a_look_that_changes_the_marks_rebuilds_the_rows() {
    in_a_repository(|app, ctx, root| {
        let gone = GitFileStatus {
            unstaged: Some(GitChange::Deleted),
            ..GitFileStatus::clean()
        };
        let info = app.state.cur().git.info.clone();
        let files = std::iter::once(("gone.txt".to_owned(), gone)).collect();
        app.state.cur_mut().git.set(info, files);
        app.state.rebuild_rows();
        let shown = |app: &App| app.state.cur().rows.iter().any(|r| r.deleted);
        assert!(shown(app), "premise");
        switch(root, "other");
        app.state.poll_git_state();
        app.start_git_looks();
        app.runtime.git_looks.wait_for_one();
        tick(app, ctx);
        assert!(!shown(app));
    });
}
