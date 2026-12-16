//! The one file an upgrade runs (decision L).
//!
//! A jar validates, holds and `exec`s one file, in its store or a copy of its
//! own, and never looks the named path up again, so a file replaced at that
//! path after validation never runs.
//!
//! A store is a directory of entries, `<store>/<entry>/spyc-jar`, which spyc
//! writes and names (by the SHA-256 it computed). A jar's store is the
//! directory two levels above the file it runs from, and only when that
//! directory holds [`MARKER`] and is the user's, `0700` and not a link: a jar
//! run from a scratch path (tests, `cargo run`) would otherwise take an
//! arbitrary directory for one. A jar with no store keeps its copies in
//! [`COPIES`] beside its socket. Either way a copy is written whole, under a
//! name of its own, and nothing is ever written to an entry twice. The jar
//! hashes nothing. Only a regular file of at most [`MAX_BINARY`] bytes is
//! copied, opened without blocking (a FIFO would wait for a writer, a device
//! never ends), and a copy for an upgrade that didn't happen is removed
//! ([`remove_copy`]): review finding A3.
//!
//! A debug build's first lock of a copy, or the open of its entry to lock,
//! fails once with the error `SPYC_JAR_LOCK_FAULT` names ([`lock_fault`]); a
//! release build has no such hook.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context, bail};

/// The file whose presence makes a directory a store.
pub const MARKER: &str = ".spyc-jar-store";
/// An entry's binary: `<store>/<entry>/spyc-jar`.
pub const ENTRY_FILE: &str = "spyc-jar";
/// Where a jar with no store keeps its copies, beside its socket.
pub const COPIES: &str = "jar-bin";
/// The largest file an upgrade copies. A jar's binary is a few megabytes;
/// the bound keeps a path named by mistake from filling the disk.
pub const MAX_BINARY: u64 = 256 << 20;

/// The one file an upgrade runs, and whether the jar made it for this
/// upgrade (a copy, [`remove_copy`]'s once the upgrade fails) or found it
/// (a store entry, never removed).
///
/// A copy made now comes with its lock.
#[derive(Debug)]
pub struct OneFile {
    pub path: PathBuf,
    pub copied: bool,
    pub lock: Option<CopyLock>,
}

/// A shared lock on a copy's entry, held by the jar that made or keeps it.
///
/// It is held from the copy's making until its upgrade ends: spyc's sweep
/// removes only a copy it can lock alone (the owner's ruling on refuter
/// round 3's sweep). Let go when dropped, and at an `exec`.
#[derive(Debug)]
pub struct CopyLock {
    _held: std::os::fd::OwnedFd,
}

impl CopyLock {
    /// Lock the entry directory `name` of the folder open at `at` (the
    /// entry at `entry`), never through a link.
    ///
    /// `None` where the file system refuses a directory's lock, which fails
    /// the sweep's lock too, so the sweep leaves the copy alone. Any other
    /// failure is an error: a copy kept unlocked on a file system that
    /// takes locks would be swept by its age alone.
    fn take_at(
        at: std::os::fd::BorrowedFd<'_>,
        name: &Path,
        entry: &Path,
    ) -> anyhow::Result<Option<Self>> {
        use rustix::fs::{FlockOperation, Mode, OFlags};
        let fd = lock_fault("open")
            .and_then(|()| {
                rustix::fs::openat(
                    at,
                    name,
                    OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                    Mode::empty(),
                )
            })
            // A std error, which the upgrade reads for whose fault it is:
            // running out of descriptors is the machine's (reason 5).
            .map_err(std::io::Error::from)
            .with_context(|| format!("open {}", entry.display()))?;
        loop {
            let locked = lock_fault("lock")
                .and_then(|()| rustix::fs::flock(&fd, FlockOperation::LockShared));
            match locked {
                Ok(()) => return Ok(Some(Self { _held: fd })),
                Err(rustix::io::Errno::INTR) => {}
                Err(e) if locks_refused(e) => return Ok(None),
                Err(e) => {
                    return Err(std::io::Error::from(e))
                        .with_context(|| format!("lock {}", entry.display()));
                }
            }
        }
    }
    /// [`Self::take_at`] for the entry directory at `entry`.
    #[cfg(test)]
    fn take(entry: &Path) -> anyhow::Result<Option<Self>> {
        Self::take_at(rustix::fs::CWD, entry, entry)
    }
}

