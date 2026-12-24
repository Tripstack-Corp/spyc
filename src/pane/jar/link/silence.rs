//! How long the jar has been silent, for the reader of its frames: when the
//! reader asks it to answer, and when its tab says that it doesn't (C3).

use std::time::Duration;

use super::super::PING_EVERY;

/// How long the jar is silent before the reader pings it: past the answer to
/// the connection's own ping, which goes out each `PING_EVERY` spyc sends
/// nothing else (#2610).
const ASK_AFTER: Duration = PING_EVERY.saturating_add(Duration::from_millis(500));

/// How long after its own ping a jar that has sent nothing is shown as not
/// answering (C3): four of an idle owner's pings after it was last heard. It
/// decides only that label, which says no more than that: the connection
/// stays, and the jar's next frame clears it.
const ANSWER_DUE: Duration = PING_EVERY.saturating_mul(4).saturating_sub(ASK_AFTER);

/// When the jar last sent a frame, and when the reader's own ping went out
/// unanswered since, both counted from when the reader began.
pub(super) struct Silence {
    heard: Duration,
    asked: Option<Duration>,
}

impl Silence {
    pub(super) const fn since(now: Duration) -> Self {
        Self {
            heard: now,
            asked: None,
        }
    }

    /// The jar sent a frame.
    pub(super) const fn spoke(&mut self, now: Duration) {
        *self = Self::since(now);
    }

    /// Whether to ping the jar now: once in a silence.
    pub(super) fn ping_due(&mut self, now: Duration) -> bool {
        let due = self.asked.is_none() && now.saturating_sub(self.heard) >= ASK_AFTER;
        if due {
            self.asked = Some(now);
        }
        due
    }

    /// Whether the jar is shown as not answering.
    pub(super) fn overdue(&self, now: Duration) -> bool {
        self.asked
            .is_some_and(|at| now.saturating_sub(at) >= ANSWER_DUE)
    }

    /// How long until there is something to do about it, looked at after
    /// [`Self::ping_due`].
    pub(super) fn until_due(&self, now: Duration) -> Duration {
        let due = match self.asked {
            None => self.heard + ASK_AFTER,
            Some(at) if now < at + ANSWER_DUE => at + ANSWER_DUE,
            Some(_) => now + ANSWER_DUE,
        };
        due.saturating_sub(now)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// #2610: a quiet tab's connection already pings each `PING_EVERY`, and
    /// the reader's own ping came beside each. Ten of them answered in good
    /// time are no silence to ask about.
    #[test]
    fn a_jar_that_answers_the_connections_pings_is_asked_nothing_more() {
        let mut now = Duration::ZERO;
        let mut silence = Silence::since(now);
        let mut asked = 0;
        for _ping in 0..10 {
            now += PING_EVERY + Duration::from_millis(100);
            asked += u32::from(silence.ping_due(now));
            silence.spoke(now);
        }
        assert_eq!(asked, 0, "pings beside the connection's ten");
    }

    /// A jar that answers nothing is asked once, and shown as not answering
    /// after the same 8 s whoever asked it.
    #[test]
    fn a_silent_jar_is_asked_once_and_shown_after_eight_seconds() {
        let (mut now, mut asked) = (Duration::ZERO, 0);
        let mut silence = Silence::since(now);
        while !silence.overdue(now) {
            asked += u32::from(silence.ping_due(now));
            now += silence.until_due(now);
        }
        assert_eq!((asked, now), (1, PING_EVERY * 4));
        silence.spoke(now);
        assert!(!silence.overdue(now));
    }
}
