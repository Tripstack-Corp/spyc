//! The jars' sockets the saved sessions name, as the jar sweep reads them
//! (`pane::jar::place::sweep`, #1934): every session file, of any version, for
//! its sockets alone, or nothing when the read can't be sure.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::path::{Path, PathBuf};

use serde_json::Value;

/// How many times the directory is listed before a read whose listing never
/// settles counts as unsure.
const PASSES: usize = 8;

/// Every jar socket the session files in `dir` name, or `None` when a
/// session may name one this read can't see: the directory or a file can't
/// be read, a file is empty, cut short or not a JSON object, or the
/// directory never lists the same twice. A file in a newer format is read
/// for its sockets alone.
///
/// The directory is listed, each file read, and listed again, until a
/// listing matches the one before it and every file in it was read; what
/// each pass read is named. A save renames a new file into place, so a file
/// saved again between the listing and its read, or one gone before its
/// read, as a session moving to another file leaves it, is another pass: a
/// socket named on the disk before the read and after it is named here.
pub fn jar_sockets_named_in(dir: &Path) -> Option<BTreeSet<PathBuf>> {
    let mut named = BTreeSet::new();
    let mut listed = listing(dir)?;
    for _ in 0..PASSES {
        #[cfg(test)]
        super::mid_read::after_listing();
        let mut whole = true;
        for name in listed.keys() {
            #[cfg(test)]
            super::mid_read::before_read(&dir.join(name));
            match sockets_of(&dir.join(name)) {
                Read::Named(sockets) => named.extend(sockets),
                Read::Gone => whole = false,
                Read::Unsure => return None,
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

/// The session files in `dir`, each by its name and inode, so one replaced
/// by a save lists as changed. Empty when `dir` doesn't exist, `None` when it
/// can't be read.
fn listing(dir: &Path) -> Option<BTreeMap<OsString, u64>> {
    use std::os::unix::fs::DirEntryExt;
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Some(BTreeMap::new()),
        Err(_) => return None,
    };
    let mut files = BTreeMap::new();
    for entry in entries {
        let entry = entry.ok()?;
        let name = entry.file_name();
        if Path::new(&name).extension().is_none_or(|x| x != "json")
            || entry.file_type().ok()?.is_dir()
        {
            continue;
        }
        files.insert(name, entry.ino());
    }
    Some(files)
}

/// What one session file's read found.
enum Read {
    /// The sockets it names.
    Named(Vec<PathBuf>),
    /// It was gone by its read.
    Gone,
    /// It can't be read, or holds no session this read can follow.
    Unsure,
}

/// The jar sockets the session file at `path` names.
fn sockets_of(path: &Path) -> Read {
    let text = match std::fs::read(path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Read::Gone,
        Err(_) => return Read::Unsure,
    };
    match serde_json::from_slice::<Value>(&text) {
        Ok(session @ Value::Object(_)) => {
            let mut found = Vec::new();
            sockets_in(&session, &mut found);
            Read::Named(found)
        }
        _ => Read::Unsure,
    }
}

/// Every path a `jar_socket` field in `value` holds, at any depth: its text,
/// and its exact bytes when they were saved beside it (`saved_path`). Every other
/// field, a newer spyc's included, is passed over.
fn sockets_in(value: &Value, found: &mut Vec<PathBuf>) {
    use std::os::unix::ffi::OsStringExt;
    match value {
        Value::Object(fields) => {
            if let Some(Value::String(text)) = fields.get("jar_socket") {
                found.push(PathBuf::from(text));
            }
            let bytes = fields
                .get("jar_socket_bytes")
                .and_then(Value::as_array)
                .and_then(|bytes| {
                    bytes
                        .iter()
                        .map(|n| n.as_u64().and_then(|n| u8::try_from(n).ok()))
                        .collect::<Option<Vec<u8>>>()
                });
            if let Some(bytes) = bytes {
                found.push(PathBuf::from(OsString::from_vec(bytes)));
            }
            fields.values().for_each(|v| sockets_in(v, found));
        }
        Value::Array(items) => items.iter().for_each(|v| sockets_in(v, found)),
        _ => {}
    }
}
