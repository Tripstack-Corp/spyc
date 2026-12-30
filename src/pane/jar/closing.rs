//! A jar's connection closed once what spyc queued for it is written, and
//! what a test reads of its outbox meanwhile.

use std::time::{Duration, Instant};

use super::Signals;
use super::link::Link;

impl Link {
    /// End the connection, the output that was read answered, once all that is
    /// queued is written, or after `bound`; what wasn't, by kind.
    pub(super) fn close_and_wait(&self, bound: Duration) -> spyc_jar::client::Unsent {
        self.acks.ack_the_rest(&self.out);
        self.out.close_and_wait(bound)
    }
}

impl Signals {
    /// The bytes queued for the jar and not yet written.
    pub fn queued(&self) -> usize {
        self.0.out.queued()
    }

    /// The kind of each frame queued for the jar and not yet written.
    #[cfg(test)]
    pub fn queued_kinds(&self) -> Vec<u8> {
        self.0.out.queued_kinds()
    }

    /// Whether the connection has been told to end, written out or not.
    #[cfg(test)]
    pub fn closing(&self) -> bool {
        self.0.out.closing()
    }

    /// End the connection as the jar does when it lets spyc go.
    #[cfg(test)]
    pub fn lapse(&self) {
        self.0.out.cut();
    }

    /// Hold the reader once it has read the connection's end, before spyc can
    /// know of it, as a loaded machine may. [`super::fake::Reading::go_on`]
    /// lets it say so.
    #[cfg(test)]
    pub fn hold_end_note(&self) -> super::fake::Reading {
        self.0.end_note.set(true);
        self.0.end_note.clone()
    }

    /// End the connection once what spyc queued for the jar is written, or
    /// at `until`, a jar that stopped reading; what wasn't, by kind.
    pub fn close_and_wait(&self, until: Instant) -> spyc_jar::client::Unsent {
        #[cfg(test)]
        {
            *self
                .0
                .closed_until
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(until);
        }
        self.0
            .close_and_wait(until.saturating_duration_since(Instant::now()))
    }

    /// The deadline [`Self::close_and_wait`] was last handed.
    #[cfg(test)]
    pub fn closed_until(&self) -> Option<Instant> {
        *self
            .0
            .closed_until
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}
