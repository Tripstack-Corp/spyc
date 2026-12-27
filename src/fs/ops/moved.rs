//! What a move to another disk gives its copy, since a rename would have kept it and the
//! source is about to go: times, extended attributes (on Linux an ACL is one) and a
//! folder's mode. A disk may hold none of one kind, or another user's group can't be
//! given: the copy has all its bytes without, so it isn't an error.
//!
//! `std::fs::copy` gives a file its mode, and on macOS all the rest too.

use super::mode_for;
use rustix::fs::{AtFlags, CWD, Timespec, Timestamps, XattrFlags, utimensat};
use std::fs::{self, DirBuilder, Metadata, Permissions};
use std::io;
use std::os::unix::fs::{DirBuilderExt as _, MetadataExt as _, PermissionsExt as _, chown};
use std::path::Path;

/// Give the file `to`, a copy of `from`, which was as `was` says, what it is without.
pub(super) fn file(from: &Path, was: &Metadata, to: &Path) {
    if cfg!(not(target_os = "macos"))
        && let Ok(now) = fs::metadata(to)
        && !attributes(from).is_empty()
    {
        // A read-only file takes no attribute from its owner either.
        let _ = fs::set_permissions(to, Permissions::from_mode(0o600));
        give_attributes(from, to);
        // An ACL brings a mode of its own.
        let _ = fs::set_permissions(to, now.permissions());
    }
    times(was, to);
}

/// Make the folder `to`, a copy of one that is as `was` says. It is no more open than
/// that one, and takes files until [`folder`] closes it.
pub(super) fn make_folder(was: &Metadata, to: &Path) -> io::Result<()> {
    if let Some(above) = to.parent() {
        fs::create_dir_all(above)?;
    }
    let mode = was.mode() & 0o777 | 0o700;
    DirBuilder::new().mode(mode).create(to)
}

/// Give the folder `to`, made by [`make_folder`] and with all in it that it is to have,
/// what `from` has.
pub(super) fn folder(from: &Path, was: &Metadata, to: &Path) {
    give_attributes(from, to);
    let _ = chown(to, None, Some(was.gid()));
    if let Ok(now) = fs::metadata(to) {
        let same_group = now.gid() == was.gid();
        let mut mode = mode_for(was.mode() & 0o777, same_group) | was.mode() & 0o1000;
        if same_group && now.uid() == was.uid() {
            mode |= was.mode() & 0o6000;
        }
        let _ = fs::set_permissions(to, Permissions::from_mode(mode));
    }
    times(was, to);
}

/// Give what is at `to`, a link itself, the times that `was` has.
pub(super) fn times(was: &Metadata, to: &Path) {
    let times = Timestamps {
        last_access: Timespec {
            tv_sec: was.atime(),
            tv_nsec: was.atime_nsec(),
        },
        last_modification: Timespec {
            tv_sec: was.mtime(),
            tv_nsec: was.mtime_nsec(),
        },
    };
    let _ = utimensat(CWD, to, &times, AtFlags::SYMLINK_NOFOLLOW);
}

fn give_attributes(from: &Path, to: &Path) {
    for name in attributes(from) {
        if let Some(value) = attribute(from, &name) {
            let _ = rustix::fs::setxattr(to, name.as_slice(), &value, XattrFlags::empty());
        }
    }
}

/// The names of the attributes the file or folder at `path` has.
pub(super) fn attributes(path: &Path) -> Vec<Vec<u8>> {
    use rustix::fs::{listxattr, listxattr_query};
    let mut names = vec![0; listxattr_query(path).unwrap_or(0)];
    let len = match names.len() {
        0 => 0,
        _ => listxattr(path, names.as_mut_slice()).unwrap_or(0),
    };
    let names = names[..len].split(|byte| *byte == 0);
    let names = names.filter(|name| !name.is_empty());
    names.map(<[u8]>::to_vec).collect()
}

pub(super) fn attribute(path: &Path, name: &[u8]) -> Option<Vec<u8>> {
    use rustix::fs::{getxattr, getxattr_query};
    let mut value = vec![0; getxattr_query(path, name).ok()?];
    let len = match value.len() {
        0 => 0,
        _ => getxattr(path, name, value.as_mut_slice()).ok()?,
    };
    value.truncate(len);
    Some(value)
}
