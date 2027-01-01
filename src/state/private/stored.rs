//! The rule for a stored copy, an inventory item's `.dat` or a graveyard
//! entry's `.tar.zst`, the one both go through: the rule the last 2.x's
//! start applies to them.
//!
//! A plain file of this user's is closed to group and other (its owner's
//! bits kept, `0664` to `0600`) and then used, with one link or also
//! hard-linked from outside: it is one file, so it is closed through every
//! name. Only a link, another user's file, or what is no plain file is
//! refused, and left as it is. A 2.4.0 spyc at umask `002` left its copies
//! `0664`, so moving one aside, as [`super::open_read`] does any other
//! state file others could write, would lose the item at its first put.

use std::io;
use std::path::Path;

use rustix::fs::{AtFlags, FileType, Mode, OFlags};

/// Open the stored copy `path` to read, as the module doc says: the file,
/// and its mode before it was closed. A refusal is `PermissionDenied` and
/// says why and that the copy is left where it is.
pub fn open_stored(path: &Path) -> io::Result<(std::fs::File, u32)> {
    let (dir, name) = super::split(path, false)?;
    let fd = match rustix::fs::openat(
        &dir,
        name,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
        Mode::empty(),
    ) {
        Ok(fd) => fd,
        Err(rustix::io::Errno::LOOP) => return Err(refusal(path, "is a link")),
        Err(e) => return Err(e.into()),
    };
    let st = rustix::fs::fstat(&fd)?;
    if let Some(why) = refused_why(FileType::from_raw_mode(st.st_mode), st.st_uid) {
        return Err(refusal(path, &why));
    }
    let mode = super::mode_of(&st) & 0o7777;
    if mode & 0o077 != 0 {
        rustix::fs::fchmod(&fd, Mode::from_raw_mode(st.st_mode & 0o700))?;
        let _ = super::say_once(
            path,
            &format!(
                "spyc: {} was open to other users (mode {:o}); it is {:o} now",
                path.display(),
                mode & 0o777,
                mode & 0o700
            ),
        );
    }
    Ok((std::fs::File::from(fd), mode))
}

/// Whether a spyc has the stored copy `file` locked, this one too. NFS gives a file that
/// is open to read a shared lock alone.
pub fn is_held(file: &std::fs::File) -> bool {
    use rustix::fs::{FlockOperation, flock};
    flock(file, FlockOperation::NonBlockingLockShared) == Err(rustix::io::Errno::WOULDBLOCK)
}

/// Why the stored copy at `path` is refused, looked at without following
/// a link, or `None` when it is used or isn't there.
pub fn stored_refused(path: &Path) -> Option<String> {
    let (dir, name) = super::split(path, false).ok()?;
    let st = rustix::fs::statat(&dir, name, AtFlags::SYMLINK_NOFOLLOW).ok()?;
    refused_why(FileType::from_raw_mode(st.st_mode), st.st_uid)
}

fn refused_why(kind: FileType, owner: u32) -> Option<String> {
    let uid = super::this_uid();
    match kind {
        FileType::Symlink => Some("is a link".into()),
        FileType::RegularFile if owner != uid => Some(format!(
            "belongs to {}, not this user (uid {uid})",
            super::owner_name(owner)
        )),
        FileType::RegularFile => None,
        _ => Some("isn't a plain file".into()),
    }
}

fn refusal(path: &Path, why: &str) -> io::Error {
    io::Error::new(
        io::ErrorKind::PermissionDenied,
        format!(
            "{} {why}, so spyc refused it; it is left as it is there",
            path.display()
        ),
    )
}

/// Say on stderr, once a run for `path`, that the stored copy there was
/// refused or moved aside: `line`, whole.
pub fn say_refused(path: &Path, line: &str) {
    let _ = super::say_once(path, line);
}