/// The error a debug build's first lock of a copy fails with, once, when
/// `SPYC_JAR_LOCK_FAULT` names it (`INTR`, `NOLCK` or `MFILE`): a signal,
/// a file system's refusal, and any other failure, which no test's file
/// system gives at will. `open:MFILE` fails the open of the entry to lock
/// instead, at `step` `open`; any other value is the lock's, `lock`.
#[cfg(debug_assertions)]
fn lock_fault(step: &str) -> rustix::io::Result<()> {
    use rustix::io::Errno;
    use std::sync::atomic::{AtomicBool, Ordering};
    static FAILED: AtomicBool = AtomicBool::new(false);
    let asked = crate::knobs::var("SPYC_JAR_LOCK_FAULT").unwrap_or_default();
    let (at, name) = asked.split_once(':').unwrap_or(("lock", asked.as_str()));
    if at != step {
        return Ok(());
    }
    let e = match name {
        "INTR" => Errno::INTR,
        "NOLCK" => Errno::NOLCK,
        "MFILE" => Errno::MFILE,
        _ => return Ok(()),
    };
    if FAILED.swap(true, Ordering::SeqCst) {
        Ok(())
    } else {
        Err(e)
    }
}

#[cfg(not(debug_assertions))]
#[allow(clippy::unnecessary_wraps)]
const fn lock_fault(_: &str) -> rustix::io::Result<()> {
    Ok(())
}

/// Whether `e` is a file system refusing a directory's lock: `ENOLCK`, or
/// `EOPNOTSUPP` (Linux), or `ENOTSUP` (macOS, where the two differ).
fn locks_refused(e: rustix::io::Errno) -> bool {
    use rustix::io::Errno;
    e == Errno::NOLCK || e == Errno::OPNOTSUPP || e == Errno::NOTSUP
}

/// Copies an upgrade made or took and hasn't kept, and the locks it holds.
///
/// The copies are removed and the locks let go when it is dropped, however
/// the upgrade ends. Dropped by a panic's unwinding, it hands them to a thread
/// of its own, so a removal a file system that hangs holds keeps neither
/// the panic's answer nor anything the upgrade held.
#[derive(Default)]
pub struct Leftovers {
    copies: Vec<PathBuf>,
    locks: Vec<(PathBuf, CopyLock)>,
}

impl Leftovers {
    /// `copy` goes when the upgrade ends.
    pub fn add(&mut self, copy: &Path) {
        if !self.copies.iter().any(|c| c == copy) {
            self.copies.push(copy.to_path_buf());
        }
    }

    /// `lock`, on `copy`, is let go when the upgrade ends.
    pub fn hold(&mut self, copy: &Path, lock: CopyLock) {
        self.locks.push((copy.to_path_buf(), lock));
    }

    /// `copy` is kept after all, and its lock with it.
    pub fn keep(&mut self, copy: &Path) -> Option<CopyLock> {
        self.copies.retain(|c| c != copy);
        let at = self.locks.iter().position(|(c, _)| c == copy)?;
        Some(self.locks.swap_remove(at).1)
    }

    /// Remove the copies, then let the locks go.
    fn clear(copies: Vec<PathBuf>, locks: Vec<(PathBuf, CopyLock)>) {
        for copy in copies {
            // A debug build's removal may be held here, as a hung file
            // system would hold it.
            crate::pause::at("copy-removing");
            remove_copy(&copy);
        }
        drop(locks);
    }
}

impl Drop for Leftovers {
    fn drop(&mut self) {
        let (copies, locks) = (
            std::mem::take(&mut self.copies),
            std::mem::take(&mut self.locks),
        );
        if !std::thread::panicking() {
            return Self::clear(copies, locks);
        }
        // A thread the OS refuses leaves the copies to a sweep, which takes
        // them once their locks have gone with this process's descriptors.
        let _ = crate::threads::start_contained("jar-copy-clear", move || {
            Self::clear(copies, locks);
        });
    }
}

/// Why a directory isn't one a jar, or spyc, trusts.
#[derive(Debug)]
pub enum Untrusted {
    /// It couldn't be looked at.
    Unseen(std::io::Error),
    /// It isn't a directory: a link, or anything else.
    NotADirectory,
    /// It isn't a regular file: a directory, a FIFO, a device.
    NotAFile,
    /// It belongs to another uid, the one held.
    Owner(u32),
    /// Others can reach it: its mode.
    Open(u32),
}

