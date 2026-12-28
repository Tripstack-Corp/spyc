//! A folder that its owner can't write in, opened to them while spyc does what they asked
//! for in it: a second copy onto the copy of a read-only folder, and the removal of one.
//!
//! It keeps the folder's mode. Only what its owner lacked is added, so it is never open to
//! more for anyone else, and that is taken off again as [`Opened`] drops: after a failure
//! and a panic too. A spyc that ends in between takes it off as well, from a signal's
//! handler too ([`close_now`]), for which each opened folder has a place in [`OPENED`] from
//! before it is opened until after it is closed. A spyc that is killed leaves it open.
//!
//! The folder is known by a handle, so it is that one that is closed again, wherever it was
//! moved, and never what a link in its place leads to.

use super::apart;
use crate::signals_elsewhere::SignalsElsewhere;
use rustix::fs::{AtFlags, CWD, Dir, Mode, OFlags, RawMode, fchmod, fstat, openat, unlinkat};
use rustix::io::Errno;
use std::ffi::OsStr;
use std::fs::Metadata;
use std::io;
use std::os::fd::{AsFd, AsRawFd as _, BorrowedFd, OwnedFd, RawFd};
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// The folders that are open, or about to be: each its handle's number, what was added
/// from [`ADDED`] on, and the two flags. 0 is a free place. A folder there is no place for
/// isn't opened. One in another each take one, so there is room for a deep tree.
static OPENED: [AtomicU64; 128] = [const { AtomicU64::new(0) }; 128];

const ADDED: u32 = 32;
const TAKEN: u64 = 1 << 62;
/// The folder is open. Until then it may be about to be.
const IS_OPEN: u64 = 1 << 63;

/// A folder that is open to its owner until this drops.
pub(super) struct Opened {
    /// `None` once it is dropped.
    folder: Option<OwnedFd>,
    added: Mode,
    place: &'static AtomicU64,
}

impl Opened {
    /// `None` when `folder` is open to its owner as it is, or can't be opened or closed
    /// again.
    fn of(folder: BorrowedFd<'_>) -> Option<Self> {
        let now = fstat(folder).ok()?;
        let mode = Mode::from_raw_mode(now.st_mode);
        let added = Mode::RWXU.difference(mode);
        // The system takes that bit off with any change by one who isn't of the group.
        let loses = mode.contains(Mode::SGID) && !is_of(now.st_gid);
        if added.is_empty() || loses {
            return None;
        }
        let folder = folder.try_clone_to_owned().ok()?;
        let number = u64::try_from(folder.as_raw_fd()).ok()?;
        let entry = TAKEN | u64::from(added.bits()) << ADDED | number;
        // A signal on this thread would wait for it to be open.
        let _elsewhere = SignalsElsewhere::now();
        apart::has_places();
        let place = OPENED.iter().find(|place| {
            let put = place.compare_exchange(0, entry, Ordering::SeqCst, Ordering::SeqCst);
            put.is_ok()
        })?;
        let opened = Self {
            folder: Some(folder),
            added,
            place,
        };
        apart::unless_ending().ok()?;
        fchmod(opened.folder.as_ref()?, mode.union(added)).ok()?;
        place.store(entry | IS_OPEN, Ordering::SeqCst);
        apart::reached("folder.opened");
        Some(opened)
    }
}

impl Drop for Opened {
    fn drop(&mut self) {
        let Some(folder) = self.folder.take() else {
            return;
        };
        close(folder.as_fd(), self.added);
        self.place.store(0, Ordering::SeqCst);
        // Whoever ends spyc looks at the places once it is ending, and may still have this
        // one: its handle's number is never another file's then.
        if apart::unless_ending().is_err() {
            std::mem::forget(folder);
        }
    }
}

/// Whether this user is of the group `gid`.
fn is_of(gid: u32) -> bool {
    use rustix::process::{getegid, getgroups};
    getegid().as_raw() == gid
        || getgroups().is_ok_and(|all| all.iter().any(|of| of.as_raw() == gid))
}

