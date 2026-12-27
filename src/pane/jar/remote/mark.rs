//! What a remote tab last named on its host, on disk before anything is sent
//! there: a spyc that dies between a start and its next save leaves a session
//! that names no jar, or the one before, and a restore that went by it would
//! start a second program beside the first (SPYC-TRAP `remote-start-once`).
//!
//! One file for each tab, in `remote-tabs/` beside the jars' tokens, named by
//! the tab's id, which a restart and a restore of a remote tab keep. It goes
//! with the jar it names, once that has gone.

use std::path::{Path, PathBuf};

use anyhow::Context as _;

use crate::pane::jar::{Place, place};
use crate::state::sessions::SavedRemote;

fn path(place: &Place, tab: &str) -> Option<PathBuf> {
    path_beside(&place.tokens, tab)
}

fn path_beside(tokens: &Path, tab: &str) -> Option<PathBuf> {
    let state = tokens.parent()?;
    Some(state.join("remote-tabs").join(place::short_name(tab)))
}

/// Keep `named` as what the tab `tab` last started.
pub(super) fn keep(place: &Place, tab: &str, named: &SavedRemote) -> anyhow::Result<()> {
    let path = path(place, tab).context("no state directory for a remote tab's start")?;
    let said = serde_json::to_vec(named)?;
    crate::state::private::write(&path, &said).with_context(|| format!("write {}", path.display()))
}

/// What the tab `tab` last started on `host`, if anything is kept of it.
pub(super) fn of(place: &Place, tab: &str, host: &str) -> Option<SavedRemote> {
    beside(&place.tokens, tab, host)
}

/// [`of`], the jars' tokens being in `tokens`.
pub(super) fn beside(tokens: &Path, tab: &str, host: &str) -> Option<SavedRemote> {
    let said = crate::state::private::read(&path_beside(tokens, tab)?).ok()?;
    serde_json::from_slice::<SavedRemote>(&said)
        .ok()
        .filter(|named| named.is_whole() && named.host == host && !named.socket.is_empty())
}

/// The jar at `socket` has gone: so does what names it.
pub(super) fn forget(place: &Place, tab: &str, host: &str, socket: &str) {
    if of(place, tab, host).is_some_and(|named| named.socket == socket)
        && let Some(path) = path(place, tab)
    {
        let _ = crate::state::private::remove(&path);
    }
}
