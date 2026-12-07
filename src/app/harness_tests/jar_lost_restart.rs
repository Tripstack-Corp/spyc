//! A tab whose jar was lost while its program, ignoring the hangup, ran on
//! (#1582): `^a R` never starts the command a second time beside it.

use super::jar_start::{built_jar, eventually, jar_app, jar_says, land, short_dir, tabs};
use super::*;
use std::path::Path;

/// The pid of each start `dir/pid` has seen, in order.
fn starts(dir: &Path) -> Vec<i32> {
    std::fs::read_to_string(dir.join("pid"))
        .unwrap_or_default()
        .lines()
        .filter_map(|l| l.trim().parse().ok())
        .collect()
}

fn alive(pid: i32) -> bool {
    rustix::process::Pid::from_raw(pid)
        .is_some_and(|p| rustix::process::test_kill_process(p).is_ok())
}

/// Each start the test made is ended with it, however it ends.
struct Starts<'a>(&'a Path);

impl Drop for Starts<'_> {
    fn drop(&mut self) {
        for pid in starts(self.0) {
            if let Some(p) = rustix::process::Pid::from_raw(pid) {
                let _ = rustix::process::kill_process(p, rustix::process::Signal::KILL);
            }
        }
    }
}

/// #1582: a jar killed while its program ignores the hangup leaves the
/// program running and the tab `[jar lost]`; `^a R` there starts no second
/// copy beside the first.
#[test]
fn restarting_a_lost_jars_tab_whose_program_outlived_it_starts_no_second_copy() {
    let dir = short_dir();
    let _ended = Starts(dir.path());
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let program = crate::test_programs::outlives_its_terminal_noting_pid(
            &dir.path().join("pid"),
            dir.path(),
        );
        assert!(app.open_pane_tab_in(&program, dir.path()));
        land(&mut app);
        eventually("its program started", || !starts(dir.path()).is_empty());
        let first = starts(dir.path())[0];
        let socket = tabs(&mut app).active().jar_socket().unwrap().to_path_buf();
        let jar: i32 = jar_says(&socket, "pid").unwrap().parse().unwrap();
        rustix::process::kill_process(
            rustix::process::Pid::from_raw(jar).unwrap(),
            rustix::process::Signal::KILL,
        )
        .unwrap();
        // As the loop does: a connection that ended before the jar's lock
        // let go reads as a lapsed lease, which a retake finds gone.
        eventually("the tab reads [jar lost]", || {
            app.drain_pane_output();
            tabs(&mut app).mark_exited();
            app.retake_lapsed_tabs();
            app.apply_pane_starts();
            tabs(&mut app).active_info().label.ends_with("[jar lost]")
        });
        assert!(alive(first), "premise: its program outlived its jar");
        app.restart_active_tab();
        if matches!(&app.state.mode, Mode::Prompting(_)) {
            app.handle_key(key('y')).unwrap();
        }
        let first_text = first.to_string();
        eventually("a second copy started, or the restart was refused", || {
            app.apply_pane_starts();
            starts(dir.path()).len() > 1
                || app.flash_text().is_some_and(|f| f.contains(&first_text))
        });
        assert_eq!(starts(dir.path()), vec![first], "its program runs twice");
        let flash = app.flash_text().unwrap_or_default().to_string();
        assert!(
            flash.contains(&format!("{first}: tail -f /dev/null")),
            "the refusal names the pid without its command: {flash:?}"
        );
        assert!(alive(first), "the program that outlived its jar was ended");
    });
}