/// The one rule before a jar or spyc trusts a directory.
///
/// Given what `lstat` or `fstat` says of it: a directory, not a link,
/// owned by `uid` and closed to everyone else. spyc's state directory and
/// the jars' socket directories are checked by it too (the owner's ruling of
/// 2026-12-14, condition 2).
pub const fn trusted(is_dir: bool, owner: u32, mode: u32, uid: u32) -> Result<(), Untrusted> {
    if !is_dir {
        return Err(Untrusted::NotADirectory);
    }
    if owner != uid {
        return Err(Untrusted::Owner(owner));
    }
    if mode & 0o077 != 0 {
        return Err(Untrusted::Open(mode & 0o777));
    }
    Ok(())
}

/// The one rule before a jar runs or copies a file.
///
/// Given what `fstat` says of the file it opened: a regular file owned by
/// `uid` that no one else can write. What it holds is then the user's,
/// wherever its path led.
pub const fn trusted_file(is_file: bool, owner: u32, mode: u32, uid: u32) -> Result<(), Untrusted> {
    if !is_file {
        return Err(Untrusted::NotAFile);
    }
    if owner != uid {
        return Err(Untrusted::Owner(owner));
    }
    if mode & 0o022 != 0 {
        return Err(Untrusted::Open(mode & 0o777));
    }
    Ok(())
}

/// [`trusted`] for the directory at `dir`, never followed if it is a link.
pub fn trust_dir(dir: &Path, uid: u32) -> Result<(), Untrusted> {
    use std::os::unix::fs::MetadataExt;
    let meta = dir.symlink_metadata().map_err(Untrusted::Unseen)?;
    trusted(meta.file_type().is_dir(), meta.uid(), meta.mode(), uid)
}

/// `dir` is a directory, not a link, owned by this user and closed to
/// everyone else ([`trust_dir`]).
pub fn private_dir(dir: &Path) -> anyhow::Result<()> {
    let uid = rustix::process::getuid().as_raw();
    match trust_dir(dir, uid) {
        Ok(()) => Ok(()),
        Err(Untrusted::Unseen(e)) => {
            Err(anyhow::Error::from(e).context(format!("look at {}", dir.display())))
        }
        Err(_) => bail!(
            "{} must be a directory of uid {uid}'s, mode 0700 and not a link",
            dir.display()
        ),
    }
}

/// Close `dir` to everyone else when it is this user's own directory, not a
/// link, that others could reach: the copies directory of a jar with no
/// store, opened by someone since (the owner's ruling on #1723). One that
/// isn't this user's, or is a link, is left alone for [`private_dir`] to
/// refuse, naming it, and so is one its owner can't read, which can't be
/// opened to close. Opened without following a link, it is checked and
/// closed through that one descriptor: a link put in its place meanwhile is
/// never followed.
fn close_if_own(dir: &Path) {
    use rustix::fs::{Mode, OFlags};
    let Ok(fd) = rustix::fs::open(
        dir,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    ) else {
        return;
    };
    let own = rustix::fs::fstat(&fd).is_ok_and(|m| {
        m.st_uid == rustix::process::getuid().as_raw()
            && Mode::from_raw_mode(m.st_mode).intersects(Mode::RWXG | Mode::RWXO)
    });
    if own {
        // Checked, not yet closed.
        crate::pause::at("copies-closing");
        let _ = rustix::fs::fchmod(&fd, Mode::RWXU);
    }
}

/// The store `image` belongs to, when it runs from one.
pub fn store_of(image: &Path) -> Option<PathBuf> {
    if image.file_name()? != ENTRY_FILE {
        return None;
    }
    let store = image.parent()?.parent()?;
    let marked = store
        .join(MARKER)
        .symlink_metadata()
        .is_ok_and(|m| m.is_file());
    (marked && private_dir(store).is_ok()).then(|| store.to_path_buf())
}

/// `build`, as `describe` and `upgraded` give it: the name of the entry, or
/// of the jar's own copy, that `image` is; empty for a jar run from anywhere
/// else.
pub fn build_of(image: &Path, copies: &Path) -> String {
    let in_copies = image.file_name().is_some_and(|f| f == ENTRY_FILE)
        && image.parent().and_then(Path::parent) == Some(copies);
    if store_of(image).is_none() && !in_copies {
        return String::new();
    }
    image
        .parent()
        .and_then(Path::file_name)
        .map_or_else(String::new, |n| n.to_string_lossy().into_owned())
}

