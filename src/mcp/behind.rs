//! `spyc/behind`, answered by the socket thread from what the loop
//! publishes, never by asking the loop (#1991, B5). A loop that waits on a
//! foreground child (`$`, `$EDITOR`) answers nothing until the child ends,
//! and only a terminal attached to the session can end it: were the loop
//! asked, `spyc attach` would read that silence as a spyc between images
//! and never attach.
//!
//! Published: at start, how to tell whether a newer spyc is installed where
//! this one runs from ([`publish_behind`]); and, as the loop decides to leave
//! for an upgrade in place, that it is leaving ([`leaving_for_upgrade`]). A
//! look is answered only while something is published and the loop isn't
//! leaving; otherwise the socket thread says it has no answer (-32000), which
//! `spyc attach` waits on. So a spyc reads as between images only once it has
//! left (or is leaving) its loop for an upgrade, or before it has published,
//! and a spyc that isn't listening can't be asked at all.
//!
//! Ordering: the loop's thread stores the flag (`Release`) before the loop
//! leaves, and each look loads it (`Acquire`) before it answers. A look that
//! loads it unset comes before that store in the flag's modification order,
//! so its answer is one the spyc gave while still in its loop, as the loop's
//! own answer would have been; every look after the store gets no answer,
//! through the old image's socket's removal and its `exec`. The new image
//! starts with the flag unset and nothing published, and answers once its
//! start publishes again. Nothing here blocks: one atomic load, and the stat
//! of the installed binary the loop's own answer made.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

use serde_json::{Value, json};

/// Whether a newer spyc is installed where this one runs from.
type Newer = Box<dyn Fn() -> bool + Send + Sync>;

/// How the socket thread tells whether this spyc is behind, once published.
static NEWER: OnceLock<Newer> = OnceLock::new();

/// Whether the loop is leaving, or has left, for an upgrade in place.
static LEAVING: AtomicBool = AtomicBool::new(false);

/// Publish how to tell whether a newer spyc is installed where this one runs
/// from, for the socket thread to answer `spyc/behind` with. The first
/// published stays: one process runs one spyc, and an upgrade's `exec` starts
/// a new process image.
pub fn publish_behind(newer: impl Fn() -> bool + Send + Sync + 'static) {
    let _ = NEWER.set(Box::new(newer));
}

/// Say the loop is leaving for an upgrade in place (`true`), before it
/// leaves, or that it runs on after all (`false`).
pub fn leaving_for_upgrade(leaving: bool) {
    LEAVING.store(leaving, Ordering::Release);
}

/// The answer to `spyc/behind`, `{"behind": bool}`, or why there is none.
pub(super) fn answer() -> Result<Value, &'static str> {
    if LEAVING.load(Ordering::Acquire) {
        return Err("spyc is leaving its loop for an upgrade");
    }
    let newer = NEWER.get().ok_or("spyc hasn't started")?;
    Ok(json!({ "behind": newer() }))
}
