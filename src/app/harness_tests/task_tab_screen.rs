//! The screen a tab has again after its time as a background task: what it
//! showed before, then what its program printed since.

use super::jar_start::{
    built_jar, end, eventually, jar_app, jar_says, live_tab, short_dir, tabs, type_into,
};
use super::*;
use crate::pane::AgentActivity;
use crate::pane::engine::{ProgramEvent, ProgramState, ProgramStatus};
use crate::pane::output_tail::TASK_BUFFER_CAP;

/// A tab whose program prints back what it is sent, as it is, once it has
/// printed `first`.
fn echoing_tab(jars: &crate::pane::jar::test_dir::TestDir, first: &str) -> App {
    let mut app = App::test_app_in_jars(jars.path().to_path_buf(), jars);
    let command = "sh -c 'stty raw -echo; printf READY; exec cat'";
    assert!(app.open_landed_tab_in(command, jars.path()));
    super::jar_start::shows(&mut app, "READY");
    type_into(&mut app, format!("{first}shown").as_bytes());
    super::jar_start::shows(&mut app, "shown");
    app
}

/// The start of a task's output goes once there is too much of it, and what
/// that did to the screen has been done all the same.
#[test]
fn a_task_that_printed_much_left_the_full_screen_it_was_on() {
    let tmp = short_dir();
    crate::state::with_state_root(tmp.path(), || {
        for in_front in [false, true] {
            let mut app = echoing_tab(&tmp, "\x1b[?1049h\x1b[?2004h");
            assert!(tabs(&mut app).active().is_alternate_screen(), "premise");
            app.demote_pane_to_task();
            let mut much = b"\x1b[?1049l\x1b[?2004l".to_vec();
            much.extend(b"a line\r\n".repeat(TASK_BUFFER_CAP / 8 + 1));
            if in_front {
                app.foreground_task(None);
                let capture = app.runtime.pending_capture.as_mut().unwrap();
                capture.buffer.extend_from_slice(&much);
                capture.host.write_all(b"more").unwrap();
                eventually("the start of it to go", || {
                    app.drain_pending_capture();
                    let capture = app.runtime.pending_capture.as_ref().unwrap();
                    capture.buffer.len() == TASK_BUFFER_CAP
                });
                app.background_capture();
            } else {
                let task = &mut app.runtime.background_tasks.tasks[0];
                task.buffer.extend_from_slice(&much);
                app.drain_background_tasks();
                assert_eq!(task_buffer(&app), TASK_BUFFER_CAP, "premise");
            }
            app.promote_task_to_pane(None);
            let pane = tabs(&mut app).active();
            assert!(!pane.is_alternate_screen(), "in front: {in_front}");
            assert!(!pane.bracketed_paste_enabled(), "in front: {in_front}");
        }
    });
}

fn task_buffer(app: &App) -> usize {
    app.runtime.background_tasks.tasks[0].buffer.len()
}

/// Kitty flags that a program left on as it crashed are its own, not the
/// shell's that is in front.
#[test]
fn kitty_flags_keep_their_owner_through_a_tabs_time_as_a_task() {
    let tmp = short_dir();
    crate::state::with_state_root(tmp.path(), || {
        let mut app = echoing_tab(&tmp, "\x1b[>1u");
        let pane = tabs(&mut app).active_mut();
        assert!(!pane.gets_esc_for_ctrl_bracket(), "premise: by the flags");
        pane.flags_pushed_by(i32::MAX.unsigned_abs());
        assert!(pane.gets_esc_for_ctrl_bracket(), "premise: another's flags");
        app.demote_pane_to_task();
        app.promote_task_to_pane(None);
        let pane = tabs(&mut app).active();
        assert_ne!(pane.kitty_keyboard_flags(), 0, "premise: still on");
        assert!(pane.gets_esc_for_ctrl_bracket());
    });
}

/// A task taken back from its jar is given all its output again, so it isn't
/// drawn over the screen it had.
#[test]
fn a_task_taken_back_shows_its_output_once() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        live_tab(&mut app, dir.path());
        type_into(&mut app, b"marked\r");
        let count = |app: &mut App| {
            let lines = tabs(app).active().recent_lines(500);
            lines.iter().filter(|line| line.contains("marked")).count()
        };
        // The terminal's echo and `cat`'s own.
        eventually("both lines", || {
            app.drain_pane_output();
            count(&mut app) == 2
        });
        app.demote_pane_to_task();
        let id = app.runtime.background_tasks.tasks[0].id;
        app.take_back_let_go_task(id);
        super::jar_captures::land(&mut app);
        eventually("its output again", || {
            app.drain_background_tasks();
            let task = &app.runtime.background_tasks.tasks[0];
            let printed = String::from_utf8_lossy(&task.buffer);
            printed.matches("marked").count() == 2
        });
        app.promote_task_to_pane(None);
        let shown = count(&mut app);
        end(&mut app);
        assert_eq!(shown, 2);
    });
}

