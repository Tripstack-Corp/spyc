//! A `!` capture's program runs in a jar, started off the loop
//! (`app::capture_starts`): the capture opens at once, its jar's host lands
//! in its place, its output streams in, and its jar ends once spyc reads its
//! exit. A capture with no usable jar says why and offers to run without
//! jars; one sent to the background while its jar starts gets its jar in its
//! task, and one closed meanwhile leaves nothing running.

use super::jar_start::{built_jar, eventually, gated_jar, jar_app, jar_says, offering, short_dir};
use super::*;

/// Land the capture's host as the loop's drain does, through
/// [`crate::patience`].
pub(super) fn land(app: &mut App) {
    let mut patience = crate::patience::Patience::new("the capture's host to land");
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

/// What the capture's pager shows, the capture drained as the loop drains
/// it: its live output, or all of it once finished.
fn shown(app: &mut App) -> String {
    app.drain_pending_capture();
    app.view.project().pager.as_ref().map_or_default(|view| {
        view.lines
            .iter()
            .map(|l| {
                l.spans
                    .iter()
                    .map(|s| s.content.as_ref())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    })
}

fn write_to_capture(app: &mut App, bytes: &[u8]) {
    let capture = app
        .runtime
        .pending_capture
        .as_mut()
        .expect("a live capture");
    capture.host.write_all(bytes).unwrap();
}

/// A capture runs in a jar, which knows it holds a capture, and ends once
/// spyc has read its program's exit.
#[test]
fn a_capture_runs_in_a_jar_that_ends_once_its_exit_is_read() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        app.start_capture("echo RESULT=42; read go", "x", "x");
        let capture = app.runtime.pending_capture.as_ref().expect("a capture");
        assert!(capture.jar_start.is_some(), "its jar starts on a worker");
        land(&mut app);
        let socket = app
            .runtime
            .pending_capture
            .as_ref()
            .unwrap()
            .host
            .jar_socket();
        let socket = socket.expect("the capture runs in a jar").to_path_buf();
        app.settle_jar_info();
        eventually("the jar holds a capture", || {
            jar_says(&socket, "is").as_deref() == Some("capture")
        });
        assert_eq!(
            jar_says(&socket, "exit_linger").as_deref(),
            Some("until read"),
            "the jar keeps the capture's exit until spyc reads it"
        );
        eventually("the output", || printed(&mut app).contains("RESULT=42"));
        write_to_capture(&mut app, b"go\r");
        eventually("the capture finished", || {
            app.drain_pending_capture();
            app.runtime.pending_capture.is_none()
        });
        eventually("its jar ended once its exit was read", || !socket.exists());
    });
}

/// No usable jar: the capture says why, and spyc offers to run without
/// jars.
#[test]
fn a_capture_with_no_usable_jar_says_why_and_offers_to_run_without() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let missing = dir.path().join("missing").join("spyc-jar");
        let mut app = jar_app(dir.path(), missing, crate::pane::jar::place::HOLD);
        let ran = dir.path().join("ran");
        app.start_capture(&format!("touch {}", ran.display()), "x", "x");
        land(&mut app);
        assert!(offering(&app), "spyc offers to run without jars");
        eventually("the capture says why", || {
            shown(&mut app).contains("installation")
        });
        assert!(!ran.exists(), "the program ran without a jar");
    });
}

/// A capture sent to the background while its jar starts gets its jar in
/// its task, its output there.
#[test]
fn a_capture_backgrounded_while_its_jar_starts_lands_in_its_task() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(
            dir.path(),
            gated_jar(dir.path()),
            crate::pane::jar::place::HOLD,
        );
        app.start_capture("echo RESULT=42; read go", "x", "x");
        eventually("the jar began", || dir.path().join("began").exists());
        app.background_capture();
        std::fs::write(dir.path().join("go"), "").unwrap();
        land(&mut app);
        let task = &app.runtime.background_tasks.tasks[0];
        assert!(task.host.jar_socket().is_some(), "the task has its jar");
        assert!(task.jar_start.is_none());
        eventually("the task's output", || {
            app.drain_background_tasks();
            String::from_utf8_lossy(&app.runtime.background_tasks.tasks[0].buffer)
                .contains("RESULT=42")
        });
        app.runtime.background_tasks.tasks[0]
            .host
            .shutdown(std::time::Duration::from_millis(500));
    });
}

