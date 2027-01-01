//! What spyc queued for a jar reaches it as spyc quits or detaches. A fake
//! jar stops reading, so spyc's frames wait in its outbox: filler first, then
//! the frames checked, a `SetInfo` and the acknowledgement of the program's
//! exit. The jar reads again once spyc is closing the connection, or once
//! spyc has quit or let go without closing it; then what it gets is checked.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use super::jar_start::short_dir;
use super::*;
use crate::pane::jar::Signals;
use crate::pane::jar::fake::{FakeJar, Reading, host_in_fake_jar};
use spyc_jar::proto::Msg;

/// The `SetInfo` key checked for.
const KEY: &str = "spyc-test-queued";
/// Filler frames, each past what a socket holds, ahead of what is checked.
const FILLER: usize = 4;

/// A `!` capture whose program runs in a fake jar, and that jar.
fn capture_in_fake_jar(app: &mut App) -> FakeJar {
    app.start_landed_capture("cat", "cat", "cat");
    let capture = app
        .runtime
        .pending_capture
        .as_mut()
        .expect("premise: the capture runs");
    let (jar, host) = host_in_fake_jar(std::process::id());
    capture.host = host;
    jar
}

/// Hold the jar's reading and queue frames behind filler: a `SetInfo` of
/// [`KEY`], and the acknowledgement of an exit the jar sends.
fn queue_behind_a_held_jar(app: &App, jar: &mut FakeJar) -> (Signals, Reading) {
    let reading = jar.hold();
    let host = &app
        .runtime
        .pending_capture
        .as_ref()
        .expect("the capture")
        .host;
    let signals = host.jar_signals().expect("premise: the capture has a jar");
    let filler = "x".repeat(1 << 20);
    for n in 0..FILLER {
        let key = format!("filler-{n}");
        host.tell_jar(&[(key.as_str(), filler.as_str())]);
    }
    host.tell_jar(&[(KEY, "queued")]);
    let queued = signals.queued();
    assert!(
        queued > (FILLER - 1) << 20,
        "premise: the filler waits in spyc's outbox, {queued} bytes queued"
    );
    jar.send(&Msg::Exited {
        code: 0,
        signaled: false,
    });
    // The acknowledgement itself, among the frames queued: a count of bytes
    // can fall meanwhile, as the frame the jar was reading is written out.
    let ack_exit = spyc_jar::proto::encode(&Msg::AckExit)[4];
    crate::patience::until_seen(
        "spyc to queue its acknowledgement of the exit",
        std::time::Duration::from_millis(10),
        || signals.queued_kinds().contains(&ack_exit),
        || format!("queued: {:?}", signals.queued_kinds()),
    );
    (signals, reading)
}

/// Let the jar read once spyc is closing the connection, or `done` says
/// spyc is past the point where it would.
fn read_once_closing(
    signals: Signals,
    reading: Reading,
    done: Arc<AtomicBool>,
) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        let mut patience = crate::patience::Patience::new("spyc to close its jar's connection");
        while !signals.closing() && !done.load(Ordering::Acquire) {
            patience.tick(String::new);
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        reading.go_on();
    })
}

/// What the jar didn't get of the frames queued behind the filler.
fn missing(got: &[Msg]) -> Vec<&'static str> {
    let mut missing = Vec::new();
    if !got
        .iter()
        .any(|m| matches!(m, Msg::SetInfo { key, value } if key == KEY && value == "queued"))
    {
        missing.push("SetInfo");
    }
    if !got.iter().any(|m| matches!(m, Msg::AckExit)) {
        missing.push("AckExit");
    }
    missing
}

/// What the jar got, briefly: each frame's kind, and a `SetInfo`'s key.
fn kinds(got: &[Msg]) -> Vec<String> {
    got.iter()
        .map(|m| match m {
            Msg::SetInfo { key, .. } => format!("SetInfo {key}"),
            other => format!("{other:?}").chars().take(40).collect(),
        })
        .collect()
}

