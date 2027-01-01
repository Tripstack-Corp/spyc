//! A tab, task or shell that is stopped, by `^z` or `:pause`, is ended as one that
//! runs is (#2865): it is asked, wakes to clean up, and is killed if it won't end.

use super::jar_signals::run;
use super::jar_start::{built_jar, eventually, jar_app, land, script, short_dir, tabs, type_into};
use super::*;
use crate::pane::pty_host::take_asked;
use crate::proc_group::has_stopped;
use crate::test_programs::cleans_up_when_asked;
use spyc_jar::proto::JarSignal::{Continue, Terminate};
use std::path::Path;
use std::time::Duration;

/// How long a loaded machine's program has to end once asked.
const WHILE_LOADED: Duration = Duration::from_secs(20);

/// The pid a program wrote to `dir/pid`, once it has.
fn noted(app: &mut App, dir: &Path) -> u32 {
    let mut pid = None;
    eventually("the program to note its pid", || {
        app.drain_pane_output();
        app.drain_background_tasks();
        let read = std::fs::read_to_string(dir.join("pid")).unwrap_or_default();
        pid = read.strip_suffix('\n').and_then(|pid| pid.parse().ok());
        pid.is_some()
    });
    pid.expect("just read")
}

/// A program at `dir/server` that notes in `dir/woken` each `SIGCONT` it sees.
/// Asked to end, it prints more than a terminal and spyc's channel hold, then
/// notes in `dir/asked` that it cleaned up.
fn server(dir: &Path) -> String {
    let [pid, asked, woken] = ["pid", "asked", "woken"].map(|f| dir.join(f).display().to_string());
    let clean = format!("seq 1 200000; echo yes >{asked}");
    let start = format!("trap 'echo yes >>{woken}' CONT; echo $$ >{pid}");
    let body = cleans_up_when_asked("TERM", &clean, &start, dir);
    script(dir, "server", &body).display().to_string()
}

/// One at `dir/server` that heeds nothing but a kill.
fn heeds_nothing(dir: &Path) -> String {
    let start = format!("trap '' TERM HUP; echo $$ >{}", dir.join("pid").display());
    let body = cleans_up_when_asked("USR1", ":", &start, dir);
    script(dir, "server", &body).display().to_string()
}

fn opens(app: &mut App, dir: &Path, command: &str, jarred: bool) {
    if jarred {
        assert!(app.open_pane_tab_in(command, dir));
        land(app);
    } else {
        app.open_tab_outside_a_jar(command, dir);
    }
    assert_eq!(tabs(app).active().host.jarred(), jarred);
}

fn ctrl_z(app: &mut App) {
    let z = KeyEvent::new(KeyCode::Char('z'), KeyModifiers::CONTROL);
    let fx = app.handle_key(z).unwrap();
    run(app, fx);
}

fn closes(app: &mut App) {
    app.close_active_tab_now();
    assert!(app.closes().wait().is_empty(), "its end wasn't seen");
}

fn quits(app: &mut App) {
    app.run_teardown();
}

/// `test` in a directory and an app of its own.
fn with_app(test: impl FnOnce(&mut App, &Path)) {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        test(&mut app, dir.path());
    });
}

/// `^z`, then `end`, in a jar and outside one: the program cleans up.
fn a_stopped_tab_cleans_up(end: fn(&mut App)) {
    for jarred in [true, false] {
        with_app(|app, dir| {
            let command = server(dir);
            opens(app, dir, &command, jarred);
            tabs(app).active_mut().host.end_grace = Some(WHILE_LOADED);
            let pid = noted(app, dir);
            ctrl_z(app);
            eventually("it to stop", || has_stopped(pid));
            end(app);
            eventually("it to end", || !crate::sysinfo::pid_alive(pid));
            assert!(
                dir.join("asked").exists(),
                "it was only killed, in a jar: {jarred}"
            );
        });
    }
}

#[test]
fn a_stopped_tab_that_is_closed_cleans_up() {
    a_stopped_tab_cleans_up(closes);
}

#[test]
fn a_stopped_tab_cleans_up_as_spyc_quits() {
    a_stopped_tab_cleans_up(quits);
}

/// One that runs is asked as before: it sees no `SIGCONT`, one that `^z` woke
/// again no second one.
#[test]
fn a_tab_that_runs_is_not_continued_as_it_ends() {
    for jarred in [true, false] {
        for woken in [false, true] {
            with_app(|app, dir| {
                let command = server(dir);
                opens(app, dir, &command, jarred);
                tabs(app).active_mut().host.end_grace = Some(WHILE_LOADED);
                let pid = noted(app, dir);
                let conts = || {
                    let seen = std::fs::read_to_string(dir.join("woken")).unwrap_or_default();
                    seen.lines().count()
                };
                if woken {
                    ctrl_z(app);
                    eventually("it to stop", || has_stopped(pid));
                    ctrl_z(app);
                    eventually("it to see that it goes on", || conts() == 1);
                }
                take_asked();
                quits(app);
                assert_eq!(take_asked(), [Terminate], "in a jar: {jarred}");
                assert!(dir.join("asked").exists(), "premise: it was asked");
                assert_eq!(conts(), usize::from(woken), "in a jar: {jarred}");
            });
        }
    }
}

