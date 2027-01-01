//! The looks at closed projects' folders for the switcher, each on a thread of
//! its own, so that one on a dead disk holds back no other row (#2675). A
//! project looked at already isn't looked at again: a switcher opened meanwhile
//! waits for the same look.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Instant;

use crate::state::sessions::SavedProject;

/// What the disk says of a closed project's folders.
#[derive(Clone)]
pub(super) struct Folders {
    /// Whether one is left to open it at.
    pub(super) opens: bool,
    /// Its anchor and its start dir, canonical where they still resolve.
    pub(super) dirs: (PathBuf, PathBuf),
}

/// The anchor and the start dir of the project looked at, as saved.
type Of = (PathBuf, PathBuf);

/// The looks under way.
#[derive(Clone, Default)]
pub(super) struct Looks(Arc<Mutex<HashMap<Of, Look>>>);

/// One look, which any number of threads may wait for.
#[derive(Clone, Default)]
pub(super) struct Look(Arc<(Mutex<Came>, Condvar)>);

#[derive(Default)]
enum Came {
    #[default]
    NotYet,
    /// The answer, or none from a look that stopped.
    Ended(Option<Folders>),
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Ends its look when dropped, so that one that panics leaves nobody waiting.
struct Ends {
    looks: Looks,
    of: Of,
    look: Look,
    found: Option<Folders>,
}

impl Drop for Ends {
    fn drop(&mut self) {
        lock(&self.looks.0).remove(&self.of);
        *lock(&self.look.0.0) = Came::Ended(self.found.take());
        self.look.0.1.notify_all();
    }
}

impl Looks {
    /// Look at the folders of `saved`, unless a look at them is under way.
    pub(super) fn begin(&self, saved: &SavedProject) -> Look {
        let of = (saved.anchor().to_path_buf(), saved.start_dir.clone());
        let look = Look::default();
        {
            let mut looks = lock(&self.0);
            if let Some(under_way) = looks.get(&of) {
                return under_way.clone();
            }
            looks.insert(of.clone(), look.clone());
        }
        let ends = Ends {
            looks: self.clone(),
            of,
            look: look.clone(),
            found: None,
        };
        let saved = saved.clone();
        let work = move || {
            let mut ends = ends;
            let opens = crate::app::session_restore::opens_at(&saved).is_some();
            let dirs = crate::app::projects::saved_dirs(&saved);
            ends.found = Some(Folders { opens, dirs });
        };
        let thread = crate::threads::refusable(std::thread::Builder::new());
        // A refused one drops `work`, which ends the look.
        if let Err(e) = thread.spawn(work) {
            crate::spyc_debug!(
                "a closed project's folders: {}",
                crate::threads::refused(&e)
            );
        }
        look
    }
}

impl Look {
    /// What the disk says, if it does by `until`.
    pub(super) fn by(&self, until: Instant) -> Option<Folders> {
        let left = until.saturating_duration_since(Instant::now());
        let (came, ended) = &*self.0;
        let not_yet = |came: &mut Came| matches!(came, Came::NotYet);
        let (came, _) = ended
            .wait_timeout_while(lock(came), left, not_yet)
            .unwrap_or_else(PoisonError::into_inner);
        match &*came {
            Came::NotYet => None,
            Came::Ended(found) => found.clone(),
        }
    }
}
