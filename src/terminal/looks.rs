//! When the input reader next looks at its terminal, and the bell that has it
//! look sooner (#2610). An idle reader waits for a key with no end: it wakes
//! nothing, and holds crossterm's reader lock, which only it takes.
//!
//! crossterm's wait ends on input or on the window's change alone, so the bell
//! is a window's change sent to spyc itself. A byte pushed into the terminal
//! would do it too, but it stays for the next reader to take as a key, and
//! `/dev/tty` can't be waited on beside a pipe of our own on macOS.

use std::time::{Duration, Instant};

use crossterm::event::Event;

/// How soon after an event the terminal is asked for what waits unread
/// ([`super::stranded`]).
const ONCE_HEARD: Duration = Duration::from_millis(10);

/// An idle reader's wait: any length does, since a key or the bell ends it.
const IDLE: Duration = Duration::from_secs(3600);

/// How long the reader waits for an event: until what it has `held` is to go,
/// or its wait for the replies `owed` ends, or it asks the terminal for more
/// after an event it `heard`.
pub fn wait(held: Option<Duration>, owed: Option<Duration>, heard: bool) -> Duration {
    let heard = heard.then_some(ONCE_HEARD);
    [held, owed, heard]
        .into_iter()
        .flatten()
        .min()
        .unwrap_or(IDLE)
}

/// Has the input reader look at what it was told: to park, or to stop.
#[derive(Default)]
pub struct Bell {
    rung: Option<Instant>,
}

impl Bell {
    /// How long one ring has to be heard. Another follows: crossterm takes the
    /// signal from its first look on, and one sent before is lost.
    const AGAIN: Duration = Duration::from_millis(10);

    /// Ring, unless it was just rung, and rest for a moment: called again
    /// until the reader answers.
    pub fn ring_then_rest(&mut self) {
        use rustix::process::{Signal, getpid, kill_process};
        if self.rung.is_none_or(|at| at.elapsed() >= Self::AGAIN) {
            self.rung = Some(Instant::now());
            let _ = kill_process(getpid(), Signal::WINCH);
        }
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// Whether a reader `told` to park or stop leaves `ev` out: a change of the
/// window is then the bell's, or one the loop finds for itself once it has the
/// terminal back (`App::follow_window`). No size is kept to tell them apart:
/// a change while a child has the terminal never reaches the reader, so one it
/// kept would be old.
pub const fn is_bell(ev: &Event, told: bool) -> bool {
    told && matches!(ev, Event::Resize(..))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terminal::reply_strings::{LATE_WAIT, Owed, ReplyStrings, Wait};

    /// With nothing held, no reply owed and nothing just heard, only a key or
    /// the bell ends the wait.
    #[test]
    fn an_idle_reader_waits_for_a_key_alone() {
        assert_eq!(wait(None, None, false), IDLE);
        assert!(IDLE >= Duration::from_secs(3600));
    }

    /// What is held goes on time, the replies' wait ends on time, and the
    /// terminal is asked again soon after an event.
    #[test]
    fn a_reader_with_something_due_looks_when_it_is_due() {
        let [soon, late] = [Duration::from_millis(3), Duration::from_secs(4)];
        assert_eq!(wait(Some(soon), Some(late), true), soon);
        assert_eq!(wait(Some(Duration::ZERO), None, false), Duration::ZERO);
        assert_eq!(wait(None, Some(late), true), ONCE_HEARD);
        assert_eq!(wait(None, Some(late), false), late);
    }

    /// Only a change of the window, and only to a reader told to park or stop,
    /// is the bell's.
    #[test]
    fn a_change_of_the_window_is_the_bells_once_a_reader_is_told() {
        let change = Event::Resize(80, 24);
        assert!(is_bell(&change, true));
        assert!(!is_bell(&change, false));
        assert!(!is_bell(&Event::FocusGained, true));
    }

    /// The replies' wait is due while it lasts, then never.
    #[test]
    fn the_wait_for_owed_replies_is_due_until_it_ends() {
        let (mut strings, mut owed) = (ReplyStrings::default(), Wait::default());
        assert_eq!(owed.remaining(Duration::ZERO), None);
        let posted = Duration::from_secs(1);
        owed.settle(&mut strings, Some(Owed::default()), posted);
        assert_eq!(
            owed.remaining(posted + LATE_WAIT / 4),
            Some(LATE_WAIT * 3 / 4)
        );
        assert_eq!(owed.remaining(posted + LATE_WAIT * 2), Some(Duration::ZERO));
        owed.settle(&mut strings, None, posted + LATE_WAIT);
        assert_eq!(owed.remaining(posted + LATE_WAIT), None);
    }
}
