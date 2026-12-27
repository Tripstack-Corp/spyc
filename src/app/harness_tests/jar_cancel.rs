//! #2579: `^C` and `^\` in a `!` command's viewer, and `^C` in a background
//! task's, while its jar is still starting cancel it: its command never runs,
//! also when the jar answers later, and nothing waits for it. While its jar
//! is being taken back its program runs already: `^C` reaches it once it is
//! back, `^\` ends it at once, and it is never left running with nobody to
//! end it.

use super::jar_start::{built_jar, eventually, gated_jar, jar_app, short_dir};
use super::*;
use crate::app::TaskStatus;
use crate::pane::jar::{Lost, place::HOLD};
use crate::pane::pty_host::ProgramEnd;
use std::path::Path;

fn ctrl(app: &mut App, c: char) {
    app.handle_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL))
        .unwrap();
}

/// Wait for the start under way to land, and land it as the loop does.
fn land(app: &mut App) {
    let mut patience = crate::patience::Patience::new("the start to land");
    while !(app.runtime.capture_starts).wait(std::time::Duration::from_millis(50)) {
        patience.tick(|| "it hasn't landed".to_string());
    }
    assert!(app.apply_capture_starts());
}

/// A capture that would make `ran` in `dir`, its jar held before it runs
/// until `go` is there.
fn starting(dir: &Path) -> App {
    let mut app = jar_app(dir, gated_jar(dir), HOLD);
    let ran = dir.join("ran");
    app.start_capture(&format!("touch '{}'", ran.display()), "x", "x");
    eventually("the jar began", || dir.join("began").exists());
    app
}

/// The start cancelled in `app` lands having run nothing, its jar answering
/// now if `answers`, else never.
fn runs_nothing(app: &mut App, dir: &Path, answers: bool) {
    if answers {
        std::fs::write(dir.join("go"), "").unwrap();
    }
    land(app);
    assert_eq!(app.runtime.capture_starts.awaited(), 0, "a quit waits");
    assert!(app.runtime.pending_capture.is_none(), "it came back");
    assert!(!dir.join("ran").exists(), "the cancelled command ran");
}

/// How the first task ended, if it has.
fn task_end(app: &App) -> Option<ProgramEnd> {
    match &app.runtime.background_tasks.tasks[0].status {
        TaskStatus::Exited(end) => Some(end.clone()),
        _ => None,
    }
}

fn title(app: &App) -> String {
    let pager = app.view.project().pager.as_ref();
    pager.expect("the viewer stays open").title.clone()
}

#[test]
fn a_capture_cancelled_while_its_jar_starts_never_runs() {
    for (key, answers) in [('c', true), ('c', false), ('\\', true), ('\\', false)] {
        let dir = short_dir();
        crate::state::with_state_root(dir.path(), || {
            let mut app = starting(dir.path());
            ctrl(&mut app, key);
            assert!(
                app.runtime.pending_capture.is_none(),
                "^{key} left the starting capture as it was: {}",
                title(&app)
            );
            assert!(title(&app).contains("interrupted"), "{}", title(&app));
            runs_nothing(&mut app, dir.path(), answers);
        });
    }
}

#[test]
fn a_task_cancelled_while_its_jar_starts_never_runs() {
    for answers in [true, false] {
        let dir = short_dir();
        crate::state::with_state_root(dir.path(), || {
            let mut app = starting(dir.path());
            app.background_capture();
            let id = app.runtime.background_tasks.tasks[0].id;
            app.open_task_viewer(Some(id));
            ctrl(&mut app, 'c');
            let cancelled = Some(ProgramEnd::Lost(Lost::Unstarted));
            assert_eq!(task_end(&app), cancelled, "^C left the starting task");
            runs_nothing(&mut app, dir.path(), answers);
            app.drain_background_tasks();
            assert_eq!(task_end(&app), cancelled);
        });
    }
}