/// A capture closed while its jar starts leaves nothing running: the host
/// that lands for it is ended, and its jar with it.
#[test]
fn a_capture_closed_while_its_jar_starts_leaves_nothing_running() {
    use crate::pane::jar::place::{SocketState, socket_state};
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(
            dir.path(),
            gated_jar(dir.path()),
            crate::pane::jar::place::HOLD,
        );
        app.start_capture("exec cat", "x", "x");
        eventually("the jar began", || dir.path().join("began").exists());
        app.runtime.pending_capture = None;
        std::fs::write(dir.path().join("go"), "").unwrap();
        land(&mut app);
        let sockets = dir.path().join("spyc").join("jars");
        eventually("no jar runs on", || {
            std::fs::read_dir(&sockets)
                .into_iter()
                .flatten()
                .flatten()
                .all(|e| socket_state(&e.path()) != SocketState::Live)
        });
    });
}

/// A capture closed while its jar has yet to answer takes its start with it:
/// the start gives up rather than wait on the jar, held here for good.
#[test]
fn a_capture_closed_before_its_jar_answers_takes_its_start_with_it() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(
            dir.path(),
            gated_jar(dir.path()),
            crate::pane::jar::place::HOLD,
        );
        app.start_capture("exec cat", "x", "x");
        eventually("the jar began", || dir.path().join("began").exists());
        app.runtime.pending_capture = None;
        land(&mut app);
        assert_eq!(app.runtime.capture_starts.awaited(), 0);
    });
}

/// A spyc whose session another took (`spyc/release`) leaves its background
/// task's program running as it ends: the task is the other spyc's now.
#[test]
fn a_released_spycs_teardown_leaves_its_task_running() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        app.start_capture("exec cat", "cat", "cat");
        land(&mut app);
        app.background_capture();
        let socket = (app.runtime.background_tasks.tasks[0].host.jar_socket())
            .expect("premise: the task runs in a jar")
            .to_path_buf();
        let answer = app.release_session(crate::mcp_cmd::ReleaseAnswer::written());
        assert!(
            matches!(answer, crate::mcp_cmd::McpResponse::Ok { .. }),
            "premise: the release was taken: {answer:?}"
        );
        app.run_teardown();
        eventually("the jar hears its owner go", || {
            jar_says(&socket, "owner").is_some_and(|o| o.starts_with("none"))
        });
        assert_eq!(
            jar_says(&socket, "exit"),
            None,
            "the teardown ended a task it had let go"
        );
        let pid = jar_says(&socket, "program_pid").and_then(|p| p.parse().ok());
        let pid = pid.and_then(rustix::process::Pid::from_raw).unwrap();
        let _ = rustix::process::kill_process_group(pid, rustix::process::Signal::KILL);
    });
}

/// A session saved while a capture runs in a jar records the capture and its
/// jar, so a restore after a crash can take it back.
#[test]
fn a_saved_session_records_a_running_capture_and_its_jar() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let before = app.session_fingerprint();
        app.start_capture("exec cat", "cat", "cat");
        land(&mut app);
        let socket = app
            .runtime
            .pending_capture
            .as_ref()
            .unwrap()
            .host
            .jar_socket();
        let socket = socket.unwrap().to_path_buf();
        assert_ne!(app.session_fingerprint(), before, "a save is due");
        let saved = app.build_manifest().tasks;
        assert_eq!(saved.len(), 1, "{saved:?}");
        assert_eq!(saved[0].jar_socket, socket);
        assert_eq!(saved[0].cmd_display, "cat");
        app.background_capture();
        let saved = app.build_manifest().tasks;
        assert_eq!(saved.len(), 1, "a task is recorded too: {saved:?}");
        app.runtime.background_tasks.tasks[0]
            .host
            .shutdown(std::time::Duration::from_millis(500));
    });
}

/// A restore takes back a saved capture's jar as a background task, the same
/// program, its output reaching the task, and starts nothing afresh.
#[test]
fn a_restore_takes_a_captures_jar_back_as_a_task() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut first = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let pid = dir.path().join("pid");
        first.start_capture(&format!("echo $$ >> {}; exec cat", pid.display()), "x", "x");
        land(&mut first);
        eventually("its program noted its pid", || {
            std::fs::read_to_string(&pid).is_ok_and(|p| p.ends_with('\n'))
        });
        let saved = first.build_manifest().tasks;
        // As a crash of spyc leaves it: the jar and its program run on.
        let capture = first.runtime.pending_capture.take().unwrap();
        capture.host.sever_jar();
        std::mem::forget(capture);

        let mut second = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        second.restore_tasks(&saved);
        assert_eq!(second.runtime.background_tasks.tasks.len(), 1);
        land(&mut second);
        let task = &mut second.runtime.background_tasks.tasks[0];
        assert_eq!(task.host.jar_socket(), Some(saved[0].jar_socket.as_path()));
        task.host.write_all(b"after the crash\r").unwrap();
        eventually("the task's output", || {
            second.drain_background_tasks();
            String::from_utf8_lossy(&second.runtime.background_tasks.tasks[0].buffer)
                .contains("after the crash")
        });
        let started = std::fs::read_to_string(&pid).unwrap();
        assert_eq!(started.lines().count(), 1, "started afresh: {started}");
        second.runtime.background_tasks.tasks[0]
            .host
            .shutdown(std::time::Duration::from_millis(500));
    });
}

