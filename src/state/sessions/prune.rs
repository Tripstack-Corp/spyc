//! Which session files a save removes, to keep the list at [`MAX_SESSIONS`].
//!
//! Only a session that holds something counts towards that number (#2619): an
//! empty one goes first, and never costs another its place. Nor does one with
//! nothing but tasks while its spyc runs, since they may end and leave it
//! empty. The directory can so hold a few files more than the list's length:
//! one for each spyc that runs, and the empty one saved last.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use super::{MAX_SESSIONS, Manifest, kept_from_the_prune, parse_manifest};

/// What a session file holds, as the prune weighs it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Holds {
    /// Nothing, since the file went after it was listed: another spyc's prune
    /// or quit removed it.
    Gone,
    /// Nothing a restore would bring back but a directory, nor a name the
    /// user gave: spyc makes no file for a directory alone.
    Nothing,
    /// Captures and tasks, and nothing else.
    Tasks,
    /// Anything else, or what this build can't tell.
    More,
}

/// Remove what makes way for the session `just_saved` in `dir`.
pub(super) fn prune_old(dir: &Path, just_saved: &Path) {
    // Listed and removed through the folder's handle, walked down from the
    // root spyc's start checked: a link swapped in for the root since prunes
    // nothing of anyone's.
    let Ok(entries) = crate::state::private::list(dir) else {
        return;
    };
    let files: Vec<(PathBuf, SystemTime)> = entries
        .into_iter()
        .filter(|e| e.path.extension().is_some_and(|ext| ext == "json"))
        .map(|e| {
            let saved = e.modified();
            (e.path, saved)
        })
        .collect();
    let limit = (MAX_SESSIONS, SystemTime::now());
    for path in prune_sparing(files, just_saved, limit, kept_from_the_prune, holds) {
        let _ = crate::state::private::remove(&path);
    }
}

/// [`prune_sparing`], sparing none, every file holding something.
#[cfg(test)]
pub(super) fn prune_victims(
    files: Vec<(PathBuf, SystemTime)>,
    keep: &Path,
    max: usize,
) -> Vec<PathBuf> {
    let limit = (max, SystemTime::now());
    prune_sparing(files, keep, limit, |_| false, |_| Holds::More)
}

/// How far ahead of the clock a session file may be dated and still rank by
/// its date: two machines that share a home differ by less.
const AHEAD_AT_MOST: std::time::Duration = std::time::Duration::from_hours(1);

/// The session files to delete to get back down to `max`: the empty ones
/// first, then, while more than `max` count, the others. Of each, those dated
/// more than [`AHEAD_AT_MOST`] ahead of `now`, whose dates say nothing of when
/// they were written (#2116), then the least recently written; never `keep`,
/// the file the current save just wrote, and none `spared` says so of: a
/// session whose spyc runs keeps its file however long it has sat idle (H8 of
/// the 3.0 review). `spared` is asked only of a file that would go or that
/// holds only tasks, and no file is read while `max` or fewer are there.
///
/// SPYC-TRAP(session-prune-by-last-save): rank by write time, never by name.
fn prune_sparing(
    files: Vec<(PathBuf, SystemTime)>,
    keep: &Path,
    (max, now): (usize, SystemTime),
    spared: impl Fn(&Path) -> bool,
    holds: impl Fn(&Path) -> Holds,
) -> Vec<PathBuf> {
    if files.len() <= max {
        return Vec::new();
    }
    let mut there = files.len();
    let (mut empty, mut counted) = (Vec::new(), Vec::new());
    for (path, written) in files {
        match holds(&path) {
            Holds::Gone => there -= 1,
            Holds::Nothing => empty.push((path, written)),
            Holds::Tasks if path == keep || spared(&path) => {}
            Holds::Tasks | Holds::More => counted.push((path, written)),
        }
    }
    let excess = there.saturating_sub(max);
    let over = counted.len().saturating_sub(max);
    let first = |mut files: Vec<(PathBuf, SystemTime)>, n: usize| {
        files.retain(|(path, _)| path != keep);
        let ahead = |written: SystemTime| written > now + AHEAD_AT_MOST;
        files.sort_by_cached_key(|(path, written)| (!ahead(*written), *written, path.clone()));
        let paths = files.into_iter().map(|(path, _)| path);
        paths.filter(|path| !spared(path)).take(n).collect()
    };
    let mut gone: Vec<PathBuf> = first(empty, excess);
    gone.extend(first(counted, over));
    gone
}

/// Whether the session file at `path` holds tasks alone, or nothing.
pub(super) fn only_tasks(path: &Path) -> bool {
    matches!(holds(path), Holds::Nothing | Holds::Tasks)
}

/// What the session file at `path` holds. One this build doesn't read whole,
/// down to a field a later spyc added, may hold what it can't see.
fn holds(path: &Path) -> Holds {
    let text = match crate::state::private::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Holds::Gone,
        Err(_) => return Holds::More,
    };
    let Ok(json) = serde_json::from_str::<serde_json::Value>(&text) else {
        return Holds::More;
    };
    let Some(session) = parse_manifest(json.clone()) else {
        return Holds::More;
    };
    let read_whole = serde_json::to_value(&session).is_ok_and(|again| again == json);
    if !read_whole || session.holds_more_than_tasks_and_a_directory() || !as_started(&session) {
        Holds::More
    } else if session.tasks.is_empty() {
        Holds::Nothing
    } else {
        Holds::Tasks
    }
}

/// Whether the session's name is one spyc drew, and its projects are named
/// and at home where they started, as a launch leaves them.
fn as_started(session: &Manifest) -> bool {
    let named_by_spyc =
        session.name.is_empty() || crate::state::session_names::is_drawn(&session.name);
    named_by_spyc
        && session.projects.iter().all(|p| {
            p.home.as_ref() == Some(&p.start_dir)
                && p.label == super::manifest::label_of(&p.start_dir)
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// #2619: two spycs prune at once, and one has removed a file the other has
    /// listed and not yet read. That is no session, so it costs none its place.
    #[test]
    fn a_listed_file_gone_before_it_is_read_costs_no_session() {
        let tmp = tempfile::tempdir().unwrap();
        crate::state::with_state_root(tmp.path(), || {
            crate::state::sessions::save_session(&Manifest::one_project(
                1,
                1,
                "SAVED",
                "/w",
                Vec::new(),
            ))
            .unwrap();
            let dir = crate::state::sessions::sessions_dir().unwrap();
            let now = SystemTime::now();
            let kept = |n: usize| PathBuf::from(format!("/kept/{n}.json"));
            let mut files: Vec<_> = (0..MAX_SESSIONS).map(|n| (kept(n), now)).collect();
            files.push((dir.join("2.json"), now));
            let read = |path: &Path| {
                if path.starts_with("/kept") {
                    return Holds::More;
                }
                holds(path)
            };
            let gone = prune_sparing(files, &kept(1), (MAX_SESSIONS, now), |_| false, read);
            assert_eq!(gone, [] as [PathBuf; 0]);
        });
    }
}
