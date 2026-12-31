//! What each pong of a jar answers, by its number.

use std::sync::PoisonError;
use std::sync::atomic::Ordering;

use super::link::{Link, RESTART_PING};

impl Link {
    /// A pong the jar sent: the restart's, one of the front's or of the
    /// input's, or the one behind a snapshot.
    pub(super) fn heard_pong(&self, n: u64) {
        if n == RESTART_PING {
            self.heard_answer();
        } else {
            self.heard_front_pong(n);
            self.input.pong(n);
            self.copies.answered(self.far.as_deref(), n);
        }
    }

    /// The jar answered the restart's ping: told under the exit's lock, which
    /// the restart waits on.
    fn heard_answer(&self) {
        let _exit = self.exit.lock().unwrap_or_else(PoisonError::into_inner);
        self.answered.store(true, Ordering::Release);
        self.exited.notify_all();
    }
}