/// Take what was `added` from the mode of `folder`. What else changed in it stays. Two bare
/// system calls, which a signal's handler may make.
fn close(folder: BorrowedFd<'_>, added: Mode) {
    if let Ok(now) = fstat(folder) {
        let now = Mode::from_raw_mode(now.st_mode);
        if now.intersects(added) {
            let _ = fchmod(folder, now.difference(added));
        }
    }
}

/// Close every folder that is open, as spyc ends. Whether one is about to be opened, and
/// this is to be called again. It allocates nothing and takes no lock.
pub(super) fn close_now() -> bool {
    let mut again = false;
    for place in &OPENED {
        let entry = place.load(Ordering::SeqCst);
        if entry & IS_OPEN == 0 {
            again |= entry != 0;
            continue;
        }
        let number = RawFd::try_from(entry & u64::from(u32::MAX));
        let added = RawMode::try_from(entry >> ADDED & 0o700);
        if let (Ok(number), Ok(added)) = (number, added) {
            // SAFETY: a handle in a place is closed only once it is out of it and spyc
            // isn't ending, as it is here.
            let folder = unsafe { BorrowedFd::borrow_raw(number) };
            close(folder, Mode::from_raw_mode(added));
        }
    }
    again
}

/// The folder `name` in `at`, itself and no link to it.
fn folder_at(at: BorrowedFd<'_>, name: &Path) -> rustix::io::Result<OwnedFd> {
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    openat(at, name, flags, Mode::empty())
}

/// Open the folder `to`, which is there, for a second copy of one that is as `was` says.
/// `None` when it isn't closed to its owner as that one is: then it is no copy of it, or
/// needs no opening.
pub(super) fn for_a_second_copy(was: &Metadata, to: &Path) -> Option<Opened> {
    let folder = std::fs::File::from(folder_at(CWD, to).ok()?);
    let now = folder.metadata().ok()?;
    let alike = now.mode() & 0o700 == was.mode() & 0o700;
    alike.then(|| Opened::of(folder.as_fd())).flatten()
}

/// Whether more folders that are closed to their owner lie one in another in `path` than
/// there are free places, so that its removal would stop half way. One that holds nothing
/// needs no opening. What can't be looked at isn't counted, and nothing is closed to root.
pub(super) fn is_too_deep(path: &Path) -> bool {
    if rustix::process::geteuid().is_root() {
        return false;
    }
    let free = OPENED
        .iter()
        .filter(|place| place.load(Ordering::SeqCst) == 0);
    let free = free.count();
    let mut to_look_at = vec![(path.to_path_buf(), 0)];
    while let Some((at, around)) = to_look_at.pop() {
        let (Ok(md), Ok(held)) = (std::fs::symlink_metadata(&at), std::fs::read_dir(&at)) else {
            continue;
        };
        let mut held = held.filter_map(Result::ok).peekable();
        let opens = held.peek().is_some() && md.mode() & 0o700 != 0o700;
        let open = around + usize::from(opens);
        if open > free {
            return true;
        }
        let folders = held.filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()));
        to_look_at.extend(folders.map(|entry| (entry.path(), open)));
    }
    false
}

/// Remove the folder `path` and all in it, each folder opened while it is emptied. A link
/// goes itself, and nothing it leads to is touched.
pub(super) fn remove_closed(path: &Path) -> io::Result<()> {
    remove_at(CWD, path)
}

fn remove_at(at: BorrowedFd<'_>, name: &Path) -> io::Result<()> {
    let folder = match folder_at(at, name) {
        Ok(folder) => folder,
        Err(Errno::NOTDIR | Errno::LOOP) => return Ok(unlinkat(at, name, AtFlags::empty())?),
        Err(e) => return Err(e.into()),
    };
    let _opened = Opened::of(folder.as_fd());
    let mut names = Vec::new();
    for entry in Dir::read_from(&folder)? {
        let entry = entry?;
        let name = entry.file_name();
        if name != c"." && name != c".." {
            names.push(PathBuf::from(OsStr::from_bytes(name.to_bytes())));
        }
    }
    for name in &names {
        match remove_at(folder.as_fd(), name) {
            // By another program meanwhile.
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            done => done?,
        }
    }
    Ok(unlinkat(at, name, AtFlags::REMOVEDIR)?)
}
