//! What a move to another disk gives its copy, since a rename would have kept it and the
//! source is about to go: times, extended attributes (on Linux an ACL is one), the group
//! and a folder's mode. A disk may hold none of one kind, or another user's group can't
//! be given: the copy has all its bytes without, so it isn't an error. It is never open
//! to more than its source is.
//!
//! `std::fs::copy` gives a file its mode, and on macOS its attributes and times too.

use super::mode_for;
use super::own_source::Copies;
use rustix::fs::{AtFlags, CWD, Mode, OFlags, Timespec, Timestamps, XattrFlags, utimensat};
use std::fs::{self, DirBuilder, File, Metadata, Permissions};
use std::io;
use std::os::unix::fs::{DirBuilderExt as _, MetadataExt as _, PermissionsExt as _, chown};
use std::path::{Path, PathBuf};

/// A folder made by a move, and the mode it is to have once its source has gone: one
/// that lets not even its owner write there.
pub(super) type Closes = (PathBuf, u32);

/// Give the file `to`, a copy of `from`, which was as `was` says, what it is without. One
/// that `replaces` another has that one's owner, group and mode.
pub(super) fn file(from: &Path, was: &Metadata, to: &Path, replaces: bool) {
    let mode = if replaces {
        fs::metadata(to).map(|now| now.mode() & 0o7777).ok()
    } else {
        mode_as(was, to)
    };
    if cfg!(not(target_os = "macos")) && !attributes(from).is_empty() {
        // A read-only file takes no attribute from its owner either.
        let _ = fs::set_permissions(to, Permissions::from_mode(0o600));
        give_attributes(from, to);
    }
    // An ACL brings a mode of its own.
    if let Some(mode) = mode {
        let _ = fs::set_permissions(to, Permissions::from_mode(mode));
    }
    times(was, to);
}

/// Make the folder `to`, a copy of one that is as `was` says, by a move or a plain copy.
/// It is no more open to others than that one, and takes files from its owner until
/// [`Copies::close`] or [`close_as`].
pub(super) fn make_folder(was: &Metadata, to: &Path) -> io::Result<()> {
    let mut folder = DirBuilder::new();
    folder.mode(was.mode() & 0o777 | 0o700);
    match (folder.create(to), to.parent()) {
        (Err(e), Some(above)) if e.kind() == io::ErrorKind::NotFound => {
            fs::create_dir_all(above)?;
            folder.create(to)
        }
        (made, _) => made,
    }
}

/// Whether its owner can list the folder that is as `was` says, and put files in it.
pub(super) fn is_open(was: &Metadata) -> bool {
    was.mode() & 0o700 == 0o700
}

/// Take from the folder `to`, made by [`make_folder`] and with all in it that it is to
/// have, what its owner can't do in the one that is as `was` says. What another put in its
/// place by then, a link to a folder say, isn't followed.
pub(super) fn close_as(was: &Metadata, to: &Path) {
    let folder = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let Ok(folder) = rustix::fs::open(to, folder, Mode::empty()).map(File::from) else {
        return;
    };
    if let Ok(now) = folder.metadata() {
        let lacks = !was.mode() & 0o700;
        let _ = folder.set_permissions(Permissions::from_mode(now.mode() & 0o7777 & !lacks));
    }
}

/// Give the folder `to`, made by [`make_folder`] and with all in it that it is to have,
/// what `from` has. A mode that would close it to a second try is left for later.
pub(super) fn folder(from: &Path, was: &Metadata, to: &Path, copies: &mut Copies) {
    give_attributes(from, to);
    if let Some(mode) = mode_as(was, to) {
        let _ = fs::set_permissions(to, Permissions::from_mode(mode | 0o700));
        if mode & 0o700 != 0o700 {
            copies.closes.push((to.to_path_buf(), mode));
        }
    }
    times(was, to);
}

impl Copies {
    /// Close the folders that were made to be closed: what they are copies of has gone.
    pub(super) fn close(&mut self) {
        // One in another comes first, as it was brought first.
        for (at, mode) in self.closes.drain(..) {
            let _ = fs::set_permissions(at, Permissions::from_mode(mode));
        }
    }
}

/// Give `to`, new, the group that `was` has, and say which mode it is then to have: that
/// one's, but no more for another group or as another user than for anyone.
fn mode_as(was: &Metadata, to: &Path) -> Option<u32> {
    let _ = chown(to, None, Some(was.gid()));
    let now = fs::metadata(to).ok()?;
    let same_group = now.gid() == was.gid() && !gives_nothing();
    let mut mode = mode_for(was.mode() & 0o777, same_group);
    if was.is_dir() {
        mode |= was.mode() & 0o1000;
    }
    if same_group && now.uid() == was.uid() {
        mode |= was.mode() & 0o6000;
    }
    Some(mode)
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
        if let Some(value) = attribute(from, &name)
            && !gives_nothing()
        {
            let _ = rustix::fs::setxattr(to, name.as_slice(), &value, XattrFlags::empty());
        }
    }
}

#[cfg(test)]
thread_local! {
    static GIVES_NOTHING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Test-only: run `run` with no group and no attribute given to what this thread moves, as
/// on a disk that holds none.
#[cfg(test)]
pub fn nothing_is_given<T>(run: impl FnOnce() -> T) -> T {
    GIVES_NOTHING.set(true);
    let done = run();
    GIVES_NOTHING.set(false);
    done
}

#[cfg(test)]
fn gives_nothing() -> bool {
    GIVES_NOTHING.get()
}

#[cfg(not(test))]
const fn gives_nothing() -> bool {
    false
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
