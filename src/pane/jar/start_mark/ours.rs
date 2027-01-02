//! Which of this spyc's starts each mark is of. A tab closed and opened again as
//! it starts has two at the one path, and so has one whose last jar is still
//! being taken back: their marks name the same spyc, and may say the same of
//! the start, so nothing on disk tells them apart.
//!
//! SPYC-TRAP(start-keeps-to-its-mark): a start adds to and takes away only the
//! mark it wrote last. The next one's says what its jar may run: without it a
//! crash leaves that program running, named by nothing.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};

use super::super::tokens;
use super::{Start, ended};
use crate::state::sessions::SavedTab;

/// A start, a take-back or a restore's asking, as what wrote a mark.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Writer(u64);

/// The last to write a mark, and how far it is.
#[derive(Debug, Clone, Copy)]
pub(super) struct Last {
    by: Writer,
    at: At,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum At {
    /// It waits for `spyc-jar`, no jar asked for yet.
    Waits,
    /// It goes to its jar, or takes one back.
    GoesOn,
    Over,
}

impl Writer {
    pub(super) fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        Self(NEXT.fetch_add(1, Ordering::Relaxed))
    }

    pub(super) const fn waits(self) -> Last {
        let at = At::Waits;
        Last { by: self, at }
    }

    pub(super) const fn goes_on(self) -> Last {
        let at = At::GoesOn;
        Last { by: self, at }
    }

    pub(super) const fn over(self) -> Last {
        let at = At::Over;
        Last { by: self, at }
    }

    /// Whether it was the last of this spyc's to write the mark at `path`.
    pub(super) fn has(self, path: &Path) -> bool {
        written().get(path).is_some_and(|last| last.by == self)
    }

    /// It is done with the mark at `path`. Whether no other start of this spyc's
    /// has written there since.
    pub(super) fn lets_go(self, path: &Path) -> bool {
        written().get_mut(path).is_none_or(|last| {
            let own = last.by == self;
            if own {
                last.at = At::Over;
            }
            own
        })
    }
}

/// The marks this spyc has written since its process began it, and what wrote
/// each last.
pub(super) fn written() -> MutexGuard<'static, BTreeMap<PathBuf, Last>> {
    static WRITTEN: Mutex<BTreeMap<PathBuf, Last>> = Mutex::new(BTreeMap::new());
    WRITTEN.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Whether the last to write the mark at `path` only waits.
pub(super) fn only_waits(path: &Path) -> bool {
    written().get(path).is_some_and(|last| last.at == At::Waits)
}

/// Whether what wrote the mark at `path` last is over, as is known of no mark
/// this process didn't write, one from before its `:upgrade` among them.
pub(super) fn is_known_over(path: &Path) -> bool {
    written().get(path).is_some_and(|last| last.at == At::Over)
}

/// Whether what wrote the mark at `path` last isn't over.
pub(super) fn is_under_way(path: &Path) -> bool {
    written().get(path).is_some_and(|last| last.at != At::Over)
}

/// Whether `tab` was saved before `start`, naming another program than the one
/// that start runs, or may: the mark alone says that.
pub(super) fn saved_before(tab: &SavedTab, start: &Start) -> bool {
    let Some(had) = tab.jar_program else {
        return false;
    };
    match start.program {
        Some(program) => program != had && !ended(program),
        None => start.asked() && (start.jar.is_none() || start.jar != tab.jar_process),
    }
}

/// Why nothing went to the jar at a socket: another start keeps its token there,
/// which it does only once the jar before it has gone.
#[derive(Debug)]
pub(super) struct Replaced;

impl std::fmt::Display for Replaced {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the tab's next jar is being started in its place")
    }
}

impl std::error::Error for Replaced {}

/// Refused where the jar at `socket`, whose token was `token`, has another start's
/// in its place, by the token in `dir`. A start keeps its token before it writes
/// its mark, so a mark read before this passes is no later start's.
pub(super) fn still_its(dir: &Path, socket: &Path, token: &[u8]) -> Result<(), Replaced> {
    match tokens::load_in(dir, socket) {
        Some(now) if now != token => Err(Replaced),
        _ => Ok(()),
    }
}
