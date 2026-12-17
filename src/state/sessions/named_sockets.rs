//! The jars' sockets the saved sessions name, as the jar sweep reads them
//! (`pane::jar::place::sweep`, #1934): each session file a restore reads, for
//! its sockets alone, or nothing when the read can't be sure.
//!
//! The directory is listed and each file read through `state::private`, as
//! `load_manifests_in` reads them for a restore, and what a restore passes
//! over is passed over here: a link, a FIFO, a directory or another user's
//! file, which `state::private` opens none of, names nothing a restore takes
//! back. None is opened, so a FIFO is never waited on. A file a restore reads
//! that no spyc follows as a session, or one in a newer format, keeps every
//! gone jar.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use serde_json::Value;

use crate::state::private::Listed;

/// How many times the directory is listed before a read whose listing never
/// settles counts as unsure.
const PASSES: usize = 8;

/// Every jar socket the session files in `dir` name, or `None` when a
/// session may name one this read can't see: the directory can't be listed,
/// a file a restore reads can't be read or isn't a session any spyc follows
/// ([`Read::Bad`]), a file is in a format newer than this spyc writes
/// ([`Read::Newer`]), or the directory never lists the same twice.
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
        for (name, _) in listed.iter().filter(|(_, seen)| seen.read) {
            let path = dir.join(name);
            #[cfg(test)]
            super::mid_read::before_read(&path);
            match sockets_of(&path) {
                Read::Named(sockets) => named.extend(sockets),
                Read::Gone => whole = false,
                Read::Newer | Read::Bad => return None,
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

/// Whether the session file `entry` lists is one no spyc reads as a session
/// ([`Read::Bad`]): what `prune_old` ranks below every other file. A file
/// a restore passes over isn't, nor is one in a newer format.
pub(super) fn no_session(entry: &Listed) -> bool {
    a_restore_reads(entry) && matches!(sockets_of(&entry.path), Read::Bad)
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
    /// A session in a format newer than this spyc writes, whose restore may
    /// take back a socket it names in a way this spyc doesn't know.
    Newer,
    /// No spyc reads it as a session: it can't be read, it isn't a JSON
    /// object, its version isn't a number, or a socket field in it holds no
    /// path ([`sockets_in`]).
    Bad,
}

/// The jar sockets the session file at `path` names, its format's way or
/// any older one's.
fn sockets_of(path: &Path) -> Read {
    let text = match crate::state::private::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Read::Gone,
        Err(_) => return Read::Bad,
    };
    let Ok(session @ Value::Object(_)) = serde_json::from_str::<Value>(&text) else {
        return Read::Bad;
    };
    match session.get("version").map(Value::as_u64) {
        Some(None) => return Read::Bad,
        Some(Some(version)) if version > u64::from(super::MANIFEST_VERSION) => {
            return Read::Newer;
        }
        _ => {}
    }
    let mut found = Vec::new();
    match sockets_in(&session, &mut found) {
        Ok(()) => Read::Named(found),
        Err(NoPath) => Read::Bad,
    }
}

/// A socket field that holds no path any spyc reads.
struct NoPath;

/// Every path a `jar_socket` field in `value` holds, at any depth: its text,
/// and its exact bytes when they were saved beside it (`saved_path`). Every
/// other field is passed over. [`NoPath`] for a `jar_socket` that is neither
/// text nor `null`, or `jar_socket_bytes` that are neither `null` nor a
/// list of bytes, each 0 to 255: a restore can't read the session, and
/// which socket it means can't be known.
fn sockets_in(value: &Value, found: &mut Vec<PathBuf>) -> Result<(), NoPath> {
    use std::os::unix::ffi::OsStringExt;
    match value {
        Value::Object(fields) => {
            match fields.get("jar_socket") {
                None | Some(Value::Null) => {}
                Some(Value::String(text)) => found.push(PathBuf::from(text)),
                Some(_) => return Err(NoPath),
            }
            match fields.get("jar_socket_bytes") {
                None | Some(Value::Null) => {}
                Some(bytes) => found.push(PathBuf::from(OsString::from_vec(bytes_of(bytes)?))),
            }
            fields.values().try_for_each(|v| sockets_in(v, found))
        }
        Value::Array(items) => items.iter().try_for_each(|v| sockets_in(v, found)),
        _ => Ok(()),
    }
}

/// The bytes `value` lists, each 0 to 255.
fn bytes_of(value: &Value) -> Result<Vec<u8>, NoPath> {
    value
        .as_array()
        .ok_or(NoPath)?
        .iter()
        .map(|n| n.as_u64().and_then(|n| u8::try_from(n).ok()).ok_or(NoPath))
        .collect()
}