/// One that won't end is killed once its grace is up, though it was woken.
#[test]
fn a_stopped_tab_that_heeds_no_ask_is_killed() {
    for jarred in [true, false] {
        for end in [closes as fn(&mut App), quits] {
            with_app(|app, dir| {
                let command = heeds_nothing(dir);
                opens(app, dir, &command, jarred);
                tabs(app).active_mut().host.end_grace = Some(Duration::from_millis(300));
                let pid = noted(app, dir);
                ctrl_z(app);
                eventually("it to stop", || has_stopped(pid));
                end(app);
                eventually("it to end", || !crate::sysinfo::pid_alive(pid));
            });
        }
    }
}

/// A `!` command's task that `:pause` stopped, as spyc quits.
#[test]
fn a_paused_task_cleans_up_as_spyc_quits() {
    with_app(|app, dir| {
        let command = format!("exec {}", server(dir));
        app.start_capture(&command, "x", "x");
        super::jar_captures::land(app);
        app.background_capture();
        let pid = noted(app, dir);
        let fx = app.pause_task(None);
        run(app, fx);
        eventually("it to stop", || has_stopped(pid));
        app.runtime.background_tasks.tasks[0].host.end_grace = Some(WHILE_LOADED);
        take_asked();
        quits(app);
        let asked = take_asked();
        eventually("it to end", || !crate::sysinfo::pid_alive(pid));
        assert!(dir.join("asked").exists(), "it was only killed");
        assert_eq!(asked, [Terminate, Continue]);
    });
}

/// A `!` command whose task is in front again, still stopped as its jar took no
/// signal then: it is ended as it is.
#[test]
fn a_stopped_capture_cleans_up_as_spyc_quits() {
    with_app(|app, dir| {
        let command = format!("exec {}", server(dir));
        app.start_capture(&command, "x", "x");
        super::jar_captures::land(app);
        let pid = noted(app, dir);
        let host = &mut app
            .runtime
            .pending_capture
            .as_mut()
            .expect("a capture")
            .host;
        host.end_grace = Some(WHILE_LOADED);
        host.suspend(false).unwrap();
        eventually("it to stop", || has_stopped(pid));
        quits(app);
        eventually("it to end", || !crate::sysinfo::pid_alive(pid));
        assert!(dir.join("asked").exists(), "it was only killed");
    });
}

/// A shell tab that went to the tasks, `:pause` and `:q`: the shell saves its
/// history, as one that runs does (#2650).
#[test]
fn a_paused_shell_keeps_its_history_as_spyc_quits() {
    a_stopped_shell_keeps_its_history(|app, dir| {
        app.demote_pane_to_task();
        let fx = app.pause_task(None);
        run(app, fx);
        let pid = noted(app, dir);
        eventually("the shell to stop", || has_stopped(pid));
        let asks = &mut app.runtime.background_tasks.tasks[0].host;
        asks.end_grace = Some(WHILE_LOADED);
        quits(app);
    });
}

/// So it does as a tab that is still stopped, closed or started again.
#[test]
fn a_stopped_shell_tab_keeps_its_history_as_it_ends() {
    for end in [closes as fn(&mut App), restarts] {
        a_stopped_shell_keeps_its_history(|app, dir| {
            tabs(app).active().host.suspend(false).unwrap();
            let pid = noted(app, dir);
            eventually("the shell to stop", || has_stopped(pid));
            tabs(app).active_mut().host.end_grace = Some(WHILE_LOADED);
            end(app);
        });
    }
}

/// `^a R`, then `y`.
fn restarts(app: &mut App) {
    app.restart_active_tab();
    if matches!(app.state.mode, Mode::Prompting(_)) {
        app.note_frame_drawn(app.runtime.inputs_handled);
        app.runtime.inputs_handled += 1;
        app.handle_key(key('y')).unwrap();
    }
    land(app);
}

/// `ends` stops and ends the bash in the tab, which noted its pid.
fn a_stopped_shell_keeps_its_history(ends: impl FnOnce(&mut App, &Path)) {
    with_app(|app, dir| {
        let history = dir.join("history");
        let command = format!("HISTFILE={} bash --noprofile --norc", history.display());
        opens(app, dir, &command, true);
        let line = format!("echo $$ >{}\r", dir.join("pid").display());
        type_into(app, line.as_bytes());
        let pid = noted(app, dir);
        ends(app, dir);
        eventually("the shell to end", || !crate::sysinfo::pid_alive(pid));
        let kept = std::fs::read_to_string(history).unwrap_or_default();
        assert!(kept.contains("echo $$"), "it lost the line: {kept:?}");
    });
}
