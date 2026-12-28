//! A `!` capture or a background task whose jar ends spyc's lease (#1431), as
//! a spyc stopped past its jars' deadline finds: taken back as a tab is, its
//! program still running, what it prints after shown, and never reported as
//! ended. The lapse is made by cutting the host's connection, as the jar
//! does.

use super::jar_start::{built_jar, eventually, jar_app, short_dir};
use super::*;

/// Land a capture's or task's host as the loop's drain does, through
/// [`crate::patience`].
fn land(app: &mut App) {
    let mut patience = crate::patience::Patience::new("the host to land");
    while !app
        .runtime
        .capture_starts
        .wait(std::time::Duration::from_millis(50))
    {
        patience.tick(|| "no host has landed".to_string());
    }
    assert!(app.apply_capture_starts());
}

/// What the live capture has printed so far, drained as the loop drains it.
fn printed(app: &mut App) -> String {
    app.drain_pending_capture();
    app.runtime
        .pending_capture
        .as_ref()
        .map_or_default(|c| String::from_utf8_lossy(&c.buffer).into_owned())
}

/// What the first background task has printed so far, drained as the loop
/// drains it.
fn task_printed(app: &mut App) -> String {
    app.drain_background_tasks();
    app.runtime
        .background_tasks
        .tasks
        .first()
        .map_or_default(|t| String::from_utf8_lossy(&t.buffer).into_owned())
}

/// The program both tests run: a line, then a wait for a line before the
/// next, then a wait for another.
const PROGRAM: &str = "printf 'be''fore\\n'; read go; printf 'af''ter\\n'; read again";

/// A capture whose jar ended spyc's lease is taken back, still running.
#[test]
fn a_capture_whose_jar_ended_its_lease_is_taken_back() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        app.start_capture(PROGRAM, "x", "x");
        land(&mut app);
        eventually("its first line", || printed(&mut app).contains("before"));
        let capture = app.runtime.pending_capture.as_ref().expect("a capture");
        capture.host.sever_jar();
        eventually("the capture is taken back", || {
            app.drain_pending_capture();
            app.runtime
                .pending_capture
                .as_ref()
                .is_some_and(|c| c.jar_start.is_some() && !c.finished)
        });
        land(&mut app);
        let capture = app.runtime.pending_capture.as_mut().expect("still live");
        capture.host.write_all(b"go\n").unwrap();
        eventually("what it printed after", || {
            printed(&mut app).contains("after")
        });
        assert_eq!(
            printed(&mut app).matches("before").count(),
            1,
            "what it printed before is shown once"
        );
        if let Some(capture) = app.runtime.pending_capture.as_mut() {
            capture.host.shutdown(std::time::Duration::from_millis(500));
        }
    });
}

/// A background task whose jar ended spyc's lease is taken back, still
/// running.
#[test]
fn a_task_whose_jar_ended_its_lease_is_taken_back() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        app.start_capture(PROGRAM, "x", "x");
        land(&mut app);
        app.background_capture();
        eventually("its first line", || {
            task_printed(&mut app).contains("before")
        });
        app.runtime.background_tasks.tasks[0].host.sever_jar();
        eventually("the task is taken back", || {
            app.drain_background_tasks();
            let task = &app.runtime.background_tasks.tasks[0];
            task.jar_start.is_some()
                && matches!(task.status, crate::app::tasks::TaskStatus::Running)
        });
        land(&mut app);
        app.runtime.background_tasks.tasks[0]
            .host
            .write_all(b"go\n")
            .unwrap();
        eventually("what it printed after", || {
            task_printed(&mut app).contains("after")
        });
        assert_eq!(
            task_printed(&mut app).matches("before").count(),
            1,
            "what it printed before is shown once"
        );
        app.runtime.background_tasks.tasks[0]
            .host
            .shutdown(std::time::Duration::from_millis(500));
    });
}

/// A task shown paused whose pause was lost with its jar's connection reads as
/// running once it is taken back.
#[test]
fn a_task_whose_pause_was_lost_with_its_lease_reads_as_running() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        app.start_capture(PROGRAM, "x", "x");
        land(&mut app);
        app.background_capture();
        eventually("its first line", || {
            task_printed(&mut app).contains("before")
        });
        let task = &mut app.runtime.background_tasks.tasks[0];
        task.paused = true;
        task.host.lapse_jar();
        eventually("the task is taken back", || {
            app.drain_background_tasks();
            app.runtime.background_tasks.tasks[0].jar_start.is_some()
        });
        land(&mut app);
        eventually("a look at the program", || {
            app.settle_stopped_programs();
            let host = &app.runtime.background_tasks.tasks[0].host;
            !host.awaits_its_jars_word()
        });
        let task = &mut app.runtime.background_tasks.tasks[0];
        assert!(!task.paused, "shown paused as its program runs");
        task.host.shutdown(std::time::Duration::from_millis(500));
    });
}