/// A detach (`^d`) lets each jar go with what spyc queued for it written.
#[test]
fn a_detach_lets_each_jar_go_with_what_spyc_queued_for_it() {
    let tmp = short_dir();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let dir = tmp.path().join("w");
        std::fs::create_dir_all(&dir).unwrap();
        let mut app = App::test_app_in_jars(dir, &tmp);
        let mut jar = capture_in_fake_jar(&mut app);
        let (signals, reading) = queue_behind_a_held_jar(&app, &mut jar);
        let done = Arc::new(AtomicBool::new(false));
        let reader = read_once_closing(signals, reading, Arc::clone(&done));
        let saved = app
            .save_released(crate::handover_fault::Point::DetachSaved)
            .expect("the session saved as released");
        app.release_jars(saved, crate::handover_fault::Point::DetachReleased);
        done.store(true, Ordering::Release);
        reader.join().unwrap();
        let got = jar.rest();
        let missing = missing(&got);
        assert!(
            missing.is_empty(),
            "a detach let the jar go without what spyc had queued for it: {missing:?} never \
             came; the jar got {:?}",
            kinds(&got)
        );
    });
}

/// A quit has written what spyc queued for each jar by the time it is done:
/// the process ends then, and its outbox with it, as the link's end here
/// stands for.
#[test]
fn a_quit_is_done_once_what_spyc_queued_for_each_jar_is_written() {
    let tmp = short_dir();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let dir = tmp.path().join("w");
        std::fs::create_dir_all(&dir).unwrap();
        let mut app = App::test_app_in_jars(dir, &tmp);
        let mut jar = capture_in_fake_jar(&mut app);
        let (signals, reading) = queue_behind_a_held_jar(&app, &mut jar);
        let done = Arc::new(AtomicBool::new(false));
        let reader = read_once_closing(signals.clone(), reading, Arc::clone(&done));
        app.quit_now();
        app.run_teardown();
        // The process ends here, and every connection with it.
        signals.sever();
        done.store(true, Ordering::Release);
        reader.join().unwrap();
        let got = jar.rest();
        let missing = missing(&got);
        assert!(
            missing.is_empty(),
            "spyc quit with what it had queued for its jar unwritten, lost as the process \
             ends: {missing:?} never came; the jar got {:?}",
            kinds(&got)
        );
    });
}

/// A detach lets a task's jar go with what spyc queued for it written, as it
/// does a tab's and the capture's.
#[test]
fn a_detach_lets_a_tasks_jar_go_with_what_spyc_queued_for_it() {
    let tmp = short_dir();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let dir = tmp.path().join("w");
        std::fs::create_dir_all(&dir).unwrap();
        let mut app = App::test_app_in_jars(dir, &tmp);
        let mut jar = capture_in_fake_jar(&mut app);
        let (signals, reading) = queue_behind_a_held_jar(&app, &mut jar);
        app.background_capture();
        assert!(
            app.runtime.pending_capture.is_none() && !app.runtime.background_tasks.tasks.is_empty(),
            "premise: the capture became a task"
        );
        let done = Arc::new(AtomicBool::new(false));
        let reader = read_once_closing(signals, reading, Arc::clone(&done));
        let saved = app
            .save_released(crate::handover_fault::Point::DetachSaved)
            .expect("the session saved as released");
        app.release_jars(saved, crate::handover_fault::Point::DetachReleased);
        done.store(true, Ordering::Release);
        reader.join().unwrap();
        let got = jar.rest();
        let missing = missing(&got);
        assert!(
            missing.is_empty(),
            "a detach let a task's jar go without what spyc had queued for it: {missing:?} \
             never came; the jar got {:?}",
            kinds(&got)
        );
    });
}

