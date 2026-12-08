//! A program an integration test writes starts when the test starts it,
//! whatever other tests in its binary start meanwhile (#1883).
// Helpers outside `#[test]` fns, where `clippy.toml`'s test allowance stops.
#![allow(clippy::unwrap_used)]

use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use portable_pty::{CommandBuilder, PtySize, native_pty_system};

#[path = "../src/fork_lock.rs"]
mod fork_lock;
use fork_lock::{Fork, copy_program, forking};

/// Copies of a program made, each started at once.
const ROUNDS: usize = 40;
/// Threads starting programs on PTYs beside them, as other tests' spycs start.
const STARTERS: usize = 4;

/// `true` on a PTY of its own, started as a test starts its spyc, and
/// reaped.
fn start_on_a_pty() {
    let pair = native_pty_system().openpty(PtySize::default()).unwrap();
    let mut child = forking(|| pair.slave.spawn_command(CommandBuilder::new("true"))).unwrap();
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
