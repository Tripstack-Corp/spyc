//! The debounced autosave's write, on a worker of its own (#2101): each save
//! syncs, which takes as long as the disk does, and the loop reads no key
//! meanwhile.
//!
//! One autosave is in flight at a time. A change due while one is waits for it
//! to land, whose wake brings [`App::settle_autosave`] round again. Every other
//! save, a quit's, a `^d`'s and a handover's among them, is waited for where it
//! is made, and starts only once the autosave in flight has landed
//! ([`App::finish_autosave`]). It syncs off the loop's thread too
//! (`sessions::save_aside`, #2549).

use crate::app::landing::spawn_worker;
use crate::app::runtime::AutosaveDue;
use crate::app::{App, Wake};
use crate::state::sessions::Manifest;

/// An autosave that has ended: the session it put on disk, or why it didn't.
pub(in crate::app) type Autosaved = std::io::Result<Manifest>;

impl App {
    /// Save the session on a worker, and count what is saved as the
    /// autosave's last: a save that fails is tried again at the next change.
    pub(super) fn start_autosave(&mut self) {
        if self.session_out_of_hand() {
            // jar_adopt's autosave-during-^d test waits for this line.
            crate::spyc_debug!("autosave held: the session is out of this spyc's hands");
        } else if let Some(dir) = crate::state::sessions::sessions_dir() {
            let manifest = self.build_manifest();
            let landed = self
                .runtime
                .autosaves
                .sender_awaited(self.loop_waker(Wake::Autosave));
            spawn_worker(
                landed,
                move || {
                    crate::pause::at_once_made("autosave.writing");
                    crate::state::sessions::save_session_in(&dir, &manifest).map(|()| manifest)
                },
                |why| Err(std::io::Error::other(why)),
            );
        }
        self.runtime.autosave_last_saved_fp = Some(self.session_fingerprint());
        self.runtime.autosave_due = AutosaveDue::default();
    }

    pub(super) const fn autosave_in_flight(&self) -> bool {
        self.runtime.autosaves.awaited() > 0
    }

    /// Take in the autosave that landed.
    pub(in crate::app) fn apply_autosaves(&mut self) {
        for saved in self.runtime.autosaves.drain() {
            match saved {
                Ok(manifest) => self.listed_in_a_save(&manifest),
                Err(e) => crate::spyc_debug!("autosave failed: {e:#}"),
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
}