/// A capture whose program is a `cat` that has answered a line.
fn running(dir: &Path) -> App {
    let mut app = jar_app(dir, built_jar(), HOLD);
    app.start_capture("exec cat", "x", "x");
    land(&mut app);
    let capture = app.runtime.pending_capture.as_mut().unwrap();
    capture.host.write_all(b"up\r").unwrap();
    // Once from the terminal's echo, once from `cat`.
    eventually("the program answers", || {
        app.drain_pending_capture();
        let capture = app.runtime.pending_capture.as_ref();
        let said = String::from_utf8_lossy(&capture.unwrap().buffer).into_owned();
        said.matches("up").count() == 2
    });
    app
}

/// [`running`], its program, whose pid is returned, being taken back from its
/// jar.
fn being_taken_back(dir: &Path) -> (App, u32) {
    let mut app = running(dir);
    let capture = app.runtime.pending_capture.as_ref().unwrap();
    let program = capture.host.process_id().expect("premise: it runs");
    capture.host.sever_jar();
    eventually("its take-back starts", || {
        app.drain_pending_capture();
        let capture = app.runtime.pending_capture.as_ref();
        capture.expect("it runs on").jar_start.is_some()
    });
    (app, program)
}

/// `^C` while a capture's program is being taken back reaches it once it is
/// back, as it reaches one that never left.
#[test]
fn an_interrupt_while_a_capture_is_taken_back_reaches_its_program() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let (mut app, _) = being_taken_back(dir.path());
        ctrl(&mut app, 'c');
        assert!(
            app.runtime.pending_capture.is_some(),
            "^C forgot a program that runs"
        );
        land(&mut app);
        eventually("the program's end is read", || {
            app.drain_pending_capture();
            app.runtime.pending_capture.is_none()
        });
        assert!(title(&app).contains("signal 2"), "{}", title(&app));
    });
}

/// `^\` while it is taken back lets the capture go at once, and its program
/// ends as the take-back lands, after a `^C` too.
#[test]
fn a_kill_while_a_capture_is_taken_back_ends_its_program() {
    for keys in [&['\\'][..], &['c', '\\'][..]] {
        let dir = short_dir();
        crate::state::with_state_root(dir.path(), || {
            let (mut app, program) = being_taken_back(dir.path());
            for key in keys {
                ctrl(&mut app, *key);
            }
            assert!(app.runtime.pending_capture.is_none(), "^\\ waits");
            assert!(title(&app).contains("interrupted"), "{}", title(&app));
            land(&mut app);
            eventually("the program ends", || !crate::running::runs(program));
        });
    }
}

#[test]
fn an_interrupt_while_a_task_is_taken_back_reaches_its_program() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = running(dir.path());
        app.background_capture();
        app.runtime.background_tasks.tasks[0].host.sever_jar();
        eventually("its take-back starts", || {
            app.drain_background_tasks();
            app.runtime.background_tasks.tasks[0].jar_start.is_some()
        });
        let id = app.runtime.background_tasks.tasks[0].id;
        let said = app.interrupt_task(Some(id));
        assert!(said.is_ok(), "{said:?}");
        land(&mut app);
        eventually("the program's end is read", || {
            app.drain_background_tasks();
            task_end(&app) == Some(ProgramEnd::Signal(2))
        });
    });
}

/// `^\\` as the capture's jar has ended its lease, before spyc saw it: its
/// program ends there all the same.
#[test]
fn a_capture_killed_as_its_lease_ends_ends_its_program() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = running(dir.path());
        let host = &app.runtime.pending_capture.as_ref().unwrap().host;
        let pid = i32::try_from(host.process_id().unwrap()).unwrap();
        host.lapse_jar();
        ctrl(&mut app, '\\');
        assert!(app.closes().wait().is_empty(), "it wasn't seen to end");
        assert!(!crate::running::runs(pid), "its program runs on");
    });
}
