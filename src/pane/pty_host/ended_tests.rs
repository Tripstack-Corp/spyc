//! A host whose program runs on a PTY of spyc's own, ended while nothing
//! takes the program's output: at a quit the loop that took a task's has
//! stopped. macOS holds a program in its exit until its terminal's output is
//! read, so a host that stopped reading would wait for that exit for ever.
//! Linux lets it go, so here a program prints before it exits.

use std::time::Duration;

use super::{PtyHost, PtySpec, stray_tests::spec};
use crate::patience::{HANG_GUARD, until_seen};

/// `command` on a PTY of spyc's, once it has printed `first`.
fn started(command: &str, first: &str) -> PtyHost {
    let mut host = PtyHost::spawn(PtySpec {
        command,
        exec_replace: true,
        ..spec()
    })
    .expect("start the program on a PTY");
    let printed = std::cell::RefCell::new(String::new());
    until_seen(
        "the program's first output",
        Duration::from_millis(10),
        || {
            host.drain(|b| printed.borrow_mut().push_str(&String::from_utf8_lossy(b)));
            printed.borrow().contains(first)
        },
        || format!("{:?}", printed.borrow()),
    );
    host
}

/// Asked to end, the program prints more than the channel and its terminal
/// hold before it writes its file and exits: only a host that reads on
/// brings it there.
#[test]
fn a_host_being_ended_reads_its_program_to_its_end() {
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("printed");
    let program = crate::test_programs::prints_much_when_asked_to_end(&out);
    let mut host = started(&program, "READY");
    host.shutdown(HANG_GUARD);
    assert!(
        out.exists(),
        "the program stood at its terminal, whose output nothing read, until it was killed: {:?}",
        host.exit_status
    );
    assert_eq!(
        host.exit_status
            .as_ref()
            .map(portable_pty::ExitStatus::exit_code),
        Some(7)
    );
}

/// Once the program has ended the host reads no more: what a job the program
/// left still prints meets a closed terminal when the host goes, as it did
/// before a host read on, and no thread reads it for the rest of spyc's run.
#[test]
fn a_host_that_has_ended_reads_nothing_its_program_left() {
    let dir = tempfile::tempdir().unwrap();
    let program = crate::test_programs::leaves_a_job_printing(dir.path());
    let mut host = started(&program, "0000");
    host.shutdown(HANG_GUARD);
    drop(host);
    until_seen(
        "the job's terminal to close",
        Duration::from_millis(10),
        || dir.path().join("unread").exists(),
        || "its output is still read".to_string(),
    );
}
