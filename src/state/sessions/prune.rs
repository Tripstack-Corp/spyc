//! The prune of the saved sessions to `MAX_SESSIONS` after each save: which
//! files go, never the one just written nor one a running spyc saved, and a
//! file no spyc reads as a session first (#1934).

use std::path::{Path, PathBuf};

pub(super) fn prune_old(dir: &Path, just_saved: &Path) {
    // Listed and removed through the folder's handle, walked down from the
    // root spyc's start checked: a link swapped in for the root since prunes
    // nothing of anyone's.
    let Ok(entries) = crate::state::private::list(dir) else {
        return;
    };
    let entries: Vec<crate::state::private::Listed> = entries
        .into_iter()
        .filter(|e| e.path.extension().is_some_and(|ext| ext == "json"))
        .collect();
    let no_session = |path: &Path| {
        entries
            .iter()
            .any(|e| e.path == path && super::named_sockets::no_session(e))
    };
    let files = entries
        .iter()
        .map(|e| (e.path.clone(), e.modified()))
        .collect();
    for path in prune_sparing(
        files,
        just_saved,
        super::MAX_SESSIONS,
        super::kept_from_the_prune,
        no_session,
    ) {
        let _ = crate::state::private::remove(&path);
    }
}

/// [`prune_sparing`], sparing none.
#[cfg(test)]
pub(super) fn prune_victims(
    files: Vec<(PathBuf, std::time::SystemTime)>,
    keep: &Path,
    max: usize,
) -> Vec<PathBuf> {
    prune_sparing(files, keep, max, |_| false, |_| false)
}

/// The session files to delete to get back down to `max`: the least recently
/// written, never `keep`, the file the current save just wrote, and none
/// `spared` says so of: a session whose spyc runs keeps its file however long
/// it has sat idle (H8 of the 3.0 review). The directory holds more than
/// `max` only while more than that many are spared. `spared` is asked only
/// of a file that would go.
///
/// A file `no_session` says no spyc reads as a session ranks below every
/// other, by write time among themselves, so it goes once `max` others are
/// there, whatever its date: what it keeps the jar sweep from taking is
/// bounded (SPYC-TRAP `jar-sweep-keeps-the-fact`). It is asked of each file
/// only when some file goes.
///
/// SPYC-TRAP(session-prune-by-last-save): rank by write time, never by name.
fn prune_sparing(
    files: Vec<(PathBuf, std::time::SystemTime)>,
    keep: &Path,
    max: usize,
    spared: impl Fn(&Path) -> bool,
    no_session: impl Fn(&Path) -> bool,
) -> Vec<PathBuf> {
    let excess = files.len().saturating_sub(max);
    if excess == 0 {
        return Vec::new();
    }
    let mut ranked: Vec<(bool, std::time::SystemTime, PathBuf)> = files
        .into_iter()
        .filter(|(path, _)| path != keep)
        .map(|(path, saved)| (!no_session(&path), saved, path))
        .collect();
    ranked.sort();
    ranked
        .into_iter()
        .map(|(_, _, path)| path)
        .filter(|path| !spared(path))
        .take(excess)
        .collect()
}
