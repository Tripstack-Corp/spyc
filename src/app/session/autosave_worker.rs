//! The debounced autosave's worker (#2101): it reads what the loop's draft
//! leaves open (`draft.rs`), then writes the save, which syncs. Each takes as
//! long as the disk does, and the loop reads no key meanwhile.
//!
//! One autosave is in flight at a time. A change due while one is waits for it
//! to land, whose wake brings [`App::settle_autosave`] round again. Every other
//! save, a quit's, a `^d`'s and a handover's among them, is waited for where it
//! is made, and starts only once the autosave in flight has landed
//! ([`App::finish_autosave`]). It syncs off the loop's thread too
//! (`sessions::save_aside`, #2549).

use std::time::{Duration, Instant};

use super::autosave::Next;
use crate::app::landing::spawn_worker;
use crate::app::{App, Wake};
use crate::state::sessions::Manifest;

/// An autosave that has ended: the session it put on disk, or why it didn't.
pub(in crate::app) type Autosaved = std::io::Result<Manifest>;

impl App {
    /// Save the session on a worker. Nothing is due meanwhile until the
    /// session changes again.
    pub(super) fn start_autosave(&mut self) {
        if self.autosave_held() {
            return;
        }
        let Some(dir) = crate::state::sessions::sessions_dir() else {
            self.note_session_saved();
            return;
        };
        let draft = self.draft_manifest();
        let landed = self
            .runtime
            .autosaves
            .sender_awaited(self.loop_waker(Wake::Autosave));
        spawn_worker(
            landed,
            move || {
                let manifest = draft.read();
                crate::pause::at_once_made("autosave.writing");
                crate::state::sessions::save_session_in(&dir, &manifest).map(|()| manifest)
            },
            |why| Err(std::io::Error::other(why)),
        );
        self.runtime.autosave.writing = Some(self.session_fingerprint());
        self.runtime.autosave.due = None;
        self.runtime.autosave.start_landed = false;
    }

    pub(super) const fn autosave_in_flight(&self) -> bool {
        self.runtime.autosaves.awaited() > 0
    }

    /// Take in the autosave that landed: what it wrote is the session as last
    /// saved, or its failure is one to say and to try again (#2100).
    pub(in crate::app) fn apply_autosaves(&mut self) {
        for saved in self.runtime.autosaves.drain() {
            let writing = self.runtime.autosave.writing.take();
            let wrote = writing.unwrap_or_else(|| self.session_fingerprint());
            let followed = std::mem::take(&mut self.runtime.autosave.following);
            match saved {
                Ok(manifest) => {
                    self.note_saved(wrote);
                    self.runtime.autosave.next =
                        Some(if followed { Next::Rests } else { Next::Follows });
                    self.listed_in_a_save(&manifest);
                }
                Err(e) => self.note_autosave_failed(&e, wrote),
            }
        }
    }

    /// Wait for the autosave in flight, if one is, to reach the disk.
    //
    // SPYC-TRAP(session-saves-in-order): a save waited for first waits here,
    // or the older autosave could land over it.
    pub(in crate::app) fn finish_autosave(&mut self) {
        while self.autosave_in_flight() {
            self.runtime.autosaves.wait_for_one();
            self.apply_autosaves();
        }
    }

    /// [`Self::finish_autosave`], for a crash's end (#2534), given up after
    /// `most`: spyc has no terminal left to say that it waits, and one held by
    /// a disk that never answers would read as running its session.
    pub(in crate::app) fn finish_autosave_within(&mut self, most: Duration) {
        let until = Instant::now() + most;
        while self.autosave_in_flight() {
            let left = until.saturating_duration_since(Instant::now());
            if !self.runtime.autosaves.wait(left) {
                self.state
                    .note_event("the last autosave hadn't reached the disk as spyc ended");
                return;
            }
            self.apply_autosaves();
        }
    }
}
