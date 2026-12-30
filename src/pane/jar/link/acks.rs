//! When a jar is told how far its output has been read: at once when it was
//! last told a while ago, and otherwise once for several pieces (#2834). Each
//! answer is a packet over the link to a jar on another host, and for any jar
//! a wake-up of the outbox's thread here and of the jar.

use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use spyc_jar::client::Outbox;
use spyc_jar::proto::Msg;

/// The least time between two answers to output that comes in small pieces.
/// It only paces them. What is left unanswered sets no timer of its own: it
/// goes at the reader's first wake-up past it, and there always is one, the
/// pong of the connection's own ping or the end of its wait (`silence`).
const EVERY: Duration = Duration::from_secs(1);

/// The most left unanswered: well under the window of any jar spyc starts, at
/// which a jar stops reading its program.
const AT_MOST: u64 = 16 << 10;

/// How far the output has been read, and how far the jar has been told.
/// Times are counted from when the reader began.
#[derive(Default)]
pub(in crate::pane::jar) struct Acks(Mutex<Told>);

#[derive(Default)]
struct Told {
    read: u64,
    /// The offset last answered, and when; `None` before the first answer.
    told: Option<(u64, Duration)>,
}

impl Told {
    /// Whether there is output to answer, and it is time at `now`.
    fn due(&self, now: Duration) -> bool {
        self.told.is_some_and(|(through, at)| {
            self.read.saturating_sub(through) >= AT_MOST
                || self.read > through && now.saturating_sub(at) >= EVERY
        })
    }

    /// Answer all that was read. Called under the lock, so an answer never
    /// follows a later one.
    fn ack_all(&mut self, now: Duration, out: &Outbox) {
        let _ = out.send(&Msg::Ack { offset: self.read });
        self.told = Some((self.read, now));
    }
}

impl Acks {
    /// The output is read through `end`.
    pub(in crate::pane::jar) fn read_through(&self, end: u64, now: Duration, out: &Outbox) {
        let mut st = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        st.read = end;
        if st.told.is_none() || st.due(now) {
            st.ack_all(now, out);
        }
    }

    /// Answer what earlier pieces left, if it is time.
    pub(in crate::pane::jar) fn ack_if_due(&self, now: Duration, out: &Outbox) {
        let mut st = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if st.due(now) {
            st.ack_all(now, out);
        }
    }

    /// Answer all that was read, whatever the time: another frame goes now,
    /// or the connection is about to end.
    pub(in crate::pane::jar) fn ack_the_rest(&self, out: &Outbox) {
        let mut st = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((through, at)) = st.told
            && st.read > through
        {
            st.ack_all(at, out);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A flood waits for no clock: 16 KiB is answered in the very moment of
    /// the answer before it, and a byte less isn't until a second later.
    #[test]
    fn a_flood_is_answered_without_a_wait() {
        let now = Duration::from_secs(5);
        let read = |read| Told {
            read,
            told: Some((100, now)),
        };
        assert!(read(100 + AT_MOST).due(now));
        assert!(!read(100 + AT_MOST - 1).due(now));
        assert!(read(100 + AT_MOST - 1).due(now + EVERY));
        assert!(!read(100).due(now + EVERY), "nothing is left to answer");
    }
}
