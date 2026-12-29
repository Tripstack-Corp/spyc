//! A copy or a move made again after one that failed part-way. What that one brought is
//! replaced by the same, but for a read-only file, which nothing replaces: that one is
//! taken as brought when it is as this one would make it. A restore from the graveyard
//! replaces nothing either, and goes past what one that was cut short had brought.

use super::apart::is_beside_a_file;
use super::moved::{attribute, attributes};
use std::fs::{self, File, Metadata};
use std::io::{self, BufRead as _, BufReader};
use std::os::unix::fs::MetadataExt as _;
use std::path::Path;

/// The most seconds two times differ by that are one, as FAT keeps only even ones.
const ONE_TIME: u64 = 2;

/// Whether the file `at`, which is as `old` says, is what a copy of `src` would be: this
/// user's, no more open than `src` and with its bytes. For a file that is moved, which
/// `was` so, it has its time and attributes too: the source is about to go.
pub(super) fn is_brought(src: &Path, was: Option<&Metadata>, at: &Path, old: &Metadata) -> bool {
    let Ok(from) = fs::metadata(src) else {
        return false;
    };
    old.is_file()
        && old.len() == from.len()
        && old.uid() == rustix::process::geteuid().as_raw()
        && old.mode() & 0o7777 & !from.mode() == 0
        && was.is_none_or(|was| {
            was.mtime().abs_diff(old.mtime()) <= ONE_TIME && has_attributes_of(at, src)
        })
        && same_bytes(src, at).unwrap_or(false)
}

/// Whether the file or link `there` is what a restore of `made`, which one has just
/// unpacked, brought before it was cut short: the same in all that an archive keeps. One
/// that anyone changed or made since is not.
pub(super) fn is_restored(made: &Path, there: &Path) -> bool {
    let [Ok(new), Ok(old)] = [made, there].map(fs::symlink_metadata) else {
        return false;
    };
    if new.is_symlink() {
        let text = fs::read_link(made).ok();
        return text.is_some() && text == fs::read_link(there).ok();
    }
    // macOS makes the one beside a file anew each time, with a time of its own.
    let beside = made.file_name().is_some_and(is_beside_a_file);
    let same_time = (new.mtime(), new.mtime_nsec()) == (old.mtime(), old.mtime_nsec());
    let kept = |at: &Metadata| (at.len(), at.mode(), at.uid());
    new.is_file()
        && old.is_file()
        && kept(&new) == kept(&old)
        && (same_time || beside)
        && same_bytes(made, there).unwrap_or(false)
}

/// Whether `at` has each attribute of `src`, on macOS its resource fork among them, but
/// for the one the system gives each file by itself.
fn has_attributes_of(at: &Path, src: &Path) -> bool {
    (attributes(src).iter())
        .filter(|name| *name != b"com.apple.provenance")
        .all(|name| attribute(src, name) == attribute(at, name))
}

fn same_bytes(a: &Path, b: &Path) -> io::Result<bool> {
    let [mut a, mut b] = [File::open(a)?, File::open(b)?].map(BufReader::new);
    loop {
        let (in_a, in_b) = (a.fill_buf()?, b.fill_buf()?);
        let len = in_a.len().min(in_b.len());
        if len == 0 {
            return Ok(in_a.len() == in_b.len());
        }
        if in_a[..len] != in_b[..len] {
            return Ok(false);
        }
        a.consume(len);
        b.consume(len);
    }
}