/// The one file an upgrade to `named` runs.
///
/// `named` itself when it's an entry of `store`, or a copy written whole
/// into `store`, or into `copies` for a jar with none. `kept`, a copy an
/// earlier, busy upgrade to the same path made, is that copy when
/// [`still_a_copy_of`] it. `named` must be absolute.
pub fn one_file(
    named: &Path,
    store: Option<&Path>,
    copies: &Path,
    kept: Option<&Path>,
) -> anyhow::Result<OneFile> {
    if !named.is_absolute() {
        bail!("{} isn't an absolute path", named.display());
    }
    if let Some(store) = store
        && store_of(named).is_some_and(|s| same_dir(&s, store))
    {
        entry_file(named)?;
        return Ok(OneFile {
            path: named.to_path_buf(),
            copied: false,
            lock: None,
        });
    }
    let dir = if let Some(s) = store {
        s.to_path_buf()
    } else {
        use std::os::unix::fs::DirBuilderExt;
        match std::fs::DirBuilder::new().mode(0o700).create(copies) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => close_if_own(copies),
            Err(e) => return Err(e).with_context(|| format!("create {}", copies.display())),
        }
        private_dir(copies)?;
        copies.to_path_buf()
    };
    if let Some(kept) = kept
        && still_a_copy_of(kept, named, &dir)
    {
        return Ok(OneFile {
            path: kept.to_path_buf(),
            copied: true,
            lock: None,
        });
    }
    write_whole(named, &dir).map(|(path, lock)| OneFile {
        path,
        copied: true,
        lock,
    })
}

/// A store entry's file runs only when it is what spyc put there: a regular
/// file of this user's, not a link, that no one else can write, in an entry
/// directory of this user's that isn't a link. The store above it is
/// private ([`store_of`]), so no one else reaches in.
fn entry_file(file: &Path) -> anyhow::Result<()> {
    use std::os::unix::fs::MetadataExt;
    let uid = rustix::process::getuid().as_raw();
    let entry = file
        .parent()
        .with_context(|| format!("{} has no entry", file.display()))?;
    let held_in = entry
        .symlink_metadata()
        .with_context(|| format!("look at {}", entry.display()))?;
    if !held_in.file_type().is_dir() || held_in.uid() != uid {
        bail!(
            "{} must be a directory of uid {uid}'s, not a link; the upgrade doesn't run what it holds",
            entry.display()
        );
    }
    let meta = file
        .symlink_metadata()
        .with_context(|| format!("look at {}", file.display()))?;
    if trusted_file(meta.file_type().is_file(), meta.uid(), meta.mode(), uid).is_err() {
        bail!(
            "{} must be a regular file of uid {uid}'s that no one else can write, not a link; \
             the upgrade doesn't run it",
            file.display()
        );
    }
    Ok(())
}

/// Whether `kept`, a copy kept after a busy upgrade, may run for `named`.
///
/// The owner's ruling on refuter round 2's R2. It is checked as a store entry
/// is (an entry of `dir`, `0700` and this user's, its file a regular one
/// of this user's that nobody can write, no link anywhere), and the same
/// bytes as `named` now. Content, not a file's times or size, says it's
/// unchanged. A copy reused this way is one whose first run macOS has
/// already checked.
pub fn still_a_copy_of(kept: &Path, named: &Path, dir: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    let Some(entry) = kept.parent() else {
        return false;
    };
    if kept.file_name().is_none_or(|f| f != ENTRY_FILE)
        || entry.parent() != Some(dir)
        || private_dir(entry).is_err()
    {
        return false;
    }
    let own_and_closed = kept.symlink_metadata().is_ok_and(|m| {
        m.file_type().is_file()
            && m.uid() == rustix::process::getuid().as_raw()
            && m.mode() & 0o222 == 0
    });
    own_and_closed && same_bytes(kept, named).unwrap_or(false)
}

/// Whether `a` and `b` hold the same bytes: each opened as
/// [`open_binary`] opens a binary, and read through.
fn same_bytes(one: &Path, other: &Path) -> anyhow::Result<bool> {
    let ((first, first_len), (second, second_len)) = (open_binary(one)?, open_binary(other)?);
    if first_len != second_len {
        return Ok(false);
    }
    let mut first = std::io::BufReader::new(first);
    let mut second = std::io::BufReader::new(second);
    let (mut ours, mut theirs) = (vec![0u8; 64 << 10], vec![0u8; 64 << 10]);
    loop {
        let read = first.read(&mut ours)?;
        if read == 0 {
            return Ok(second.read(&mut theirs[..1])? == 0);
        }
        second.read_exact(&mut theirs[..read])?;
        if ours[..read] != theirs[..read] {
            return Ok(false);
        }
    }
}