/// The task drained until what its program printed ends with `last`.
fn printed(app: &mut App, last: &str) {
    eventually("the task to print it", || {
        app.drain_background_tasks();
        let task = &app.runtime.background_tasks.tasks[0];
        task.buffer.ends_with(last.as_bytes())
    });
}

/// Output is read in pieces that end anywhere: the rest of a colour or of a
/// letter may come once the tab is a task.
#[test]
fn what_the_move_to_a_task_cuts_in_two_is_whole_in_the_tab() {
    let tmp = short_dir();
    crate::state::with_state_root(tmp.path(), || {
        for (whole, at) in [("\x1b[31mred", 3), ("\u{e9}t\u{e9}", 1)] {
            let (start, rest) = whole.as_bytes().split_at(at);
            let mut app = echoing_tab(&tmp, "\x1b[?2004h");
            type_into(&mut app, &[b"cut:", start].concat());
            super::jar_start::shows(&mut app, "cut:");
            app.demote_pane_to_task();
            let host = &mut app.runtime.background_tasks.tasks[0].host;
            host.write_all(&[rest, b"."].concat()).unwrap();
            printed(&mut app, ".");
            app.promote_task_to_pane(None);
            let pane = tabs(&mut app).active();
            assert!(pane.bracketed_paste_enabled(), "{whole:?}");
            let shown = pane.recent_lines(500).join("\n");
            let plain = whole.trim_start_matches("\x1b[31m");
            assert!(shown.contains(&format!("cut:{plain}.")), "{shown:?}");
        }
    });
}

/// A shell's program that asked for the flags ends in the task and the next one
/// asks for them too: they are the next one's.
#[test]
fn kitty_flags_pushed_in_a_task_are_the_programs_that_pushed_them() {
    let tmp = short_dir();
    crate::state::with_state_root(tmp.path(), || {
        let mut app = echoing_tab(&tmp, "\x1b[>1u");
        let pane = tabs(&mut app).active_mut();
        pane.flags_pushed_by(i32::MAX.unsigned_abs());
        app.demote_pane_to_task();
        let host = &mut app.runtime.background_tasks.tasks[0].host;
        host.write_all(b"\x1b[<u\x1b[>1unext").unwrap();
        printed(&mut app, "next");
        app.promote_task_to_pane(None);
        let pane = tabs(&mut app).active();
        assert_ne!(pane.kitty_keyboard_flags(), 0, "premise: on");
        assert!(!pane.gets_esc_for_ctrl_bracket(), "its keys go by them");
    });
}

/// One that asked for them in the task and crashed there leaves the shell the
/// keys it can read.
#[test]
fn kitty_flags_left_on_in_a_task_are_not_the_shells() {
    let tmp = short_dir();
    crate::state::with_state_root(tmp.path(), || {
        let mut app = App::test_app_in_jars(tmp.path().to_path_buf(), &tmp);
        // `-i`: what the shell runs has a group of its own, in front.
        let command = "sh -ic 'stty raw -echo; printf READY; head -c 1 > /dev/null; \
                       sh -c \"printf \\\"\\033[>1upushed\\\"; head -c 1 > /dev/null\"; \
                       printf ended; exec cat'";
        assert!(app.open_landed_tab_in(command, tmp.path()));
        super::jar_start::shows(&mut app, "READY");
        app.demote_pane_to_task();
        for said in ["pushed", "ended"] {
            let host = &mut app.runtime.background_tasks.tasks[0].host;
            host.write_all(b"x").unwrap();
            printed(&mut app, said);
        }
        app.promote_task_to_pane(None);
        let pane = tabs(&mut app).active();
        assert_ne!(pane.kitty_keyboard_flags(), 0, "premise: left on");
        assert!(pane.gets_esc_for_ctrl_bracket(), "the shell's keys");
    });
}

