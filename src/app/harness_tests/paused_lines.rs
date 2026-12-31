//! `:pause` and `^z` on a program that is a shell running a line of several,
//! `a && b`, each in a process group of its own (#2789): what runs stops too,
//! and goes on as if nothing had happened, the shell never taking the stop
//! for its own to act on.

use super::jar_signals::run;
use super::jar_start::{built_jar, eventually, jar_app, land, script, short_dir, tabs, type_into};
use super::*;
use crate::proc_group::has_stopped;
use std::path::{Path, PathBuf};

/// The pid a program wrote to `file`.
fn noted(file: &Path) -> Option<u32> {
    std::fs::read_to_string(file)
        .ok()
        .filter(|s| s.ends_with('\n'))
        .and_then(|s| s.trim().parse().ok())
}

/// A program that runs `a && b` in a bash with job control, reading no rc file.
/// Each notes its pid in `dir/a.pid` or `dir/b.pid`, then waits for a line. It
/// reads it itself: macOS loses a SIGSTOP that arrives in an `exec` (#2710).
fn a_and_b(dir: &Path) -> PathBuf {
    line_of(dir, BASH, "<a> && <b>")
}

const BASH: &str = "bash --noprofile --norc -ic";

/// A program that has `shell` run `line`, whose `<a>` and `<b>` are the two that
/// [`a_and_b`] runs.
fn line_of(dir: &Path, shell: &str, line: &str) -> PathBuf {
    let [a, b] = ["a", "b"].map(|name| {
        let pid = dir.join(format!("{name}.pid"));
        script(
            dir,
            name,
            &format!("echo $$ > {}\nread go\n", pid.display()),
        )
    });
    let line = line
        .replace("<a>", &a.display().to_string())
        .replace("<b>", &b.display().to_string());
    script(dir, "line", &format!("exec {shell} '{line}'\n"))
}

/// The pid `name` noted, once it has.
fn runs(app: &mut App, dir: &Path, name: &str) -> u32 {
    let file = dir.join(format!("{name}.pid"));
    eventually(&format!("{name} to run"), || {
        app.drain_pane_output();
        app.drain_background_tasks();
        noted(&file).is_some()
    });
    noted(&file).expect("just read")
}

/// Stop and continue `shell`'s line many times over with `stop` and `go_on`,
/// then have `a` end: `b` runs, once `a` has ended and not before.
fn stops_and_goes_on(
    app: &mut App,
    dir: &Path,
    shell: u32,
    (stop, go_on): (impl Fn(&mut App), impl Fn(&mut App)),
    enter: impl Fn(&mut App),
) {
    let a = runs(app, dir, "a");
    assert_ne!(a, shell, "premise: a job of its own");
    for round in 0..25 {
        stop(app);
        eventually("the shell to stop", || has_stopped(shell));
        eventually("the program it runs to stop", || has_stopped(a));
        go_on(app);
        eventually("both to go on", || !has_stopped(shell) && !has_stopped(a));
        assert!(
            noted(&dir.join("b.pid")).is_none(),
            "the shell went past `a` in round {round}"
        );
    }
    enter(app);
    runs(app, dir, "b");
    enter(app);
    eventually("the line to end", || !crate::sysinfo::pid_alive(shell));
}

/// `:pause` and `:resume` on a task in a jar.
#[test]
fn a_paused_task_stops_what_its_line_runs() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let command = format!("exec {}", a_and_b(dir.path()).display());
        app.start_capture(&command, "x", "x");
        super::jar_captures::land(&mut app);
        app.background_capture();
        let task = &app.runtime.background_tasks.tasks[0];
        let shell = task.host.process_id().expect("its pid");
        stops_and_goes_on(
            &mut app,
            dir.path(),
            shell,
            (
                |app| {
                    let fx = app.pause_task(None);
                    run(app, fx);
                },
                |app| {
                    let fx = app.resume_task(None);
                    run(app, fx);
                },
            ),
            |app| {
                let task = &mut app.runtime.background_tasks.tasks[0];
                task.host.write_all(b"\r").unwrap();
            },
        );
    });
}

