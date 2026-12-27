//! A program an integration test writes starts when the test starts it,
//! whatever other tests in its binary start meanwhile (#1883).
// Helpers outside `#[test]` fns, where `.config/clippy.toml`'s test allowance stops.
#![allow(clippy::unwrap_used)]

use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::time::Duration;

use portable_pty::PtySize;

#[path = "../src/fork_lock.rs"]
mod fork_lock;
use fork_lock::{
    Fork, close_unforked, copy_program, openpty_unforked, pipe_unforked, pty_command, spawn_on,
};

/// Copies of a program made, each started at once.
const ROUNDS: usize = 40;
/// Threads starting programs on PTYs beside them, as other tests' spycs start.
const STARTERS: usize = 4;

/// Readers closed while other threads start programs by a bare name.
const CLOSED: usize = 200;

/// Programs started while another thread opens terminals.
const STARTED: usize = 300;

/// Ends this test program after 120 s unless told the test is done, a hang
/// guard and not a verdict: a start that never returns holds the fork lock,
/// and nothing else would end it.
fn end_if_stuck() -> mpsc::Sender<()> {
    let (done, stuck) = mpsc::channel();
    std::thread::spawn(move || {
        if stuck.recv_timeout(Duration::from_secs(120)) != Ok(()) {
            eprintln!("a test of tests/programs.rs was stuck or failed: its program ends here");
            std::process::exit(1);
        }
    });
    done
}

/// A reader a test has closed is gone, whatever other tests have just
/// started (#2561). macOS makes a process for each directory of `PATH` it
/// looks for a bare name in. One that finds no program there ends a moment
/// after the start has returned, and until then keeps a copy of every
/// descriptor.
#[test]
fn a_reader_a_test_closes_is_gone_while_other_tests_start_programs() {
    let done = end_if_stuck();
    let stop = Arc::new(AtomicBool::new(false));
    let starters: Vec<_> = (0..2 * STARTERS)
        .map(|_| {
            let stop = Arc::clone(&stop);
            std::thread::spawn(move || {
                while !stop.load(Ordering::Relaxed) {
                    Command::new(crate::fork_lock::tool("true"))
                        .fork_status()
                        .unwrap();
                }
            })
        })
        .collect();
    let read = (0..CLOSED)
        .filter(|_| {
            let (reader, mut writer) = pipe_unforked().unwrap();
            // Long enough for other threads to start programs meanwhile.
            std::thread::sleep(Duration::from_millis(5));
            close_unforked(reader);
            writer.write(b"x").is_ok()
        })
        .count();
    stop.store(true, Ordering::Relaxed);
    for starter in starters {
        starter.join().unwrap();
    }
    done.send(()).unwrap();
    assert_eq!(read, 0, "writes of {CLOSED} that found a closed reader");
}

/// A program a test starts holds no terminal that another test is opening: the
/// other would wait for its terminal's end for as long as the program lives.
#[test]
fn a_program_a_test_starts_holds_no_other_tests_terminal() {
    // Fails when a descriptor it wasn't handed is a terminal.
    let look: Vec<String> = (3..100).map(|fd| format!("[ ! -t {fd} ]")).collect();
    let look = look.join(" && ");
    let done = end_if_stuck();
    let stop = AtomicBool::new(false);
    let holders = std::thread::scope(|s| {
        s.spawn(|| {
            while !stop.load(Ordering::Relaxed) {
                drop(openpty_unforked(PtySize::default()).unwrap());
            }
        });
        let holds = |_: &usize| {
            let status = Command::new("/bin/sh").args(["-c", &look]).fork_status();
            !status.unwrap().success()
        };
        let holders = (0..STARTED).filter(holds).count();
        stop.store(true, Ordering::Relaxed);
        holders
    });
    done.send(()).unwrap();
    assert_eq!(holders, 0, "programs of {STARTED} that hold a terminal");
}

/// `true` on a PTY of its own, started as a test starts its spyc, and
/// reaped.
fn start_on_a_pty() {
    let pair = openpty_unforked(PtySize::default()).unwrap();
    let mut child = spawn_on(&*pair.slave, pty_command("true")).unwrap();
    drop(pair.slave);
    child.wait().unwrap();
}

/// Each copy of the jar's binary runs when started, while other threads start
/// programs: a process forked while the copy is open for writing holds it
/// open too, and Linux refuses to `exec` a file open for writing
/// (`ETXTBSY`). Started on a PTY the way the tests start spyc, that refusal
/// reads as a start whose program has already died.
#[test]
fn a_program_a_test_copies_runs_while_other_tests_start_theirs() {
    let dir = tempfile::tempdir().unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let starters: Vec<_> = (0..STARTERS)
        .map(|_| {
            let stop = Arc::clone(&stop);
            std::thread::spawn(move || {
                while !stop.load(Ordering::Relaxed) {
                    start_on_a_pty();
                }
            })
        })
        .collect();
    let built = Path::new(env!("CARGO_BIN_EXE_spyc-jar"));
    let failed: Vec<String> = (0..ROUNDS)
        .filter_map(|round| {
            let copy = dir.path().join(format!("jar-{round}"));
            copy_program(built, &copy).unwrap();
            let ran = Command::new(&copy)
                .arg("build-info")
                .stdin(Stdio::null())
                .fork_output();
            std::fs::remove_file(&copy).unwrap();
            match ran {
                Ok(out) if out.status.success() => None,
                other => Some(format!("copy {round}: {other:?}")),
            }
        })
        .collect();
    stop.store(true, Ordering::Relaxed);
    for starter in starters {
        starter.join().unwrap();
    }
    assert!(
        failed.is_empty(),
        "{} of {ROUNDS} copies didn't run:\n{}",
        failed.len(),
        failed.join("\n")
    );
}