/// Remove `copy`, a copy [`one_file`] made, with the entry it made for it.
pub fn remove_copy(copy: &Path) {
    let _ = std::fs::remove_file(copy);
    if let Some(entry) = copy.parent() {
        let _ = std::fs::remove_dir(entry);
    }
}

/// `src`, open for reading if it is a regular file of at most
/// [`MAX_BINARY`] bytes that is this user's and no one else can write
/// ([`trusted_file`]), judged by the file opened: a folder on its path
/// swapped for a link to another user's leads to a file of theirs, which is
/// refused. Opened without blocking, so a FIFO is refused rather than waited
/// on.
fn open_binary(src: &Path) -> anyhow::Result<(std::fs::File, u64)> {
    use rustix::fs::{Mode, OFlags};
    use std::os::unix::fs::MetadataExt;
    let fd = rustix::fs::open(
        src,
        OFlags::RDONLY | OFlags::NONBLOCK | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map_err(std::io::Error::from)
    .with_context(|| format!("open {}", src.display()))?;
    let file = std::fs::File::from(fd);
    let meta = file
        .metadata()
        .with_context(|| format!("look at {}", src.display()))?;
    if !meta.file_type().is_file() {
        bail!("{} isn't a regular file", src.display());
    }
    let uid = rustix::process::getuid().as_raw();
    if trusted_file(true, meta.uid(), meta.mode(), uid).is_err() {
        bail!(
            "{} is a file of uid {}'s, mode {:o}: only a file of uid {uid}'s that no one else \
             can write is copied or run",
            src.display(),
            meta.uid(),
            meta.mode() & 0o777
        );
    }
    if meta.len() > MAX_BINARY {
        bail!(
            "{} is {} bytes, more than a jar's binary ({MAX_BINARY})",
            src.display(),
            meta.len()
        );
    }
    Ok((file, meta.len()))
}

fn same_dir(a: &Path, b: &Path) -> bool {
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => a == b,
    }
}