/// #1928: a detach sends the second jar it lets go what spyc queued for it,
/// as it does the first: a task's, then the capture's.
#[test]
fn a_detach_lets_its_second_jar_go_with_what_spyc_queued_for_it() {
    let tmp = short_dir();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let dir = tmp.path().join("w");
        std::fs::create_dir_all(&dir).unwrap();
        let mut app = App::test_app_in_jars(dir, &tmp);
        let done = Arc::new(AtomicBool::new(false));
        let mut task = capture_in_fake_jar(&mut app);
        let (signals, reading) = queue_behind_a_held_jar(&app, &mut task);
        let task_reader = read_once_closing(signals, reading, Arc::clone(&done));
        app.background_capture();
        let mut capture = capture_in_fake_jar(&mut app);
        let (signals, reading) = queue_behind_a_held_jar(&app, &mut capture);
        let capture_reader = read_once_closing(signals, reading, Arc::clone(&done));
        let saved = app
            .save_released(crate::handover_fault::Point::DetachSaved)
            .expect("the session saved as released");
        app.release_jars(saved, crate::handover_fault::Point::DetachReleased);
        done.store(true, Ordering::Release);
        task_reader.join().unwrap();
        capture_reader.join().unwrap();
        for (which, jar) in [
            ("first, the task's,", task),
            ("second, the capture's,", capture),
        ] {
            let got = jar.rest();
            let missing = missing(&got);
            assert!(
                missing.is_empty(),
                "the {which} jar went without what spyc had queued for it: {missing:?} never \
                 came; the jar got {:?}",
                kinds(&got)
            );
        }
    });
}

/// `spyc/release` (`:attach project` in another spyc) answers before any
/// jar is waited on or let go, though a jar reads nothing: the asker waits
/// only so long for the answer. The quit that follows sends the jar what
/// spyc queued for it, then lets it go.
#[test]
fn a_release_answers_before_its_jars_are_sent_their_queues_then_sends_them() {
    let tmp = short_dir();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let dir = tmp.path().join("w");
        std::fs::create_dir_all(&dir).unwrap();
        let mut app = App::test_app_in_jars(dir, &tmp);
        let mut jar = capture_in_fake_jar(&mut app);
        let (signals, reading) = queue_behind_a_held_jar(&app, &mut jar);
        let answer = app.release_session(crate::mcp_cmd::ReleaseAnswer::written());
        assert!(
            matches!(answer, crate::mcp_cmd::McpResponse::Ok { .. }),
            "premise: the release was taken: {answer:?}"
        );
        assert!(
            !signals.closing(),
            "the release answered only once it had closed the jar's connection, which waits on \
             a jar that reads nothing"
        );
        let done = Arc::new(AtomicBool::new(false));
        let reader = read_once_closing(signals.clone(), reading, Arc::clone(&done));
        app.run_teardown();
        // The process ends here, and every connection with it.
        signals.sever();
        done.store(true, Ordering::Release);
        reader.join().unwrap();
        let got = jar.rest();
        let missing = missing(&got);
        assert!(
            missing.is_empty(),
            "the quit after a release let the jar go without what spyc had queued for it: \
             {missing:?} never came; the jar got {:?}",
            kinds(&got)
        );
    });
}

/// A spyc that answers `spyc/release` and dies before its teardown still
/// lets its jars go: the process's end ends each connection, and the jar
/// runs on with no owner, its program still running, for the asker to take.
#[test]
fn a_spyc_that_dies_after_answering_a_release_still_lets_its_jars_go() {
    use super::jar_start::{built_jar, jar_app, jar_says, live_tab, tabs};
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        live_tab(&mut app, dir.path());
        let socket = tabs(&mut app)
            .active()
            .host
            .jar_socket()
            .expect("premise: the tab runs in a jar")
            .to_path_buf();
        let answer = app.release_session(crate::mcp_cmd::ReleaseAnswer::written());
        assert!(
            matches!(answer, crate::mcp_cmd::McpResponse::Ok { .. }),
            "premise: the release was taken: {answer:?}"
        );
        // It dies here: no teardown, and the kernel ends each connection.
        for tab in tabs(&mut app).tabs() {
            tab.pane.host.sever_jar();
        }
        std::mem::forget(app);
        crate::patience::until_seen(
            "the jar to hear its owner go",
            std::time::Duration::from_millis(20),
            || jar_says(&socket, "owner").is_some_and(|o| o.starts_with("none")),
            || format!("its owner: {:?}", jar_says(&socket, "owner")),
        );
        assert_eq!(
            jar_says(&socket, "exit"),
            None,
            "the tab's program ended with the spyc that died"
        );
    });
}

