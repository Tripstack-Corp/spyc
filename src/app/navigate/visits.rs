//! The folders the user enters, written to `frecency.json` off the loop: the
//! disk may be slow, and no key waits for it (#2704).
//!
//! The list in memory (`state::Frecency`) is what `J` reads, so a folder is
//! offered at once. One write is under way at a time, each of the whole list. A
//! folder entered meanwhile is written as that one lands, whose wake brings
//! [`App::settle_visits`] round again. So this spyc's writes keep their order,
//! and between two spycs the one that wrote last still has the last word.
//!
//! A quit and a handover write what is left before the process goes
//! ([`App::finish_visits`]), a handover before the session is saved for the
//! spyc that takes it, which reads the list as it starts. A crash gives up
//! after a while.

use std::time::{Duration, Instant};

use crate::app::landing::{Landing, spawn_worker};
use crate::app::{App, Wake};
use crate::state::Frecency;

/// The writes of the list off the loop.
#[derive(Default)]
pub(in crate::app) struct VisitWrites {
    pub(in crate::app) landed: Landing<std::io::Result<()>>,
    /// Whether the last write failed: the next folder entered writes the whole
    /// list again, and so does the way out.
    failed: bool,
}

impl VisitWrites {
    /// Whether a write is under way.
    pub(in crate::app) const fn under_way(&self) -> bool {
        self.landed.awaited() > 0
    }

    fn take_in(&mut self) {
        if let Some(written) = self.landed.latest() {
            self.failed = written.is_err();
        }
    }
}

impl App {
    /// Write the list on a worker if a folder was entered since the last write
    /// began, once that one has landed.
    pub(in crate::app) fn settle_visits(&mut self) {
        self.runtime.visits.take_in();
        if self.runtime.visits.under_way() {
            return;
        }
        let Some(list) = self.state.frecency.take_unsaved() else {
            return;
        };
        let Some(path) = Frecency::disk_path() else {
            return;
        };
        let landed = self
            .runtime
            .visits
            .landed
            .sender_awaited(self.loop_waker(Wake::Visits));
        spawn_worker(
            landed,
            move || list.save(&path),
            |why| Err(std::io::Error::other(why)),
        );
    }

    /// Have every folder entered so far in the file before this returns.
    pub(in crate::app) fn finish_visits(&mut self) {
        while self.runtime.visits.under_way() {
            self.runtime.visits.landed.wait_for_one();
            self.runtime.visits.take_in();
        }
        let unsaved = self.state.frecency.take_unsaved().is_some();
        if (unsaved || self.runtime.visits.failed)
            && let Some(path) = Frecency::disk_path()
        {
            self.runtime.visits.failed = self.state.frecency.save(&path).is_err();
        }
    }

    /// [`Self::finish_visits`], for a crash's end, given up after `most`, as
    /// `App::finish_autosave_within` is.
    pub(in crate::app) fn finish_visits_within(&mut self, most: Duration) {
        let until = Instant::now() + most;
        self.settle_visits();
        while self.runtime.visits.under_way() {
            let left = until.saturating_duration_since(Instant::now());
            if !self.runtime.visits.landed.wait(left) {
                return;
            }
            self.settle_visits();
        }
    }
}
