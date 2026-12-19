//! An `openat` that may create its file, past macOS's answer to two creates
//! of one new name at once (#2186): one of them is told `ENOENT`, though the
//! folder is there and the other made the file, and asked again it opens
//! that file. Linux never answers so, and a folder that has gone says
//! `ENOENT` every time.

use std::ffi::OsStr;
use std::os::fd::OwnedFd;

use rustix::fs::{Mode, OFlags};

/// How often a create told `ENOENT` is made in all: the second finds the
/// file the other create made; the rest cover that file moved aside
/// meanwhile and made again.
const TRIES: usize = 4;

/// `openat(dir, name, flags, mode)`, `flags` holding `CREATE`, made again
/// while it says `ENOENT`, up to [`TRIES`] times in all.
pub(super) fn openat(
    dir: &OwnedFd,
    name: &OsStr,
    flags: OFlags,
    mode: Mode,
) -> rustix::io::Result<OwnedFd> {
    let mut left = TRIES;
    loop {
        match rustix::fs::openat(dir, name, flags, mode) {
            Err(rustix::io::Errno::NOENT) if left > 1 => left -= 1,
            other => return other,
        }
    }
}
