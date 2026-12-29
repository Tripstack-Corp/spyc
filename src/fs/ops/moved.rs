//! What a move to another disk gives its copy, since a rename would have kept it and the
//! source is about to go: times, extended attributes (on Linux an ACL is one), the group
//! and a folder's mode. A disk may hold none of one kind, or another user's group can't
//! be given: the copy has all its bytes without, so it isn't an error. It is said at the
//! end, in one line for all ([`NotKept`]). A copy is never open to more than its source is.
//!
//! `std::fs::copy` gives a file its mode, and on macOS its attributes and times too.

use super::own_source::Copies;
use super::{in_brief, mode_for};
use rustix::fs::{AtFlags, CWD, Mode, OFlags, Timespec, Timestamps, XattrFlags, utimensat};
use std::fs::{self, DirBuilder, File, Metadata, Permissions};
use std::io;
use std::os::unix::fs::{DirBuilderExt as _, MetadataExt as _, PermissionsExt as _, chown};
use std::path::{Path, PathBuf};

/// A folder made by a move, and the mode it is to have once its source has gone: one
/// that lets not even its owner write there.
pub(super) type Closes = (PathBuf, u32);

/// What a copy is still without that it was to be given.
#[derive(Debug, Default, Clone, Copy)]
pub(super) struct Lacks {
    pub(super) group: bool,
    pub(super) attributes: bool,
}

/// The files and folders whose copies lack something, for one line at the end.
#[derive(Debug, Default)]
pub struct NotKept {
    group: Few,
    attributes: Few,
}

/// The first of some, and how many there are.
#[derive(Debug, Default)]
struct Few(Option<PathBuf>, usize);

impl Few {
    fn add(&mut self, at: &Path) {
        self.0.get_or_insert_with(|| at.to_path_buf());
        self.1 += 1;
    }

    fn in_words(&self, what: &str) -> Option<String> {
        let first = in_brief(self.0.as_ref()?);
        Some(match self.1 {
            1 => format!("the {what} of {first}"),
            n => format!("the {what} of {first} and {} more", n - 1),
        })
    }
}

impl NotKept {
    /// The copy of `at` is without what `lacks` says.
    pub(super) fn note(&mut self, at: &Path, lacks: Lacks) {
        if lacks.group {
            self.group.add(at);
        }
        if lacks.attributes {
            self.attributes.add(at);
        }
    }

    /// `None` when nothing is lost.
    pub fn in_words(&self) -> Option<String> {
        let each = [
            self.group.in_words("group"),
            self.attributes.in_words("attributes"),
        ];
        let each: Vec<String> = each.into_iter().flatten().collect();
        (!each.is_empty()).then(|| format!("not kept: {}", each.join(", ")))
    }
}

/// Give the file `to`, a copy of `from`, which was as `was` says, what it is without, and
/// say what it couldn't be given. One that `replaces` another has that one's owner, group
/// and mode.
pub(super) fn file(from: &Path, was: &Metadata, to: &Path, replaces: bool) -> Lacks {
    let (mode, group) = if replaces {
        (fs::metadata(to).map(|now| now.mode() & 0o7777).ok(), false)
    } else {
        mode_as(was, to)
    };
    if cfg!(not(target_os = "macos")) && !attributes(from).is_empty() {
        // A read-only file takes no attribute from its owner either.
        let _ = fs::set_permissions(to, Permissions::from_mode(0o600));
        give_attributes(from, to);
    }
    let attributes = lacks_attributes(from, to);
    // An ACL brings a mode of its own.
    if let Some(mode) = mode {
        let _ = fs::set_permissions(to, Permissions::from_mode(mode));
    }
    times(was, to);
    Lacks { group, attributes }
}

/// What a copy that is as `there` says, brought by an earlier move, is without of the file
/// that is moved now and `was` so. A plain copy is to be given no group.
pub(super) fn lacks_group(was: Option<&Metadata>, there: &Metadata) -> Lacks {
    Lacks {
        group: was.is_some_and(|was| was.gid() != there.gid() || gives_nothing()),
        attributes: false,
    }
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
    let attributes = lacks_attributes(from, to);
    let (mode, group) = mode_as(was, to);
    copies.not_kept.note(from, Lacks { group, attributes });
    if let Some(mode) = mode {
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
/// one's, but no more for another group or as another user than for anyone. And whether it
/// has another group.
fn mode_as(was: &Metadata, to: &Path) -> (Option<u32>, bool) {
    let _ = chown(to, None, Some(was.gid()));
    let Ok(now) = fs::metadata(to) else {
        return (None, false);
    };
    let same_group = now.gid() == was.gid() && !gives_nothing();
    let mut mode = mode_for(was.mode() & 0o777, same_group);
    if was.is_dir() {
        mode |= was.mode() & 0o1000;
    }
    if same_group && now.uid() == was.uid() {
        mode |= was.mode() & 0o6000;
    }
    (Some(mode), !same_group)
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

/// Whether `to` is without an attribute that `from` has from its user.
fn lacks_attributes(from: &Path, to: &Path) -> bool {
    let mut had = attributes(from);
    had.retain(|name| is_the_users(name));
    if had.is_empty() {
        return false;
    }
    let there = attributes(to);
    had.iter().any(|name| !there.contains(name))
}

/// Not one that a system gives each file by itself, and lets no one copy.
pub(super) fn is_the_users(name: &[u8]) -> bool {
    let given: [&[u8]; 3] = [
        b"system.posix_acl_access",
        b"system.posix_acl_default",
        b"security.capability",
    ];
    let own: [&[u8]; 2] = [b"com.apple.provenance", b"com.apple.macl"];
    let of_the_system = name.starts_with(b"system.") || name.starts_with(b"security.");
    given.contains(&name) || !of_the_system && !own.contains(&name)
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