/// `^z` on a tab, in a jar and on a PTY of spyc's own.
#[test]
fn a_suspended_tab_stops_what_its_line_runs() {
    for jarred in [true, false] {
        let dir = short_dir();
        crate::state::with_state_root(dir.path(), || {
            let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
            let command = a_and_b(dir.path()).display().to_string();
            if jarred {
                assert!(app.open_pane_tab_in(&command, dir.path()));
                land(&mut app);
            } else {
                app.open_tab_outside_a_jar(&command, dir.path());
            }
            let shell = tabs(&mut app).active().process_id().expect("its pid");
            let ctrl_z = |app: &mut App| {
                let z = KeyEvent::new(KeyCode::Char('z'), KeyModifiers::CONTROL);
                let fx = app.handle_key(z).unwrap();
                run(app, fx);
            };
            stops_and_goes_on(&mut app, dir.path(), shell, (ctrl_z, ctrl_z), |app| {
                type_into(app, b"\r");
            });
        });
    }
}

/// A task on a PTY of spyc's own, signalled as `:pause` and `:resume` do.
#[test]
fn a_program_outside_a_jar_stops_with_what_its_line_runs() {
    use spyc_jar::proto::JarSignal;
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let command = a_and_b(dir.path()).display().to_string();
        app.open_tab_outside_a_jar(&command, dir.path());
        let shell = tabs(&mut app).active().process_id().expect("its pid");
        let signal = |app: &mut App, signal| tabs(app).active().host.signal(signal).unwrap();
        stops_and_goes_on(
            &mut app,
            dir.path(),
            shell,
            (
                |app| signal(app, JarSignal::Stop),
                |app| signal(app, JarSignal::Continue),
            ),
            |app| type_into(app, b"\r"),
        );
    });
}

/// `^z` on a tab in a jar that runs `line` by `shell`.
fn suspends(shell: &str, line: &str) {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let command = line_of(dir.path(), shell, line).display().to_string();
        assert!(app.open_pane_tab_in(&command, dir.path()));
        land(&mut app);
        let shell = tabs(&mut app).active().process_id().expect("its pid");
        let ctrl_z = |app: &mut App| {
            let z = KeyEvent::new(KeyCode::Char('z'), KeyModifiers::CONTROL);
            let fx = app.handle_key(z).unwrap();
            run(app, fx);
        };
        stops_and_goes_on(&mut app, dir.path(), shell, (ctrl_z, ctrl_z), |app| {
            type_into(app, b"\r");
        });
    });
}

/// A pipeline, a subshell, a group and an `if` each stop and go on as `a && b`
/// does.
#[test]
fn each_shape_of_a_line_stops_what_it_runs() {
    for line in [
        "<a> | cat && <b>",
        "(<a> && <b>); :",
        "{ <a>; } && <b>",
        "if <a>; then <b>; fi",
    ] {
        suspends(BASH, line);
    }
}

/// zsh runs its line's programs as jobs too.
#[test]
fn a_line_that_zsh_runs_stops_what_it_runs() {
    if !Path::new("/bin/zsh").exists() {
        return;
    }
    for line in ["<a> && <b>; :", "<a> | cat && <b>; :"] {
        suspends("zsh -f -ic", line);
    }
}

/// `sh` does with the job control that a tab's line gives it.
#[test]
fn a_line_that_sh_runs_stops_what_it_runs() {
    for line in ["<a> && <b>", "<a> | cat && <b>"] {
        suspends("sh -c", &format!("set -m; trap : TERM; {line}"));
    }
}

/// A second stop of a line already stopped changes nothing: one continue
/// brings both back.
#[test]
fn a_line_stopped_twice_goes_on_at_one_continue() {
    use spyc_jar::proto::JarSignal;
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let command = a_and_b(dir.path()).display().to_string();
        assert!(app.open_pane_tab_in(&command, dir.path()));
        land(&mut app);
        let shell = tabs(&mut app).active().process_id().expect("its pid");
        let signal = |app: &mut App, signal| tabs(app).active().host.signal(signal).unwrap();
        stops_and_goes_on(
            &mut app,
            dir.path(),
            shell,
            (
                |app| {
                    signal(app, JarSignal::Stop);
                    signal(app, JarSignal::Stop);
                },
                |app| signal(app, JarSignal::Continue),
            ),
            |app| type_into(app, b"\r"),
        );
    });
}
