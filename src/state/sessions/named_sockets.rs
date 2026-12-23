//! The jars' sockets the saved sessions name, as the jar sweep reads them
//! (`pane::jar::place::sweep`, #1934): each session file a restore reads,
//! read as the restore reads it, for its sockets alone, or nothing when the
//! read can't be sure.
//!
//! The directory is listed and each file read through `state::private`, as
//! `load_manifests_in` reads them for a restore, and what a restore passes
//! over is passed over here: a link, a FIFO, a directory or another user's
//! file, which `state::private` opens none of, names nothing a restore takes
//! back. None is opened, so a FIFO is never waited on. Each file is parsed
//! as the restore parses it (`parse_manifest`), and names what a restore
//! takes back from it (`Manifest::jar_sockets`): nothing else in the file,
//! a project's saved variables among it, names a socket. A tab started again
//! since its save (`started_since`) names the jar of that start too. A file
//! the parse refuses, a newer format's among them, keeps every gone jar.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::pane::jar::start_mark::Start;
use crate::state::private::Listed;

/// How many times the directory is listed before a read whose listing never
/// settles counts as unsure.
const PASSES: usize = 8;

/// Every jar socket the session files in `dir` name, or `None` when a
/// session may name one this read can't see: the directory can't be listed,
/// a file a restore reads can't be read or the restore's parse refuses it
/// ([`Read::Bad`]), or the directory never lists the same twice.
///
/// The directory is listed, each file read, and listed again, until a
/// listing matches the one before it and every file in it was read; what
/// each pass read is named. A listing knows a file by its name, inode, size,
/// and write and change times, so a file saved over between the listing and
/// its read lists as changed, at a new inode or at the one it had: a socket
/// named on the disk before the read and after it is named here. A file gone
/// before its read, as a session moving to another file leaves it, is another
/// pass. The times are compared for equality alone.
pub fn jar_sockets_named_in(dir: &Path) -> Option<BTreeSet<PathBuf>> {
    let mut named = BTreeSet::new();
    let mut listed = listing(dir)?;
    for _ in 0..PASSES {
        #[cfg(test)]
        super::mid_read::after_listing();
        let mut whole = true;
        let starts = crate::pane::jar::start_mark::left_beside(dir);
        for (name, _) in listed.iter().filter(|(_, seen)| seen.read) {
            let path = dir.join(name);
            #[cfg(test)]
            super::mid_read::before_read(&path);
            match sockets_of(&path, &starts) {
                Read::Named(sockets) => named.extend(sockets),
                Read::Gone => whole = false,
                Read::Bad => return None,
            }
        }
        let again = listing(dir)?;
        if whole && again == listed {
            return Some(named);
        }
        listed = again;
    }
    None
}

/// Whether a restore reads the file `entry` lists: a plain file of this
/// user's, the one kind `state::private` opens to read.
fn a_restore_reads(entry: &Listed) -> bool {
    entry.is_file() && entry.is_own()
}

/// A session file as a listing saw it.
#[derive(PartialEq, Eq)]
struct Seen {
    /// Whether a restore reads it ([`a_restore_reads`]).
    read: bool,
    inode: u64,
    len: u64,
    written: SystemTime,
    changed: SystemTime,
}

/// The session files in `dir`, each by its name and what [`Seen`] holds,
/// so one replaced by a save lists as changed. Empty when `dir` doesn't
/// exist, `None` when it can't be read.
fn listing(dir: &Path) -> Option<BTreeMap<OsString, Seen>> {
    let entries = match crate::state::private::list(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Some(BTreeMap::new()),
        Err(_) => return None,
    };
    let files = entries
        .into_iter()
        .filter(|e| e.path.extension().is_some_and(|x| x == "json"))
        .map(|e| {
            let seen = Seen {
                read: a_restore_reads(&e),
                inode: e.ino(),
                len: e.len(),
                written: e.modified(),
                changed: e.changed(),
            };
            (e.name, seen)
        });
    Some(files.collect())
}

/// What one session file's read found.
enum Read {
    /// The sockets it names.
    Named(Vec<PathBuf>),
    /// It was gone by its read.
    Gone,
    /// It can't be read, or the restore's parse refuses it: not JSON, not a
    /// session of a version this spyc reads (a newer spyc's among them), or
    /// a field the parse can't read (a `jar_socket` that isn't text,
    /// `jar_socket_bytes` that aren't bytes 0 to 255). Which sockets a
    /// restore of it would take back can't be known.
    Bad,
}

/// The jar sockets the session file at `path` names: those a restore takes
/// back from it, read through the restore's own parse, and those `starts`
/// say its tabs were started in since.
fn sockets_of(path: &Path, starts: &[Start]) -> Read {
    let text = match crate::state::private::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Read::Gone,
        Err(_) => return Read::Bad,
    };
    let session = serde_json::from_str(&text)
        .ok()
        .and_then(super::parse_manifest);
    match session {
        Some(mut session) => {
            let mut sockets: Vec<PathBuf> = session.jar_sockets().map(Path::to_path_buf).collect();
            super::started_since::follow(&mut session, starts);
            sockets.extend(session.jar_sockets().map(Path::to_path_buf));
            Read::Named(sockets)
        }
        None => Read::Bad,
    }
}
