//! An `ssh` asked something that it answers by itself, connecting to nothing:
//! `-G` ([`super::address`]) and `-V` ([`super::may_know`]).
//!
//! It may hang all the same: a `Match exec` of the user's configuration runs a
//! program, and a wrapper of the user's named `ssh` may do anything. So it has a
//! limit of time, and is ended at it, once nobody wants its answer, or as spyc ends
//! ([`end_all`]), each time with what it runs.

use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use super::own_session::{NoPlace, Place};

/// How often it is looked at.
const POLL: Duration = Duration::from_millis(10);

/// What came of asking.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Answer {
    /// It ended, with this exit code where no signal ended it.
    Ended(Option<i32>),
    /// It hadn't ended in its time, and was ended.
    TooLong,
    /// Nobody wanted its answer any more, or spyc is ending: it was ended, or never
    /// started.
    GivenUp,
    /// It couldn't be started.
    NotRun,
    /// There was no place for it: spyc has as many connections as it keeps.
    Full,
}

/// Run `command`, an `ssh` in a session of its own, for `wait` at most and until
/// `given_up` says so.
pub(super) fn ask(mut command: Command, wait: Duration, given_up: &dyn Fn() -> bool) -> Answer {
    let Some(_counted) = Asking::one_more() else {
        return Answer::GivenUp;
    };
    // A master's place, so that a signal that ends spyc ends this too.
    let place = match Place::take() {
        Ok(place) => place,
        Err(NoPlace::Full) => return Answer::Full,
        Err(NoPlace::Ending) => return Answer::GivenUp,
    };
    place.starts(&mut command);
    let Ok(child) = crate::fork_lock::forking(|| command.spawn()) else {
        return Answer::NotRun;
    };
    let asking = place.lead(child);
    let until = Instant::now() + wait;
    let answer = loop {
        if !asking.alive() {
            break Answer::Ended(asking.exited());
        }
        if ENDING.load(Ordering::SeqCst) || given_up() {
            break Answer::GivenUp;
        }
        if Instant::now() >= until {
            break Answer::TooLong;
        }
        std::thread::sleep(POLL);
    };
    asking.end();
    answer
}

/// Set as spyc ends: none starts after it, and those that run are ended.
static ENDING: AtomicBool = AtomicBool::new(false);
/// How many run or are about to.
static ASKING: AtomicUsize = AtomicUsize::new(0);
/// How long spyc's end waits for them: longer than one that won't go is given
/// before it is killed (`own_session`).
const END_WAIT: Duration = Duration::from_secs(3);

/// End every one that still runs, with what it runs, as spyc ends. The worker
/// that asked ends each.
pub fn end_all() {
    ENDING.store(true, Ordering::SeqCst);
    let until = Instant::now() + END_WAIT;
    while ASKING.load(Ordering::SeqCst) > 0 && Instant::now() < until {
        std::thread::sleep(POLL);
    }
}

/// One counted in [`ASKING`], until this drops.
struct Asking;

impl Asking {
    /// `None` once spyc is ending. Counted before that is looked at, as
    /// [`end_all`] looks at the count once it is set: one of the two sees the other.
    fn one_more() -> Option<Self> {
        ASKING.fetch_add(1, Ordering::SeqCst);
        let counted = Self;
        (!ENDING.load(Ordering::SeqCst)).then_some(counted)
    }
}

impl Drop for Asking {
    fn drop(&mut self) {
        ASKING.fetch_sub(1, Ordering::SeqCst);
    }
}
