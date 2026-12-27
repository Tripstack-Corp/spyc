//! Where a purge unpacks an entry on Linux: on the disk of the user's home trash, so
//! that it goes there and a restart doesn't lose it (#2628).
//!
//! The `trash` crate goes by the freedesktop rules, and puts a file on another disk
//! than the home trash in a trash at the top of its own. Unpacked in a `/tmp` that is a
//! mount of its own, an entry went to `/tmp/.Trash-<uid>`, which a restart empties when
//! `/tmp` is in memory. A home trash in memory is refused before anything is unpacked,
//! unless the graveyard's own copy is in memory too, as on a live system: a restart
//! loses the file in either place.

use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};

use rustix::fs::{StatFs, fstatfs, statfs};

/// The folder the home trash is in, or, before there is a trash, the nearest one above
/// it that is there, for the entry whose tarball is `stored`.
pub(super) fn beside(stored: &File) -> io::Result<PathBuf> {
    let trash = home_trash()?;
    let there = trash.ancestors().find_map(|at| at.canonicalize().ok());
    let there = there.ok_or(io::ErrorKind::NotFound)?;
    let beside = match there.parent() {
        Some(folder) if trash.exists() => folder,
        _ => &there,
    };
    // Where the trash is a mount of its own, a file from beside it may go to the trash of
    // that disk instead, so neither may be in memory.
    let trash_in_memory = in_memory(&statfs(&there)?) || in_memory(&statfs(beside)?);
    if trash_in_memory && !in_memory(&fstatfs(stored)?) {
        return Err(io::Error::other(format!(
            "the trash, {}, is in memory and a restart would empty it: kept in the graveyard",
            trash.display()
        )));
    }
    Ok(beside.to_path_buf())
}

/// The home trash, by the rule the `trash` crate has for it.
fn home_trash() -> io::Result<PathBuf> {
    let set = |var| std::env::var_os(var).filter(|at| !at.is_empty());
    if let Some(data) = set("XDG_DATA_HOME") {
        return Ok(Path::new(&data).join("Trash"));
    }
    set("HOME")
        .map(|home| Path::new(&home).join(".local/share/Trash"))
        .ok_or_else(|| io::Error::other("no trash: neither HOME nor XDG_DATA_HOME is set"))
}

/// Whether `disk` is a tmpfs or a ramfs.
fn in_memory(disk: &StatFs) -> bool {
    const TMPFS: i128 = 0x0102_1994;
    const RAMFS: i128 = 0x8584_58f6;
    [TMPFS, RAMFS].contains(&i128::from(disk.f_type))
}
