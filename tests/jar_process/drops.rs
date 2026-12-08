//! A test's jar, dropped however the test ends, takes its program with it,
//! though the program ignores the hangup its terminal's end sends and the
//! test never learned its pid; and a jar whose test was killed, so dropped
//! nothing, ends itself and its program, as does one whose lifeline nothing held
//! when it looked, or isn't there.

use std::io::Read;
use std::panic::AssertUnwindSafe;
use std::path::{Path, PathBuf};

use super::*;
use crate::fork_lock::Fork;

/// The pid a program noted in `at`, once it has.
fn noted(at: &Path) -> u32 {
    let mut pid = None;
    eventually("the program to note its pid", || {
        pid = std::fs::read_to_string(at)
            .ok()
            .and_then(|s| s.trim().parse().ok());
        pid.is_some()
    });
    pid.expect("a pid noted")
}

#[test]
fn a_jar_dropped_mid_run_leaves_no_program_behind() {
    let marks = tempfile::tempdir().expect("tempdir");
    let at = marks.path().join("pid");
    let script = test_programs::outlives_its_terminal_noting_pid(&at, marks.path());
    let jar = Jar::start(&[], &sh(&script));
    let program = noted(&at);
    assert!(
        jar.program.is_none(),
        "premise: the test never learned the program's pid"
    );
    drop(jar);
    eventually("the program's end, its jar dropped", || !running(program));
}

#[test]
fn a_jar_dropped_by_a_panic_leaves_no_program_behind() {
    let marks = tempfile::tempdir().expect("tempdir");
    let at = marks.path().join("pid");
    let script = test_programs::outlives_its_terminal_noting_pid(&at, marks.path());
    let mut program = None;
    let failed = std::panic::catch_unwind(AssertUnwindSafe(|| {
        let _jar = Jar::start(&[], &sh(&script));
        program = Some(noted(&at));
        panic!("a test failing while its jar runs");
    }));
    assert!(failed.is_err(), "premise: the test failed");
    let program = program.expect("the program's pid");
    eventually("the program's end, its jar dropped by a panic", || {
        !running(program)
    });
}

/// The variable that makes [`a_killed_tests_helper`] do its part: the
/// directory it notes the pids in.
const HELPER_DIR: &str = "SPYC_TEST_HELPER_DIR";

/// Run by [`a_jar_ends_once_the_test_that_started_it_is_killed`] in a
/// process of its own: it starts a jar whose program ignores the hangup,
/// notes the jar's pid, and waits to be killed. Run alone, it does nothing.
#[test]
#[ignore = "a helper another test runs"]
fn a_killed_tests_helper() {
    let Some(dir) = std::env::var_os(HELPER_DIR).map(PathBuf::from) else {
        return;
    };
    let script = test_programs::outlives_its_terminal_noting_pid(&dir.join("pid"), &dir);
    // The shell execs the program, so the program is the jar's own child on
    // every `/bin/sh`. Ubuntu's dash keeps a `sh -c` running above its last
    // command, and a program below the jar's child is one its end may leave.
    let jar = Jar::start(&[], &sh(&format!("exec {script}")));
    std::fs::write(dir.join("jar"), jar.process.id().to_string()).expect("note the jar's pid");
    // Until killed: nothing writes to its input, nor closes it while it runs.
    let _ = std::io::stdin().read(&mut [0u8]);
    drop(jar);
}

/// The jar and the program a killed helper left, ended however the test
/// ends.
struct Left(u32, u32);

impl Drop for Left {
    fn drop(&mut self) {
        use rustix::process::{Pid, Signal, kill_process, kill_process_group};
        for pid in [self.0, self.1] {
            if let Some(pid) = i32::try_from(pid).ok().and_then(Pid::from_raw) {
                let _ = kill_process_group(pid, Signal::KILL);
                let _ = kill_process(pid, Signal::KILL);
            }
        }
    }
}

/// A test killed (`SIGKILL`, so no drop runs) while its jar runs: the jar
/// ends, and its program, which ignores the hangup, with it.
#[test]
fn a_jar_ends_once_the_test_that_started_it_is_killed() {
    let marks = tempfile::tempdir().expect("tempdir");
    let mut helper = test_jars::in_this_slot(&mut Command::new(
        std::env::current_exe().expect("this test binary"),
    ))
    .args([
        "--exact",
        "drops::a_killed_tests_helper",
        "--ignored",
        "--nocapture",
    ])
    .env(HELPER_DIR, marks.path())
    .stdin(Stdio::piped())
    .stdout(Stdio::null())
    .stderr(Stdio::null())
    .fork_spawn()
    .expect("start the helper");
    let jar = noted(&marks.path().join("jar"));
    let program = noted(&marks.path().join("pid"));
    let _left = Left(jar, program);
    helper.kill().expect("kill the helper");
    helper.wait().expect("reap the helper");
    eventually("the jar's end, its test killed", || !running(jar));
    eventually("the program's end, its test killed", || !running(program));
}

/// A jar given a lifeline that nothing held when it looked, its test gone
/// before the jar began to watch, ends.
#[test]
fn a_jar_whose_lifeline_nothing_holds_ends() {
    let marks = tempfile::tempdir().expect("tempdir");
    let fifo = marks.path().join("lifeline");
    let made = Command::new("mkfifo")
        .arg(&fifo)
        .fork_status()
        .expect("run mkfifo");
    assert!(made.success(), "premise: the FIFO is made");
    let mut jar = Jar::start_env(&[(test_jars::LIFELINE, &fifo)], &[], &sh("cat"));
    assert!(jar.ended(), "the jar ends, its lifeline held by nothing");
}

/// A jar given a lifeline that isn't there ends.
#[test]
fn a_jar_whose_lifeline_is_missing_ends() {
    let marks = tempfile::tempdir().expect("tempdir");
    let missing = marks.path().join("gone");
    let mut jar = Jar::start_env(&[(test_jars::LIFELINE, &missing)], &[], &sh("cat"));
    assert!(jar.ended(), "the jar ends, its lifeline missing");
}
