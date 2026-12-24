//! When the input reader next looks at its terminal (#2610).

use std::time::Duration;

/// How soon after an event the terminal is asked for what waits unread
/// ([`super::stranded`]).
const ONCE_HEARD: Duration = Duration::from_millis(10);

/// An idle reader's wait: any length does, since a key or the bell ends it.
#[cfg(test)]
const IDLE: Duration = Duration::from_secs(3600);

/// How long the reader waits for an event: until what it has `held` is to go,
/// or its wait for the replies `owed` ends, or it asks the terminal for more
/// after an event it `heard`.
pub fn wait(held: Option<Duration>, _owed: Option<Duration>, _heard: bool) -> Duration {
    held.map_or(ONCE_HEARD, |w| w.min(ONCE_HEARD))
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