/// A `$SHELL` for a capture, in `dir`, that runs its command as a job of its
/// own and reads no startup file, the machine's or the user's, which may ask
/// something and wait: zsh where it's installed, else bash. The tests that
/// need one say so when there's neither.
fn job_shell(dir: &std::path::Path) -> String {
    let found =
        |paths: [&'static str; 2]| paths.into_iter().find(|p| std::path::Path::new(p).exists());
    let (name, run) = found(["/bin/zsh", "/usr/bin/zsh"])
        .map(|zsh| ("zsh", format!("{zsh} -f")))
        .or_else(|| {
            found(["/bin/bash", "/usr/bin/bash"])
                .map(|bash| ("bash", format!("{bash} --norc --noprofile")))
        })
        .expect(
            "these tests need zsh or bash: an interactive shell that runs its command as a job",
        );
    // By its own name: spyc gives `-i` to a shell it knows.
    let shell = dir.join("shell").join(name);
    std::fs::create_dir(dir.join("shell")).unwrap();
    crate::fork_lock::write_program(&shell, format!("#!/bin/sh\nexec {run} \"$@\"\n")).unwrap();
    shell.to_str().unwrap().to_string()
}

/// A raw-mode program for [`job_shell`] to run in its own job, as a capture's
/// `$SHELL -i -c` runs a command: it prints its pid and process group. It
/// ignores a hangup, as `nohup` or a daemon would. Without `hold` it reads its
/// terminal, printing each byte, and says when an interrupt reaches it; with
/// `hold` it ignores an interrupt too and only waits, so its terminal going
/// ends nothing.
fn raw_job(dir: &std::path::Path, hold: bool) -> String {
    let script = dir.join(if hold { "held.py" } else { "raw.py" });
    let ignore_int = if hold {
        "signal.signal(signal.SIGINT, signal.SIG_IGN)\n"
    } else {
        ""
    };
    let body = if hold {
        "import time\nwhile True:\n    time.sleep(1)\n"
    } else {
        "try:\n    while True:\n        b = os.read(0, 1)\n        \
         sys.stdout.write('GOT%d\\r\\n' % b[0]); sys.stdout.flush()\n\
         except KeyboardInterrupt:\n    sys.stdout.write('INTERRUPTED\\r\\n'); sys.stdout.flush()\n"
    };
    std::fs::write(
        &script,
        format!(
            "import os, signal, sys, tty\n\
             signal.signal(signal.SIGHUP, signal.SIG_IGN)\n{ignore_int}\
             sys.stdout.write('JOB %d %d\\r\\n' % (os.getpid(), os.getpgrp()))\n\
             tty.setraw(0)\n\
             sys.stdout.write('RAW_READY\\r\\n'); sys.stdout.flush()\n{body}"
        ),
    )
    .unwrap();
    format!("python3 -I {}; echo AFTER", script.display())
}

/// The job's pid and group, as it printed them.
fn job_ids(app: &mut App) -> (u32, u32) {
    let out = printed(app);
    let ids: Vec<u32> = out
        .lines()
        .find_map(|l| l.trim().strip_prefix("JOB "))
        .map_or_default(|s| {
            s.split_whitespace()
                .filter_map(|n| n.parse().ok())
                .collect()
        });
    (ids[0], ids[1])
}

/// Carry `fx` out as the loop does.
fn run_capture_effects(app: &mut App, fx: Vec<Effect>) {
    use ratatui::backend::CrosstermBackend;
    use ratatui::layout::Rect;
    use ratatui::{Terminal, TerminalOptions, Viewport};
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
    app.run_effects(fx, &mut terminal, &fg);
}

/// Have the capture's shell find startup files that ask and wait, as
/// `compinit` does in Ubuntu's `/etc/zsh/zshrc` where others can write a
/// directory on its `fpath`.
fn plant_asking_startup_files(app: &mut App, dir: &std::path::Path) {
    let home = dir.join("home");
    std::fs::create_dir(&home).unwrap();
    for rc in [".zshrc", ".bashrc"] {
        std::fs::write(home.join(rc), "printf 'STARTUP_ASKS '; read -r answer\n").unwrap();
    }
    let env = &mut app.state.active_project_mut().env;
    for name in ["HOME", "ZDOTDIR"] {
        env.set(name, home.to_str().unwrap(), false);
    }
}

/// What the capture shows and how its shell and its job are, for a wait that
/// ends without them.
fn capture_state(app: &mut App) -> String {
    use crate::proc_group::{any_stopped, members};
    let shown = shown(app);
    let Some(capture) = app.runtime.pending_capture.as_ref() else {
        return format!("the capture has ended; it shows {shown:?}");
    };
    let group = |id: Option<u32>| id.map(|id| (id, any_stopped(id), members(id)));
    format!(
        "the capture shows {shown:?}; group, stopped, members: its shell's {:?}, the foreground's {:?}",
        group(capture.host.process_id()),
        group(capture.host.foreground_pgrp()),
    )
}

/// [`eventually`], whose hang guard says how the capture is.
fn eventually_in(app: &mut App, what: &str, mut done: impl FnMut(&mut App) -> bool) {
    let mut patience = crate::patience::Patience::new(what);
    while !done(app) {
        patience.tick(|| capture_state(app));
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

/// A capture of `hold`'s raw job, in a real jar, its job in the PTY's
/// foreground; its pid and group.
fn capture_of_a_raw_job(app: &mut App, dir: &std::path::Path, hold: bool) -> (u32, u32) {
    plant_asking_startup_files(app, dir);
    app.start_capture(&raw_job(dir, hold), "x", "x");
    land(app);
    eventually_in(app, "the job in raw mode", |app| {
        printed(app).contains("RAW_READY")
    });
    let (pid, group) = job_ids(app);
    eventually_in(app, "the jar reports the job in the foreground", |app| {
        app.drain_pending_capture();
        app.runtime
            .pending_capture
            .as_ref()
            .and_then(|c| c.host.foreground_pgrp())
            == Some(group)
    });
    let shell = app.runtime.pending_capture.as_ref().unwrap();
    assert_ne!(
        shell.host.process_id(),
        Some(group),
        "premise: the job has a group of its own"
    );
    (pid, group)
}

fn alive(pid: u32) -> bool {
    crate::running::runs(pid)
}

/// The test's own job, read from its own output: killed if the test fails
/// while it still runs, so it doesn't run on under the rest of the suite.
/// Never once the job has ended, when its pid may be anyone's.
struct EndIfOutlived(u32);

impl Drop for EndIfOutlived {
    fn drop(&mut self) {
        if std::thread::panicking() && alive(self.0) {
            let _ = rustix::process::kill_process(
                rustix::process::Pid::from_raw(i32::try_from(self.0).unwrap()).unwrap(),
                rustix::process::Signal::KILL,
            );
        }
    }
}

/// `^C` in a capture in a jar interrupts its command where the capture's
/// shell runs it as a job of its own, in raw mode, as a real `^C` does
/// (#1400): the byte is never read as data, which the job answers with
/// `GOT3`.
#[test]
fn ctrl_c_interrupts_a_raw_reader_its_shell_runs_as_a_job() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        crate::shell::with_test_shell(&job_shell(dir.path()), || {
            let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
            capture_of_a_raw_job(&mut app, dir.path(), false);
            let fx = app
                .handle_key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL))
                .unwrap();
            run_capture_effects(&mut app, fx);
            let mut seen = String::new();
            // The pager: the capture may finish between two looks, its output
            // leaving the live buffer.
            eventually_in(&mut app, "the job answers ^C", |app| {
                seen = shown(app);
                seen.contains("INTERRUPTED") || seen.contains("GOT3")
            });
            assert!(
                seen.contains("INTERRUPTED"),
                "^C was read as data: {seen:?}"
            );
        });
    });
}

