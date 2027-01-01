//! A program that runs as another user, as a tab's whose command is `sudo …`
//! does, runs all the same: a signal is refused, which isn't an end. Pid 1
//! stands in for it, another user's on every system; nothing here starts one.

use super::{Exact, Saved, Start, left_of_exactly, read_of, saved_exactly, signalable};
use crate::pane::jar::JarProcess;
use crate::running::Signalable;

/// Pid 1 as a record names a program that it is. `None` for root on macOS, whose
/// own it is: there is no other user's process to name there.
pub fn others_program() -> Option<JarProcess> {
    if signalable(1) != Signalable::NotPermitted {
        return None;
    }
    let read = read_of(1);
    let (started, exact) = match read.start {
        Start::At(started) => (started, read.exact),
        // Nothing to compare: as saved while it was still this user's.
        _ => (crate::sysinfo::epoch_secs(), Exact::NONE),
    };
    Some(JarProcess {
        pid: 1,
        started,
        exact,
    })
}

/// [`others_program`]'s pid as a record names a program that had it before:
/// one of this boot, that started at another moment.
pub fn earlier_program_of_its_pid() -> Option<JarProcess> {
    let now = others_program()?;
    let exact = Exact {
        start_ticks: now.exact.start_ticks.map(|ticks| ticks + 360_000),
        start_us: now.exact.start_us.map(|us| us + 3_600_000_000),
        ..now.exact
    };
    Some(JarProcess {
        started: now.started + 3_600,
        exact,
        ..now
    })
}

/// Another user's program that runs as saved is counted, so a start beside it
/// is refused; so is one whose record has no exact start.
#[test]
fn another_users_program_that_runs_is_counted() {
    let Some(program) = others_program() else {
        return;
    };
    for exact in [program.exact, Exact::NONE] {
        let left = left_of_exactly(program.pid, program.started, exact);
        assert!(
            left.pids.contains(&1),
            "{exact:?}: a second would start: {left:?}"
        );
    }
}

/// A pid another user's process has since is no program of a tab's: the start
/// decides, and the tab starts again.
#[test]
fn a_pid_another_users_process_took_is_no_program() {
    let Some(program) = earlier_program_of_its_pid() else {
        return;
    };
    for exact in [program.exact, Exact::NONE] {
        let left = left_of_exactly(program.pid, program.started, exact);
        assert!(left.is_empty(), "{exact:?}: {left:?}");
    }
}

/// A jar is never another user's, so a jar's or a spyc's record that names such
/// a pid names none that runs.
#[test]
fn a_jars_record_is_never_another_users_process() {
    let Some(program) = others_program() else {
        return;
    };
    let judged = saved_exactly(program.pid, program.started, program.exact);
    assert_eq!(judged, Saved::NotOurs);
    assert!(!crate::pane::jar::runs(program));
}

/// Another user's process has a start that reads, on macOS too: without it a
/// pid used again couldn't be told from the program saved.
#[test]
fn the_start_of_another_users_process_reads() {
    if others_program().is_none() {
        return;
    }
    let read = read_of(1);
    let Start::At(started) = read.start else {
        panic!("{read:?}");
    };
    assert!(started <= crate::sysinfo::epoch_secs(), "{started}");
    assert!(!read.exact.is_unread(), "{read:?}");
}

/// Only no such group is a group gone: one whose processes are all another
/// user's refuses the signal, and `/proc` may show none of them (`hidepid`,
/// #2533).
#[test]
fn a_group_that_refuses_a_signal_is_there() {
    use super::looks::group_is_there;
    use rustix::io::Errno;
    assert!(group_is_there(Ok(())));
    assert!(group_is_there(Err(Errno::PERM)));
    assert!(!group_is_there(Err(Errno::SRCH)));
}
