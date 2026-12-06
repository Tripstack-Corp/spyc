//! A test's jar, dropped however the test ends, takes its program with it,
//! though the program ignores the hangup its terminal's end sends and the
//! test never learned its pid.

use std::panic::AssertUnwindSafe;
use std::path::Path;

use super::*;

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