/// `^\\` in a capture in a jar kills its command's job too, even one that
/// ignores a hangup and an interrupt (#1400): its shell's hangup alone would
/// leave such a job running.
#[test]
fn ctrl_backslash_kills_a_job_that_ignores_hangup() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        crate::shell::with_test_shell(&job_shell(dir.path()), || {
            let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
            let (pid, _) = capture_of_a_raw_job(&mut app, dir.path(), true);
            let fx = app
                .handle_key(KeyEvent::new(KeyCode::Char('\\'), KeyModifiers::CONTROL))
                .unwrap();
            run_capture_effects(&mut app, fx);
            let _job = EndIfOutlived(pid);
            let mut patience = crate::patience::Patience::new("the job to end at ^\\");
            while alive(pid) {
                patience.tick(|| format!("the job (pid {pid}) still runs"));
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
        });
    });
}

/// #1424: a `!` capture running in its jar when `^d` hands the session over
/// is let go with the tabs' and tasks' jars, so the spyc in the session's jar
/// takes it back as a background task. Ending this spyc doesn't end the
/// capture's program, which a host still linked would signal on its way out.
#[test]
fn a_capture_runs_on_in_its_jar_across_a_handover() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let started = dir.path().join("capture.pid");
        app.start_capture(
            &format!("echo $$ >> '{}'; exec cat", started.display()),
            "cap",
            "cap",
        );
        land(&mut app);
        let socket = app
            .runtime
            .pending_capture
            .as_ref()
            .and_then(|c| c.host.jar_socket())
            .expect("the capture runs in a jar")
            .to_path_buf();
        let mut program = None;
        eventually("the capture's program starts", || {
            program = std::fs::read_to_string(&started)
                .ok()
                .filter(|s| s.ends_with('\n'))
                .and_then(|s| s.lines().next()?.parse::<i32>().ok());
            program.is_some()
        });
        let program = program.unwrap();
        let noted = std::fs::read_to_string(&started).unwrap();
        assert_eq!(noted.lines().count(), 1, "started once: {noted}");
        app.state.session_name = Some("ANISE".into());
        let saved = app
            .save_released(crate::handover_fault::Point::DetachSaved)
            .expect("the session saved");
        app.runtime.released = true;
        app.release_jars(saved, crate::handover_fault::Point::DetachReleased);
        let place = app.runtime.jar_place.clone();
        // This spyc ends, as `hand_over` returns and its process exits.
        drop(app);
        eventually("the capture's jar has no owner", || {
            jar_says(&socket, "owner").is_some_and(|o| !o.starts_with("connected"))
        });
        let ran = crate::running::runs(program);
        let _ = crate::pane::jar::orphans::discard(place, &socket);
        assert!(ran, "the handover ended the capture's program");
    });
}

