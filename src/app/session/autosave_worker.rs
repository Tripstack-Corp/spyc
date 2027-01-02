//! The debounced autosave's worker (#2101): it reads what the loop's draft
//! leaves open (`draft.rs`), then writes the save, which syncs. Each takes as
//! long as the disk does, and the loop reads no key meanwhile. So does reading the
//! other sessions' files, which a start's mark may have each save ask
//! (`start_mark::others_read_ahead`).
//!
//! One autosave is in flight at a time. A change due while one is waits for it
//! to land, whose wake brings [`App::settle_autosave`] round again. Every other
//! save, a quit's, a `^d`'s and a handover's among them, is waited for where it
//! is made, and starts only once the autosave in flight has landed
//! ([`App::finish_autosave`]). It syncs off the loop's thread too
//! (`sessions::save_aside`, #2549).

use std::path::PathBuf;
use std::time::{Duration, Instant};

use super::autosave::Next;
use crate::app::landing::spawn_worker;
use crate::app::{App, Wake};
use crate::pane::jar::start_mark;
use crate::state::sessions::{Manifest, OtherSaves};

/// An autosave that has ended: the session it put on disk and the other
/// sessions' files, read since for what that save says of each start's mark, or
/// why it put none there.
pub(in crate::app) type Autosaved = std::io::Result<(Manifest, Option<OtherSaves>)>;

/// The session as it was when no save on disk had what it holds.
pub(in crate::app) struct Unsaved {
    draft: super::draft::Draft,
    fingerprint: u64,
}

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
        let fingerprint = self.session_fingerprint();
        self.write_autosave(dir, Unsaved { draft, fingerprint });
        self.runtime.autosave.due = None;
        self.runtime.autosave.start_landed = false;
    }

    /// Write `session` on a worker, no other autosave being in flight.
    fn write_autosave(&mut self, dir: PathBuf, session: Unsaved) {
        let Unsaved { draft, fingerprint } = session;
        let tokens = start_mark::tokens_of(self.runtime.jar_place.as_ref());
        let landed = self
            .runtime
            .autosaves
            .sender_awaited(self.loop_waker(Wake::Autosave));
        spawn_worker(
            landed,
            move || {
                let manifest = draft.read();
                crate::pause::at_once_made("autosave.writing");
                crate::state::sessions::save_session_in(&dir, &manifest)?;
                let others = tokens.map(|dir| start_mark::others_read_ahead(&dir, manifest.id));
                Ok((manifest, others))
            },
            |why| Err(std::io::Error::other(why)),
        );
        self.runtime.autosave.writing = Some(fingerprint);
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
                Ok((manifest, others)) => {
                    self.note_saved(wrote);
                    self.runtime.autosave.next =
                        Some(if followed { Next::Rests } else { Next::Follows });
                    self.listed_beside(&manifest, others);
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

    /// The session as it is, for a crash's end to save (#2534), when it is in
    /// no save on disk yet: what changed since the autosave in flight began, or
    /// within its debounce, or what that autosave writes, as it may fail. Taken
    /// before that end lets any jar go, as a tab is then no longer as the user
    /// left it.
    pub(in crate::app) fn take_unsaved(&mut self) -> Option<Unsaved> {
        let writing = self.runtime.autosave.writing;
        let fingerprint = self.unsaved().or(writing)?;
        if self.autosave_held() {
            return None;
        }
        let draft = self.draft_unwaited();
        Some(Unsaved { draft, fingerprint })
    }

    /// [`Self::finish_autosave`], for a crash's end (#2534), then `unsaved`
    /// written too, unless that autosave put it on disk. Given up after `most`
    /// for both: spyc has no terminal left to say that it waits, and one held by
    /// a disk that never answers would read as running its session.
    pub(in crate::app) fn finish_saving_within(
        &mut self,
        unsaved: Option<Unsaved>,
        most: Duration,
    ) {
        let until = Instant::now() + most;
        self.finish_autosave_until(until);
        // One given up may still land, over what is written here.
        if self.autosave_in_flight() {
            return;
        }
        if let Some(unsaved) = unsaved
            && self.runtime.autosave.lacks(unsaved.fingerprint)
            && let Some(dir) = crate::state::sessions::sessions_dir()
        {
            self.write_autosave(dir, unsaved);
            self.finish_autosave_until(until);
        }
    }

    fn finish_autosave_until(&mut self, until: Instant) {
        while self.autosave_in_flight() {
            let left = until.saturating_duration_since(Instant::now());
            if !self.runtime.autosaves.wait(left) {
                self.state
                    .note_event("the last autosave may not have been written");
                return;
            }
            self.apply_autosaves();
        }
    }
}
