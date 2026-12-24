//! When the input reader next looks at its terminal, and the bell that has it
//! look sooner (#2610). An idle reader waits for a key with no end: it wakes
//! nothing, and holds crossterm's reader lock, which only it takes.
//!
//! crossterm's wait ends on input or on the window's change alone, so the bell
//! is a window's change sent to spyc itself. A byte pushed into the terminal
//! would do it too, but it stays for the next reader to take as a key, and
//! `/dev/tty` can't be waited on beside a pipe of our own on macOS.

use std::cell::Cell;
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

/// The window's size as the reader last heard it.
pub struct Size(Cell<Option<(u16, u16)>>);

impl Size {
    pub fn now() -> Self {
        Self(Cell::new(crossterm::terminal::size().ok()))
    }

    /// Whether `ev` is the bell's, read by a reader `told` to park or stop:
    /// a change of the window to the size it had.
    pub fn is_bell(&self, ev: &Event, told: bool) -> bool {
        let Event::Resize(cols, rows) = *ev else {
            return false;
        };
        let before = self.0.get();
        self.0.set(Some((cols, rows)));
        told && before == Some((cols, rows))
    }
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

    /// The bell's change is no change of the window; a real one, or any that
    /// comes to a reader told nothing, is passed on.
    #[test]
    fn only_a_change_to_the_same_size_that_was_asked_for_is_the_bells() {
        let size = Size(Cell::new(Some((80, 24))));
        let change = |cols| Event::Resize(cols, 24);
        assert!(size.is_bell(&change(80), true));
        assert!(!size.is_bell(&change(80), false));
        assert!(!size.is_bell(&change(90), true));
        assert!(size.is_bell(&change(90), true));
        assert!(!size.is_bell(&Event::FocusGained, true));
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