/// A tab moved to another session is closed here, its jar let go first: its
/// program runs on as it should, so no later quit names it as one whose end
/// wasn't seen.
#[test]
fn a_tab_whose_jar_was_let_go_is_not_named_as_unseen_to_end() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        assert!(app.open_pane_tab_in("cat", dir.path()));
        super::jar_start::land(&mut app);
        let tab = app.runtime.project().pane_tabs.as_ref().unwrap().active();
        let pid = i32::try_from(tab.host.process_id().expect("premise: cat runs")).unwrap();
        tab.host.sever_jar();
        app.drop_active_tab();
        let unseen = app.runtime.handover_state.closes.wait();
        let ran_on = crate::running::runs(pid);
        let _ = rustix::process::kill_process_group(
            rustix::process::Pid::from_raw(pid).unwrap(),
            rustix::process::Signal::KILL,
        );
        assert!(ran_on, "the close ended a program that was let go");
        assert!(unseen.is_empty(), "{unseen:?}");
    });
}

/// A task whose jar is still starting runs in it a moment later: `^d` says
/// so, never that it runs outside a jar.
#[test]
fn a_task_whose_jar_is_starting_isnt_said_to_run_outside_one() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        app.start_capture("exec cat", "cat", "cat");
        let said = |app: &mut crate::app::App| app.unjarred().map(|u| u.said("", ""));
        assert_eq!(
            said(&mut app).as_deref(),
            Some("the capture ! cat's jar is still starting")
        );
        app.background_capture();
        assert_eq!(
            said(&mut app).as_deref(),
            Some("task 1's jar is still starting")
        );
        land(&mut app);
        assert_eq!(said(&mut app), None);
        app.run_teardown();
    });
}

/// An upgrade in place goes on past a task whose jar is starting, and still
/// finds the one after it that runs outside a jar.
#[test]
fn an_upgrade_in_place_ends_a_task_outside_a_jar_not_one_whose_jar_starts() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let task = |app: &mut App| {
            app.start_capture("exec cat", "cat", "cat");
            app.background_capture();
        };
        task(&mut app);
        assert_eq!(app.ends_in_place(), None);
        app.runtime.jarless.chosen = true;
        task(&mut app);
        let said = |what: Option<crate::app::detach::Unjarred>| what.map(|u| u.said("", ""));
        assert_eq!(
            said(app.unjarred()).as_deref(),
            Some("task 1's jar is still starting")
        );
        assert_eq!(
            said(app.ends_in_place()).as_deref(),
            Some("task 2 runs outside a jar")
        );
        land(&mut app);
        app.run_teardown();
    });
}
