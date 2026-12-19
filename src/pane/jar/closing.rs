//! A jar's connection closed once what spyc queued for it is written, and
//! what a test reads of its outbox meanwhile.

use std::time::Instant;

use super::Signals;

impl Signals {
    /// The bytes queued for the jar and not yet written.
    #[cfg(test)]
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
            .out
            .close_and_wait(until.saturating_duration_since(Instant::now()))
    }

    /// End the connection once what spyc queued for the jar is written,
    /// waiting for none of it: a test's owner letting its jar go.
    #[cfg(test)]
    pub fn close(&self) {
        self.0.out.close();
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
