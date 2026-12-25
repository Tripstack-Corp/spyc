//! [`crate::running`]'s pure half: what a `stat` line says.

use crate::running::{
    Signalable, runs, signalable, signalable_by, stat_first_thread_ended, stat_has_ended,
};

/// The state is read after the name's closing parenthesis, whatever the name
/// holds. Only a zombie's or a dead process's says it has ended, and only
/// with no other thread left; one stopped, traced or waiting on a disk runs.
#[test]
fn a_stat_line_says_a_process_ended_by_its_state_and_its_threads() {
    let line = |name: &str, state: &str, threads: u32| {
        format!(
            "41 ({name}) {state} 1 41 41 0 -1 4194304 90 0 0 0 1 2 0 0 20 0 {threads} 0 5150 0 0"
        )
    };
    for state in ["Z", "X", "x"] {
        for threads in [0, 1] {
            assert!(stat_has_ended(&line("sh", state, threads)), "{state}");
            assert!(stat_has_ended(&line("a) R 1 (b", state, threads)));
        }
        assert!(
            !stat_has_ended(&line("sh", state, 2)),
            "{state}, another thread running"
        );
        assert!(stat_first_thread_ended(&line("a) R 1 (b", state, 2)));
    }
    for state in ["R", "S", "D", "T", "t", "I"] {
        assert!(!stat_has_ended(&line("sh", state, 1)), "{state}");
        assert!(!stat_has_ended(&line("a) Z 1 (b", state, 1)), "{state}");
        assert!(!stat_first_thread_ended(&line("a) Z 1 (b", state, 1)));
    }
    for unread in ["", "41", "41 (sh)", "41 (sh", "41 (sh) Z 1 41"] {
        assert!(!stat_has_ended(unread), "{unread:?} says nothing");
    }
}

/// A zombie reaped after `kill` found it, and before its state was read, has
/// no state left to read. It has gone, and isn't running by what `kill` said.
#[test]
fn a_zombie_reaped_before_its_state_is_read_has_gone() {
    for found in [Signalable::Yes, Signalable::NotPermitted] {
        let reaped = std::cell::Cell::new(false);
        let kill_says = || {
            if reaped.get() {
                Signalable::NoSuchProcess
            } else {
                found
            }
        };
        let state_unread = || {
            reaped.set(true);
            false
        };
        assert_eq!(
            signalable_by(kill_says, state_unread),
            Signalable::NoSuchProcess
        );
        // One still there whose state can't be read is as `kill` says.
        assert_eq!(signalable_by(|| found, || false), found);
        assert_eq!(signalable_by(|| found, || true), Signalable::NoSuchProcess);
    }
}

/// This process runs; a number no process can have names none.
#[test]
fn a_number_that_is_no_pid_names_no_process() {
    assert!(runs(std::process::id()));
    assert_eq!(signalable(0), Signalable::NoSuchProcess);
    assert_eq!(signalable(-1), Signalable::NoSuchProcess);
    assert_eq!(signalable(u32::MAX), Signalable::NoSuchProcess);
}