/// `dir`, opened without following a link and held, if [`trusted`]: what
/// is made in it goes through this handle, so a link swapped in for `dir`,
/// or a folder above it, since redirects nothing.
fn held_dir(dir: &Path) -> anyhow::Result<std::os::fd::OwnedFd> {
    use rustix::fs::{FileType, Mode, OFlags};
    let fd = rustix::fs::open(
        dir,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map_err(std::io::Error::from)
    .with_context(|| format!("open {}", dir.display()))?;
    let st = rustix::fs::fstat(&fd).map_err(std::io::Error::from)?;
    let is_dir = FileType::from_raw_mode(st.st_mode) == FileType::Directory;
    #[allow(clippy::useless_conversion)]
    let mode = u32::from(st.st_mode);
    if trusted(is_dir, st.st_uid, mode, rustix::process::getuid().as_raw()).is_err() {
        bail!(
            "{} must be a directory of this user's, mode 0700 and not a link",
            dir.display()
        );
    }
    Ok(fd)
}

/// The name of an entry's binary while it is written.
const PARTIAL: &str = ".spyc-jar.partial";

/// Copy `src` into a new entry of `dir`, named after it and made unique:
/// written to a temporary name, synced, made `0555`, then renamed, so no
/// partial binary ever sits under an entry's name. The entry is made under
/// a hidden name, and locked ([`CopyLock`]) before it takes its own, where
/// the file system allows. Each step goes through `dir`'s handle
/// ([`held_dir`]) and the new entry's, never by a path.
fn write_whole(src: &Path, dir: &Path) -> anyhow::Result<(PathBuf, Option<CopyLock>)> {
    use rustix::fs::{AtFlags, Mode, OFlags};
    use std::os::fd::AsFd;
    let stem = src
        .file_name()
        .map_or_else(|| "jar".into(), |n| n.to_string_lossy().into_owned());
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let name = format!("{stem}.{:x}.{nanos:x}", std::process::id());
    let hidden = format!(".{name}.making");
    let (entry, making) = (dir.join(&name), dir.join(&hidden));
    let (from, _) = open_binary(src)?;
    let held = held_dir(dir)?;
    rustix::fs::mkdirat(&held, hidden.as_str(), Mode::RWXU)
        .map_err(std::io::Error::from)
        .with_context(|| format!("create {}", making.display()))?;
    let at = match rustix::fs::openat(
        &held,
        hidden.as_str(),
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    ) {
        Ok(at) => at,
        Err(e) => {
            let _ = rustix::fs::unlinkat(&held, hidden.as_str(), AtFlags::REMOVEDIR);
            return Err(std::io::Error::from(e))
                .with_context(|| format!("open {}", making.display()));
        }
    };
    let made = (|| -> anyhow::Result<Option<CopyLock>> {
        let lock = CopyLock::take_at(held.as_fd(), Path::new(&hidden), &making)?;
        let fd = rustix::fs::openat(
            &at,
            PARTIAL,
            OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::RUSR | Mode::WUSR,
        )
        .map_err(std::io::Error::from)
        .with_context(|| format!("create {}", making.join(PARTIAL).display()))?;
        let mut to = std::fs::File::from(fd);
        // A file that grows while it is copied stops at the bound, refused.
        let n = std::io::copy(&mut from.take(MAX_BINARY + 1), &mut to)
            .with_context(|| format!("copy {}", src.display()))?;
        if n > MAX_BINARY {
            bail!(
                "{} grew past {MAX_BINARY} bytes as it was copied",
                src.display()
            );
        }
        to.flush()?;
        to.sync_all()?;
        let readable = Mode::RUSR | Mode::XUSR | Mode::RGRP | Mode::XGRP | Mode::ROTH | Mode::XOTH;
        rustix::fs::fchmod(&to, readable).map_err(std::io::Error::from)?;
        rustix::fs::renameat(&at, PARTIAL, &at, ENTRY_FILE).map_err(std::io::Error::from)?;
        let _ = rustix::fs::fsync(&at);
        rustix::fs::renameat(&held, hidden.as_str(), &held, name.as_str())
            .map_err(std::io::Error::from)
            .with_context(|| format!("name {}", entry.display()))?;
        let _ = rustix::fs::fsync(&held);
        Ok(lock)
    })();
    match made {
        Ok(lock) => Ok((entry.join(ENTRY_FILE), lock)),
        Err(e) => {
            let _ = rustix::fs::unlinkat(&at, PARTIAL, AtFlags::empty());
            let _ = rustix::fs::unlinkat(&at, ENTRY_FILE, AtFlags::empty());
            let _ = rustix::fs::unlinkat(&held, hidden.as_str(), AtFlags::REMOVEDIR);
            Err(e)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    /// A directory of the test's own, removed when it's dropped.
    struct Tmp(PathBuf);

    impl Tmp {
        fn new(name: &str) -> Self {
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let dir = std::env::temp_dir().join(format!("jar-store-{name}-{nanos}"));
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn private(path: &Path) {
        std::fs::create_dir_all(path).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).unwrap();
    }

    fn binary(path: &Path) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, b"#!/bin/sh\n").unwrap();
    }

    /// Refuter round 4: only a file system's refusal of directory locks lets
    /// a copy go unlocked. Any other failure fails the copy, which unlocked
    /// would go by its age alone.
    #[test]
    fn a_copy_goes_unlocked_only_where_its_file_system_refuses_locks() {
        use rustix::io::Errno;
        for e in [Errno::NOLCK, Errno::OPNOTSUPP, Errno::NOTSUP] {
            assert!(locks_refused(e), "{e:?} is a refusal");
        }
        for e in [
            Errno::MFILE,
            Errno::NFILE,
            Errno::NOMEM,
            Errno::BADF,
            Errno::IO,
        ] {
            assert!(!locks_refused(e), "{e:?} fails the copy");
        }
        let tmp = Tmp::new("unlockable");
        assert!(
            CopyLock::take(&tmp.path().join("gone")).is_err(),
            "a lock that can't be opened fails the copy"
        );
        assert!(CopyLock::take(tmp.path()).expect("a lock").is_some());
    }

    #[test]
    fn a_store_is_marked_private_and_two_levels_up() {
        let tmp = Tmp::new("marked");
        let store = tmp.path().join("store");
        private(&store);
        let image = store.join("abc123").join(ENTRY_FILE);
        binary(&image);
        assert_eq!(store_of(&image), None, "no marker, no store");
        std::fs::write(store.join(MARKER), b"").unwrap();
        assert_eq!(store_of(&image), Some(store.clone()));
        assert_eq!(build_of(&image, Path::new("/nowhere")), "abc123");
        std::fs::set_permissions(&store, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(store_of(&image), None, "open to others");
        std::fs::set_permissions(&store, std::fs::Permissions::from_mode(0o700)).unwrap();
        let other = image.with_file_name("not-spyc-jar");
        binary(&other);
        assert_eq!(store_of(&other), None, "not an entry's binary");
        let linked = tmp.path().join("linked");
        std::os::unix::fs::symlink(&store, &linked).unwrap();
        assert_eq!(
            store_of(&linked.join("abc123").join(ENTRY_FILE)),
            None,
            "a link"
        );
    }

    #[test]
    fn an_entry_is_used_as_it_is_and_anything_else_is_copied_whole() {
        let tmp = Tmp::new("copies");
        let store = tmp.path().join("store");
        private(&store);
        std::fs::write(store.join(MARKER), b"").unwrap();
        let entry = store.join("abc123").join(ENTRY_FILE);
        binary(&entry);
        let copies = tmp.path().join("copies");
        let found = one_file(&entry, Some(&store), &copies, None).unwrap();
        assert_eq!((found.path, found.copied), (entry, false));

        let loose = tmp.path().join("jar-next");
        std::fs::write(&loose, b"the new binary").unwrap();
        let into_store = one_file(&loose, Some(&store), &copies, None).unwrap();
        assert!(into_store.copied);
        let into_store = into_store.path;
        assert_eq!(store_of(&into_store).as_deref(), Some(store.as_path()));
        assert_eq!(std::fs::read(&into_store).unwrap(), b"the new binary");
        let mode = std::fs::metadata(&into_store).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o555);
        assert!(build_of(&into_store, &copies).starts_with("jar-next."));
        std::fs::write(&loose, b"swapped").unwrap();
        assert_eq!(
            std::fs::read(&into_store).unwrap(),
            b"the new binary",
            "a copy, not a link"
        );

        let without = one_file(&loose, None, &copies, None).unwrap().path;
        assert_eq!(without.parent().unwrap().parent().unwrap(), copies);
        assert!(build_of(&without, &copies).starts_with("jar-next."));
        let again = one_file(&loose, None, &copies, None).unwrap().path;
        assert_ne!(again, without, "every copy under a name of its own");

        assert!(one_file(Path::new("relative/spyc-jar"), Some(&store), &copies, None).is_err());
        assert!(one_file(&tmp.path().join("missing"), None, &copies, None).is_err());
        let left: Vec<_> = std::fs::read_dir(&copies).unwrap().collect();
        assert_eq!(
            left.len(),
            2,
            "a failed copy leaves nothing behind: {left:?}"
        );
        remove_copy(&again);
        let left: Vec<_> = std::fs::read_dir(&copies).unwrap().collect();
        assert_eq!(left.len(), 1, "a removed copy takes its entry: {left:?}");
    }

    /// A store entry whose file was replaced, by a link or by a file others
    /// can write, is never run on an upgrade: only what spyc put there runs.
    #[test]
    fn a_replaced_entry_file_is_never_run() {
        let tmp = Tmp::new("replaced");
        let store = tmp.path().join("store");
        private(&store);
        std::fs::write(store.join(MARKER), b"").unwrap();
        let entry = store.join("abc123").join(ENTRY_FILE);
        private(entry.parent().unwrap());
        let elsewhere = tmp.path().join("elsewhere");
        binary(&elsewhere);
        std::os::unix::fs::symlink(&elsewhere, &entry).unwrap();
        let copies = tmp.path().join("copies");
        let ran = one_file(&entry, Some(&store), &copies, None);
        assert!(ran.is_err(), "a link in an entry's place was run: {ran:?}");
        std::fs::remove_file(&entry).unwrap();
        binary(&entry);
        std::fs::set_permissions(&entry, std::fs::Permissions::from_mode(0o770)).unwrap();
        let ran = one_file(&entry, Some(&store), &copies, None);
        assert!(ran.is_err(), "an entry others can write was run: {ran:?}");
        std::fs::set_permissions(&entry, std::fs::Permissions::from_mode(0o700)).unwrap();
        let found = one_file(&entry, Some(&store), &copies, None).unwrap();
        assert_eq!(
            (found.path, found.copied),
            (entry, false),
            "premise: the entry spyc put there runs"
        );
    }

    /// Review finding A3: only a regular file of at most `MAX_BINARY` bytes
    /// is copied, and one that isn't is refused at once, leaving nothing: a
    /// FIFO without blocking for a writer, a device without reading it.
    #[test]
    fn only_a_regular_file_of_a_binarys_size_is_copied() {
        let tmp = Tmp::new("refused");
        let copies = tmp.path().join("copies");
        let fifo = tmp.path().join("fifo");
        assert!(
            std::process::Command::new("mkfifo")
                .arg(&fifo)
                .status()
                .unwrap()
                .success()
        );
        let huge = tmp.path().join("huge");
        std::fs::File::create(&huge)
            .unwrap()
            .set_len(MAX_BINARY + 1)
            .unwrap();
        let dir = tmp.path().join("a-directory");
        std::fs::create_dir(&dir).unwrap();
        for named in [fifo.as_path(), Path::new("/dev/null"), &huge, &dir] {
            let refused = one_file(named, None, &copies, None);
            assert!(
                refused.is_err(),
                "{} is refused: {refused:?}",
                named.display()
            );
        }
        let left: Vec<_> = std::fs::read_dir(&copies).unwrap().collect();
        assert!(left.is_empty(), "a refused file leaves nothing: {left:?}");
    }

    /// A file of another user's, or one others can write, is never copied
    /// for an upgrade, into a store or a jar's own copies: a folder on its
    /// path swapped for a link to another user's leads to a file of theirs
    /// (refuter round 3, finding 1). Root's `/etc/passwd` is another user's;
    /// a file open to others stands in for one a test can't make without
    /// root.
    #[test]
    fn a_file_of_another_user_or_open_to_others_is_never_copied() {
        let tmp = Tmp::new("theirs");
        let store = tmp.path().join("store");
        private(&store);
        std::fs::write(store.join(MARKER), b"").unwrap();
        let copies = tmp.path().join("copies");
        let open = tmp.path().join("open-to-others");
        std::fs::write(&open, b"#!/bin/sh\n").unwrap();
        std::fs::set_permissions(&open, std::fs::Permissions::from_mode(0o777)).unwrap();
        let mut theirs = vec![open.clone()];
        let passwd = Path::new("/etc/passwd");
        if rustix::process::getuid().as_raw() != 0 && passwd.is_file() {
            theirs.push(passwd.to_path_buf());
        }
        for named in &theirs {
            for (into, label) in [(Some(store.as_path()), "the store"), (None, "its copies")] {
                let outcome = one_file(named, into, &copies, None);
                assert!(
                    outcome.is_err(),
                    "{} was copied into {label}: {outcome:?}",
                    named.display()
                );
            }
        }
        let left: Vec<_> = std::fs::read_dir(&store)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .filter(|n| n != MARKER)
            .collect();
        assert!(left.is_empty(), "a refused file leaves nothing: {left:?}");
        std::fs::set_permissions(&open, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(
            one_file(&open, Some(&store), &copies, None).is_ok_and(|f| f.copied),
            "premise: the user's own file is copied"
        );
    }

    /// A copy is made through the handle of the folder it goes in, opened
    /// without following a link: a link in that folder's place, as one
    /// swapped in after its check, leads the copy nowhere.
    #[test]
    fn a_copy_is_never_written_through_a_link_in_its_folders_place() {
        let tmp = Tmp::new("linked-store");
        let real = tmp.path().join("real");
        private(&real);
        let linked = tmp.path().join("linked");
        std::os::unix::fs::symlink(&real, &linked).unwrap();
        let source = tmp.path().join("jar-next");
        std::fs::write(&source, b"the new binary").unwrap();
        let written = write_whole(&source, &linked);
        assert!(
            written.is_err(),
            "a copy went through the link: {written:?}"
        );
        assert_eq!(
            std::fs::read_dir(&real).unwrap().count(),
            0,
            "nothing is made where the link leads"
        );
        assert!(
            write_whole(&source, &real).is_ok(),
            "premise: the folder itself takes the copy"
        );
    }

    /// A copy is made only in a folder of this user's that no one else can
    /// reach (`held_dir`'s check): one open to others is refused, and
    /// nothing is made in it.
    #[test]
    fn a_copy_is_never_written_into_a_folder_others_can_reach() {
        let tmp = Tmp::new("open-store");
        let open = tmp.path().join("open");
        private(&open);
        std::fs::set_permissions(&open, std::fs::Permissions::from_mode(0o755)).unwrap();
        let source = tmp.path().join("jar-next");
        std::fs::write(&source, b"the new binary").unwrap();
        let written = write_whole(&source, &open);
        assert!(
            written.is_err(),
            "a copy went into a folder others can reach: {written:?}"
        );
        assert_eq!(
            std::fs::read_dir(&open).unwrap().count(),
            0,
            "nothing is made there"
        );
    }
}