/// A tab at rest has a snapshot in its jar, and a task taken back is given only
/// what was printed after it: the rest of the screen is the snapshot's. So here,
/// and in the spyc that restores the task after `^d`.
#[test]
fn a_task_taken_back_has_the_screen_from_before_its_jars_snapshot() {
    use crate::handover_fault::Point;
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        for by_another in [false, true] {
            let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
            app.state.session_name = Some("ANISE".into());
            live_tab(&mut app, dir.path());
            type_into(&mut app, b"asked\r");
            super::jar_start::shows(&mut app, "asked");
            let socket = tabs(&mut app).active().host.jar_socket().unwrap();
            let socket = socket.to_path_buf();
            eventually("the jar to hold a snapshot", || {
                app.drain_pane_output();
                jar_says(&socket, "snapshots").is_some_and(|kept| kept.contains('@'))
            });
            app.demote_pane_to_task();
            if by_another {
                let saved = app.save_released(Point::DetachSaved).unwrap();
                let id = saved.id();
                app.release_jars(saved, Point::DetachReleased);
                let manifests = crate::state::sessions::load_manifests();
                let manifest = manifests.iter().find(|m| m.id == id).expect("saved");
                app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
                app.restore_tasks(&manifest.tasks);
            } else {
                let id = app.runtime.background_tasks.tasks[0].id;
                app.take_back_let_go_task(id);
            }
            super::jar_captures::land(&mut app);
            app.promote_task_to_pane(None);
            // Its own screen: what it prints next is drawn on it.
            type_into(&mut app, b"later\r");
            super::jar_start::shows(&mut app, "later");
            let shown = tabs(&mut app).active().recent_lines(500).join("\n");
            end(&mut app);
            std::fs::remove_file(dir.path().join("pid")).unwrap();
            assert!(shown.contains("asked"), "another: {by_another}: {shown}");
        }
    });
}

/// Drawing what a task prints on its tab's screen is the loop's work, so of much
/// output each pass takes a part and asks for the next, and the keys come
/// between. The end of the program waits for the last of it.
#[test]
fn a_task_that_prints_much_is_taken_in_by_parts() {
    let tmp = short_dir();
    crate::state::with_state_root(tmp.path(), || {
        for (then, ends) in [("exec cat", false), ("exit 0", true)] {
            let mut app = App::test_app_in_jars(tmp.path().to_path_buf(), &tmp);
            let (tx, wakes) = std::sync::mpsc::channel();
            let printed = tmp.path().join(format!("printed{ends}"));
            let command = format!(
                "sh -c 'stty raw -echo; printf READY; head -c 1 > /dev/null; \
                 head -c 900000 /dev/zero | tr \"\\0\" a; printf DONE; : > {}; {then}'",
                printed.display()
            );
            assert!(app.open_landed_tab_in(&command, tmp.path()));
            super::jar_start::shows(&mut app, "READY");
            app.runtime.pane_wake_tx = Some(tx);
            app.demote_pane_to_task();
            let host = &mut app.runtime.background_tasks.tasks[0].host;
            host.write_all(b"x").unwrap();
            eventually("it to be printed", || printed.exists());
            let whole = |app: &App| {
                let task = &app.runtime.background_tasks.tasks[0];
                let ended = !matches!(task.status, crate::app::TaskStatus::Running);
                let all = task
                    .buffer
                    .windows(4)
                    .rev()
                    .take(200)
                    .any(|end| end == b"DONE");
                assert!(all || !ended, "it ended with output to come");
                all && ended == ends
            };
            while !whole(&app) {
                eventually("the wake for the next part", || wakes.try_recv().is_ok());
                let before = task_buffer(&app);
                app.drain_background_tasks();
                let taken = task_buffer(&app) - before;
                assert!(taken <= 256 * 1024, "{taken} bytes in one pass");
            }
        }
    });
}

/// A shell's job that ended while its tab was a task takes its report with it,
/// as in a tab.
#[test]
fn a_job_that_ended_in_a_task_leaves_no_dot() {
    let tmp = short_dir();
    crate::state::with_state_root(tmp.path(), || {
        let mut app = App::test_app_in_jars(tmp.path().to_path_buf(), &tmp);
        assert!(app.open_landed_tab_in("sh", tmp.path()));
        let info = tabs(&mut app).active_info_mut();
        // What a look that saw the job in front leaves.
        info.program.apply(&ProgramEvent::Status(ProgramStatus {
            id: String::new(),
            state: ProgramState::Working,
            blocked_on: None,
            app: "job".into(),
        }));
        info.fg_job = true;
        app.demote_pane_to_task();
        app.promote_task_to_pane(None);
        let mut ctx = RunCtx::for_test();
        let look = tabs(&mut app).active_info().fg_check_due;
        let later = look.unwrap_or(app.view.started_at);
        app.settle_shell_agents(later, &mut ctx);
        app.settle_agent_activity(later, &mut ctx);
        let info = tabs(&mut app).active_info();
        assert_ne!(info.activity, AgentActivity::Working);
    });
}