/// The send pass says what a jar never took, by kind: here a jar gone with
/// spyc's queue for it unread.
#[test]
fn the_send_pass_says_what_a_gone_jar_never_took() {
    let tmp = short_dir();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let dir = tmp.path().join("w");
        std::fs::create_dir_all(&dir).unwrap();
        let mut app = App::test_app_in_jars(dir, &tmp);
        let mut jar = capture_in_fake_jar(&mut app);
        let (_signals, _reading) = queue_behind_a_held_jar(&app, &mut jar);
        jar.vanish();
        let mut said = Vec::new();
        app.send_each_jar_its_queue(&mut said);
        let said = String::from_utf8(said).expect("what is said is text");
        assert!(
            said.lines()
                .any(|l| l.starts_with("spyc: the capture's jar never took")
                    && l.contains("word that its program's end was seen")),
            "nothing said of what the jar never took: {said:?}"
        );
    });
}

/// One deadline bounds the send pass, not one per jar: each jar's close is
/// handed the same instant, by a quit's pass and by a detach's.
#[test]
fn the_send_pass_waits_on_every_jar_under_one_deadline() {
    for detach in [false, true] {
        let tmp = short_dir();
        crate::state::with_state_root(&tmp.path().join("state"), || {
            let dir = tmp.path().join("w");
            std::fs::create_dir_all(&dir).unwrap();
            let mut app = App::test_app_in_jars(dir, &tmp);
            let _task_jar = capture_in_fake_jar(&mut app);
            app.background_capture();
            let _capture_jar = capture_in_fake_jar(&mut app);
            let task = (app.runtime.background_tasks.tasks.first())
                .and_then(|t| t.host.jar_signals())
                .expect("premise: a task runs in a jar");
            let capture = (app.runtime.pending_capture.as_ref())
                .and_then(|c| c.host.jar_signals())
                .expect("premise: the capture runs in a jar");
            if detach {
                let saved = app
                    .save_released(crate::handover_fault::Point::DetachSaved)
                    .expect("the session saved as released");
                app.release_jars(saved, crate::handover_fault::Point::DetachReleased);
            } else {
                app.send_each_jar_its_queue(&mut std::io::sink());
            }
            let (task, capture) = (task.closed_until(), capture.closed_until());
            assert!(
                task.is_some() && capture.is_some(),
                "premise: each jar's connection was closed (detach: {detach}): \
                 {task:?}, {capture:?}"
            );
            assert_eq!(
                task, capture,
                "each jar was handed a deadline of its own (detach: {detach}), so the pass can \
                 wait a stall per jar"
            );
        });
    }
}

/// Run in a process of its own by the test below, as `JAR_TEST_SAY` names:
/// a quit or a detach with the capture's jar gone, spyc's queue for it
/// unread, so the pass has a line to say on the process's standard error.
#[test]
#[ignore = "run in a process of its own: its standard error is read"]
fn a_lost_queue_is_said_alone() {
    let Ok(how) = std::env::var("JAR_TEST_SAY") else {
        return;
    };
    let tmp = short_dir();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let dir = tmp.path().join("w");
        std::fs::create_dir_all(&dir).unwrap();
        let mut app = App::test_app_in_jars(dir, &tmp);
        let mut jar = capture_in_fake_jar(&mut app);
        let (_signals, _reading) = queue_behind_a_held_jar(&app, &mut jar);
        jar.vanish();
        match how.as_str() {
            "quit" => {
                app.quit_now();
                app.run_teardown();
            }
            "detach" => {
                let saved = app
                    .save_released(crate::handover_fault::Point::DetachSaved)
                    .expect("the session saved as released");
                app.release_jars(saved, crate::handover_fault::Point::DetachReleased);
            }
            other => panic!("no hand-off {other:?} here"),
        }
    });
}

/// A quit and a detach say what a jar never took on spyc's standard error,
/// the run's log: each hands the pass the process's own, which only a
/// process of its own can read.
#[test]
fn a_quit_and_a_detach_say_on_standard_error_what_a_jar_never_took() {
    use crate::fork_lock::Fork as _;
    for how in ["quit", "detach"] {
        let mut child = std::process::Command::new(std::env::current_exe().unwrap());
        child
            .args([
                "--exact",
                "app::harness_tests::jar_queue::a_lost_queue_is_said_alone",
                "--ignored",
                "--nocapture",
                "--test-threads=1",
            ])
            .env("JAR_TEST_SAY", how);
        let out = crate::test_jars::in_this_slot(&mut child)
            .fork_output()
            .unwrap();
        let (stdout, stderr) = (
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr),
        );
        assert!(
            stdout.contains("1 passed"),
            "premise: the {how} ran in a process of its own: {stdout}{stderr}"
        );
        assert!(
            stderr
                .lines()
                .any(|l| l.starts_with("spyc: the capture's jar never took")
                    && l.contains("word that its program's end was seen")),
            "a {how} didn't say on standard error what the jar never took: {stderr:?}"
        );
    }
}