/// #1582 at `spyc -r` (the refuter's probe): spyc crashed, then the tab's jar
/// was killed while its program, ignoring the hangup, ran on. The restore
/// starts no second copy: the tab stays `[detached]`, naming what still runs.
#[test]
fn a_restore_after_a_lost_jar_starts_no_second_copy_beside_what_outlived_it() {
    let dir = short_dir();
    let _ended = Starts(dir.path());
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let program = crate::test_programs::outlives_its_terminal_noting_pid(
            &dir.path().join("pid"),
            dir.path(),
        );
        assert!(app.open_pane_tab_in(&program, dir.path()));
        land(&mut app);
        eventually("its program started", || !starts(dir.path()).is_empty());
        let first = starts(dir.path())[0];
        let socket = tabs(&mut app).active().jar_socket().unwrap().to_path_buf();
        let jar: i32 = jar_says(&socket, "pid").unwrap().parse().unwrap();
        let mut saved = app.build_manifest();
        saved.pid = None;
        saved.process_started = None;
        crate::state::sessions::save_session(&saved).unwrap();
        // spyc crashes, its tab's connection with it; then the jar is killed.
        let gone = app.runtime.project_mut().pane_tabs.take().unwrap();
        gone.active().host.sever_jar();
        drop(gone);
        rustix::process::kill_process(
            rustix::process::Pid::from_raw(jar).unwrap(),
            rustix::process::Signal::KILL,
        )
        .unwrap();
        eventually("the jar has gone", || !alive(jar));
        assert!(alive(first), "premise: its program outlived its jar");
        let newest = crate::state::sessions::load_manifests()
            .into_iter()
            .max_by_key(|m| m.epoch_secs)
            .expect("premise: the saved session");
        app.restore_session(&newest);
        let first_text = first.to_string();
        eventually(
            "a second copy started, or the tab named what still runs",
            || {
                app.apply_pane_starts();
                app.drain_pane_output();
                let shown = tabs(&mut app)
                    .active()
                    .with_screen(crate::pane::engine::TerminalScreen::contents);
                starts(dir.path()).len() > 1 || shown.contains(&first_text)
            },
        );
        assert_eq!(
            starts(dir.path()),
            vec![first],
            "its program runs twice after spyc -r"
        );
        assert!(tabs(&mut app).active().detached(), "the tab is [detached]");
        let shown: String = tabs(&mut app)
            .active()
            .with_screen(crate::pane::engine::TerminalScreen::contents)
            .split_whitespace()
            .collect();
        assert!(
            shown.contains(&format!("{first}:tail-f/dev/null")),
            "the note names the pid without its command: {shown:?}"
        );
        assert!(alive(first), "the program that outlived its jar was ended");
    });
}

/// #1792, the refuter's case at `spyc -r`: spyc crashed, the tab's program
/// then ended with no spyc there, and its user ended its jar with `SIGTERM`.
/// Nothing failed, and the jar's record says how the program ended, so the
/// restore, starting the tab afresh, says that, never that its last jar
/// failed.
#[test]
fn a_restore_after_a_jar_ended_by_hand_says_how_its_program_ended() {
    use rustix::process::{Pid, Signal, kill_process};
    let dir = short_dir();
    let _ended = Starts(dir.path());
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let program = format!(
            "sh -c 'echo $$ >> {}; exec cat'",
            dir.path().join("pid").display()
        );
        assert!(app.open_pane_tab_in(&program, dir.path()));
        land(&mut app);
        eventually("its program started", || !starts(dir.path()).is_empty());
        let first = starts(dir.path())[0];
        let socket = tabs(&mut app).active().jar_socket().unwrap().to_path_buf();
        let jar: i32 = jar_says(&socket, "pid").unwrap().parse().unwrap();
        let mut saved = app.build_manifest();
        saved.pid = None;
        saved.process_started = None;
        crate::state::sessions::save_session(&saved).unwrap();
        // spyc crashes; then the program ends, and its user ends the jar.
        let gone = app.runtime.project_mut().pane_tabs.take().unwrap();
        gone.active().host.sever_jar();
        drop(gone);
        kill_process(Pid::from_raw(first).unwrap(), Signal::TERM).unwrap();
        eventually("the jar to see its program end", || {
            jar_says(&socket, "exit").is_some()
        });
        kill_process(Pid::from_raw(jar).unwrap(), Signal::TERM).unwrap();
        eventually("the jar has gone", || !alive(jar));
        let newest = crate::state::sessions::load_manifests()
            .into_iter()
            .max_by_key(|m| m.epoch_secs)
            .expect("premise: the saved session");
        app.restore_session(&newest);
        // The screen as one line: a long path wraps.
        let mut shown = String::new();
        eventually("the tab to say where its last jar's record went", || {
            app.drain_pane_output();
            shown = tabs(&mut app)
                .active()
                .with_screen(crate::pane::engine::TerminalScreen::contents)
                .replace('\n', "");
            shown.contains(".1.log")
        });
        assert!(!shown.contains("failed"), "{shown}");
        assert!(
            shown.contains(&format!("signal {}", Signal::TERM.as_raw())),
            "the tab doesn't say how its program ended: {shown}"
        );
        land(&mut app);
        super::jar_start::end(&mut app);
    });
}
