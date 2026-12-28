//! How long a parser worker waits for its next event (#2610).

use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

use super::{PtyEvent, WorkerOpts};

/// How soon a worker looks again at work that waits on what no output tells:
/// a snapshot whose turn it isn't, or whose jar is behind.
pub(super) const LOOK_AGAIN: Duration = Duration::from_millis(50);

impl WorkerOpts {
    /// The process group in front as `bytes`, parsed next, were read, for output
    /// that may set a mode: from the jar, or asked of a PTY of spyc's own now.
    pub(super) fn in_front_of(&self, bytes: &[u8]) -> Option<u32> {
        if !bytes.contains(&0x1b) {
            return None;
        }
        match (&self.snapshots, &self.front) {
            (Some(jar), _) => jar.in_front(),
            (None, Some(front)) => front.group(),
            (None, None) => None,
        }
    }

    /// Wait for the next event, or until there is work no output brings: a
    /// snapshot due, or the end of an update `open` too long. With neither the
    /// wait has no end of its own, so a quiet tab wakes nothing (#2610); the
    /// worker's stop rings [`super::Bell`].
    pub(super) fn next_event(
        &self,
        rx: &Receiver<PtyEvent>,
        open: Option<Instant>,
    ) -> Result<PtyEvent, RecvTimeoutError> {
        let snapshot = (self.snapshots.as_ref()).and_then(|s| s.next_due(open.is_none()));
        let due = open.map(|t| t + self.sync_timeout).into_iter();
        let wait =
            (due.chain(snapshot).min()).map(|at| at.saturating_duration_since(Instant::now()));
        #[cfg(test)]
        (self.waits.lock())
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(wait);
        match wait {
            Some(wait) => rx.recv_timeout(wait),
            None => rx.recv().map_err(Into::into),
        }
    }
}

/// What a worker's test reads its waits from: `None` for one that only
/// output, or the worker's stop, ends.
#[cfg(test)]
pub(super) type Waits = std::sync::Arc<std::sync::Mutex<Vec<Option<Duration>>>>;