/// Wait until the capture's program is seen to have exited.
fn until_exited(app: &mut App) {
    let host = &mut (app.runtime.pending_capture.as_mut())
        .expect("premise: the capture runs")
        .host;
    crate::patience::until(
        "the program's exit to be in",
        std::time::Duration::from_millis(10),
        || matches!(host.child.try_wait(), Ok(Some(_))),
    );
}

/// #2498: a jar whose program has ended is told nothing more: a tab's new
/// label, name or project is nothing to it, and counted as lost it reads like
/// lost work.
#[test]
fn a_jar_whose_program_ended_is_told_nothing_more() {
    let tmp = short_dir();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let dir = tmp.path().join("w");
        std::fs::create_dir_all(&dir).unwrap();
        let mut app = App::test_app_in_jars(dir, &tmp);
        let mut jar = capture_in_fake_jar(&mut app);
        let host = &app.runtime.pending_capture.as_ref().unwrap().host;
        host.tell_jar(&[("name", "before")]);
        jar.send(&Msg::Exited {
            code: 0,
            signaled: false,
        });
        until_exited(&mut app);
        let host = &app.runtime.pending_capture.as_ref().unwrap().host;
        host.tell_jar(&[("name", "after")]);
        app.send_each_jar_its_queue(&mut std::io::sink());
        let got = jar.rest();
        let told: Vec<&str> = got
            .iter()
            .filter_map(|m| match m {
                Msg::SetInfo { key, value } if key == "name" => Some(value.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(told, ["before"], "{:?}", kinds(&got));
    });
}

/// #2498: an acknowledgement of its output, or an upgrade asked for, that a
/// jar never took is nothing lost, and the pass doesn't name it.
#[test]
fn the_send_pass_names_no_acknowledgement_or_upgrade_a_jar_never_took() {
    let tmp = short_dir();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let dir = tmp.path().join("w");
        std::fs::create_dir_all(&dir).unwrap();
        let mut app = App::test_app_in_jars(dir, &tmp);
        let mut jar = capture_in_fake_jar(&mut app);
        let (signals, reading) = {
            let reading = jar.hold();
            let host = &app.runtime.pending_capture.as_ref().unwrap().host;
            let filler = "x".repeat(1 << 20);
            for n in 0..FILLER {
                host.tell_jar(&[(format!("filler-{n}").as_str(), filler.as_str())]);
            }
            (host.jar_signals().unwrap(), reading)
        };
        jar.send(&Msg::Output {
            offset: 0,
            bytes: b"out".to_vec(),
        });
        let kind = |msg: &Msg| spyc_jar::proto::encode(msg)[4];
        let ack = kind(&Msg::Ack { offset: 0 });
        let upgrade = kind(&Msg::Upgrade {
            binary: "/x".into(),
        });
        let _ = signals.upgrade(
            std::path::Path::new("/x"),
            std::time::Duration::from_millis(1),
        );
        assert!(
            signals.queued_kinds().contains(&upgrade),
            "premise: the upgrade asked for waits in the queue"
        );
        crate::patience::until_seen(
            "spyc to queue its acknowledgement of the output",
            std::time::Duration::from_millis(10),
            || signals.queued_kinds().contains(&ack),
            || format!("queued: {:?}", signals.queued_kinds()),
        );
        jar.vanish();
        drop(reading);
        let mut said = Vec::new();
        app.send_each_jar_its_queue(&mut said);
        let said = String::from_utf8(said).expect("what is said is text");
        // The filler, names, and neither of the two.
        assert_eq!(said, "spyc: the capture's jar never took a new name\n");
    });
}
