//! Which file a copy or a move failed at: what the system says, `Permission denied`,
//! names none. An error of spyc's own does already, and stays as it is.

use super::brief;
use super::in_the_way::or_what_is;
use std::fs::{self, File};
use std::io::{self, ErrorKind};
use std::path::Path;

pub(super) trait Named {
    /// The same, an error with `path` in it.
    fn at(self, path: &Path) -> Self;
}

impl<T> Named for io::Result<T> {
    fn at(self, path: &Path) -> Self {
        self.map_err(|e| failed_at(e, path))
    }
}

/// Whether `e` is only what the system says.
fn is_bare(e: &io::Error) -> bool {
    e.get_ref().is_none()
}

/// `e` with `path` in it.
pub fn failed_at(e: io::Error, path: &Path) -> io::Error {
    if !is_bare(&e) {
        return e;
    }
    // Linux says it of a file or a folder with another mounted on it, and a container has
    // its own `/etc/hosts` so.
    let mounted = match e.kind() {
        ErrorKind::ResourceBusy => " (is something mounted there?)",
        _ => "",
    };
    io::Error::new(e.kind(), format!("{e}: '{}'{mounted}", brief(path)))
}

/// `e`, of copying the bytes of the file `src` to `dst`. Both are named by one that may
/// be of either.
pub(super) fn copying(e: io::Error, src: &Path, dst: &Path) -> io::Error {
    let at = match e.kind() {
        ErrorKind::PermissionDenied if File::open(src).is_err() => Some(src),
        ErrorKind::PermissionDenied => Some(dst),
        _ => of_either(&e, src, dst),
    };
    failed_between(e, at, src, dst)
}

/// `e`, of renaming `src` to `dst`.
pub(super) fn moving(e: io::Error, src: &Path, dst: &Path) -> io::Error {
    let e = or_what_is(e, src, dst, "move");
    let at = match e.kind() {
        // Either may be locked, or another user's in a folder like `/tmp`.
        ErrorKind::PermissionDenied if takes_names(dst) => {
            fs::symlink_metadata(dst).is_err().then_some(src)
        }
        ErrorKind::PermissionDenied
        | ErrorKind::DirectoryNotEmpty
        | ErrorKind::IsADirectory
        | ErrorKind::NotADirectory => Some(dst),
        _ => of_either(&e, src, dst),
    };
    failed_between(e, at, src, dst)
}

fn of_either<'a>(e: &io::Error, src: &'a Path, dst: &'a Path) -> Option<&'a Path> {
    match e.kind() {
        ErrorKind::StorageFull
        | ErrorKind::QuotaExceeded
        | ErrorKind::FileTooLarge
        | ErrorKind::ReadOnlyFilesystem => Some(dst),
        ErrorKind::NotFound if fs::symlink_metadata(src).is_err() => Some(src),
        _ => None,
    }
}

fn failed_between(e: io::Error, at: Option<&Path>, src: &Path, dst: &Path) -> io::Error {
    if let Some(at) = at {
        return failed_at(e, at);
    }
    if !is_bare(&e) {
        return e;
    }
    let name = super::in_brief(src.file_name().unwrap_or_default());
    io::Error::new(e.kind(), format!("{e}: '{name}' to '{}'", brief(dst)))
}

/// Whether the folder that `at` is in may be written to.
pub(super) fn takes_names(at: &Path) -> bool {
    let folder = at.parent().filter(|at| !at.as_os_str().is_empty());
    let folder = folder.unwrap_or(Path::new("."));
    rustix::fs::access(folder, rustix::fs::Access::WRITE_OK).is_ok()
}
