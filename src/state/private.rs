//! The state directory's one way in. Every directory spyc makes under
//! `$XDG_STATE_HOME/spyc` is `0700` and every file `0600`, whatever the
//! umask; a directory there must be this user's and closed to everyone else
//! before spyc trusts what it holds ([`private_dir`], the check the jars'
//! socket directories go through too); no file in it is opened through a
//! link or read when it isn't this user's own; and no socket in it is
//! connected to unless it is this user's and this user's program listens
//! there ([`connect`]).
//!
//! A directory of this user's found open to others is closed to `0700` and
//! said once on stderr. One that isn't this user's stops spyc at its start
//! ([`settle_root`]): another user who can write there could plant a session
//! that `spyc -r` would run, or a consent that opens startup tabs unasked.

use std::io;
use std::os::fd::OwnedFd;
use std::path::{Path, PathBuf};

use crate::fs::atomic::{Step, did, sync_dir, sync_file};
use rustix::fs::{FileType, Mode, OFlags};
use spyc_jar::store::Untrusted;

mod creating;
mod held_folder;
mod linked;
mod listed_times;
mod run;
mod settle;
mod stored;
#[cfg(test)]
mod tests;
pub use held_folder::{HeldFolder, MAX_READ_BACK, edit_folder, note_beside};
pub use linked::{link_new, read_linked};
pub use run::{held_path, jar_path, member_path, run_path};
pub use settle::settle_root;
#[cfg(test)]
pub use settle::{settle_root_at, settle_root_in};
pub use stored::{open_stored, say_refused, stored_refused};

#[cfg(test)]
thread_local! {
    static AS_UID: std::cell::Cell<Option<u32>> = const { std::cell::Cell::new(None) };
}

/// The user spyc runs as, whose state this is.
pub fn this_uid() -> u32 {
    #[cfg(test)]
    if let Some(uid) = AS_UID.with(std::cell::Cell::get) {
        return uid;
    }
    rustix::process::getuid().as_raw()
}

/// Test-only: run `body` as though spyc ran as `uid`, so what this user made
/// reads as another user's.
#[cfg(test)]
pub fn as_uid<R>(uid: u32, body: impl FnOnce() -> R) -> R {
    AS_UID.with(|c| c.set(Some(uid)));
    let _g = std::mem::DropGuard::new((), |()| AS_UID.with(|c| c.set(None)));
    body()
}

/// The one check before spyc trusts a directory: `dir` is a directory, not a
/// link, owned by this user and closed to everyone else.
///
/// The rule is the jar crate's [`spyc_jar::store::trusted`], the one both use.
pub fn private_dir(dir: &Path) -> anyhow::Result<()> {
    let uid = this_uid();
    spyc_jar::store::trust_dir(dir, uid).map_err(|why| untrusted(dir, why, uid))
}

/// Why spyc doesn't trust the directory `dir`, in words.
fn untrusted(dir: &Path, why: Untrusted, uid: u32) -> anyhow::Error {
    match why {
        Untrusted::Unseen(e) => {
            anyhow::Error::from(e).context(format!("look at {}", dir.display()))
        }
        Untrusted::NotADirectory => anyhow::anyhow!(
            "{} isn't a directory (a link?); spyc doesn't trust it",
            dir.display()
        ),
        Untrusted::NotAFile => anyhow::anyhow!(
            "{} isn't a plain file; spyc doesn't trust it",
            dir.display()
        ),
        Untrusted::Owner(owner) => anyhow::anyhow!(
            "{} belongs to {}, not this user (uid {uid}); spyc doesn't trust it",
            dir.display(),
            owner_name(owner)
        ),
        Untrusted::Open(mode) => anyhow::anyhow!(
            "{} is open to others (mode {mode:o}); spyc doesn't trust it",
            dir.display()
        ),
    }
}

/// `uid`, with its login name where `/etc/passwd` has one.
pub fn owner_name(uid: u32) -> String {
    let name = std::fs::read_to_string("/etc/passwd")
        .ok()
        .and_then(|text| {
            text.lines().find_map(|line| {
                let mut fields = line.split(':');
                let name = fields.next()?;
                let id = fields.nth(1)?.parse::<u32>().ok()?;
                (id == uid).then(|| name.to_string())
            })
        });
    name.map_or_else(
        || format!("uid {uid}"),
        |name| format!("{name} (uid {uid})"),
    )
}

fn refused(e: anyhow::Error) -> io::Error {
    io::Error::new(io::ErrorKind::PermissionDenied, format!("{e:#}"))
}

/// Make `dir` and each directory above it that is missing, `0700`, and check
/// each through [`private_dir`]: under the state root, every one from the
/// root down; elsewhere, `dir` and those made. One of this user's open to
/// others is closed first ([`close`]).
pub fn make_dir(dir: &Path) -> io::Result<()> {
    if walk(dir, true)?.is_some() {
        return Ok(());
    }
    let mut chain: Vec<PathBuf> = Vec::new();
    let mut at = Some(dir);
    while let Some(p) = at {
        chain.push(p.to_path_buf());
        if p.symlink_metadata().is_ok() {
            break;
        }
        at = p.parent();
    }
    for p in chain.iter().rev() {
        make_one(p)?;
    }
    Ok(())
}

/// The state roots spyc checked at its start ([`settle_root`]), each held
/// open. An open under one walks down from its handle, a directory at a
/// time, so a link swapped in for the root, or for a folder above it, once
/// it was checked redirects nothing.
static HELD: std::sync::Mutex<Vec<(PathBuf, std::sync::Arc<OwnedFd>)>> =
    std::sync::Mutex::new(Vec::new());

fn hold(root: &Path, fd: OwnedFd) {
    let mut held = HELD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    held.retain(|(r, _)| r != root);
    held.push((root.to_path_buf(), std::sync::Arc::new(fd)));
}

/// The handle of the state root `dir` is under, and that root: the one held
/// since the start, or else the state root opened now as a step of
/// [`walk`] is. `None` for a directory outside the state root.
fn anchor(dir: &Path, create: bool) -> io::Result<Option<(OwnedFd, PathBuf)>> {
    let held = HELD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .iter()
        .filter(|(r, _)| dir.starts_with(r))
        .max_by_key(|(r, _)| r.as_os_str().len())
        .map(|(r, fd)| (r.clone(), fd.clone()));
    if let Some((root, fd)) = held
        // A root removed since spyc started is looked up again.
        && rustix::fs::fstat(&*fd)?.st_nlink > 0
    {
        return Ok(Some((rustix::io::fcntl_dupfd_cloexec(&*fd, 0)?, root)));
    }
    let Some(root) = crate::state::state_root().filter(|r| dir.starts_with(r)) else {
        return Ok(None);
    };
    Ok(Some((open_root(&root, create)?, root)))
}

/// The state root, opened as [`step`] opens a folder in it. The folders
/// above it are the user's own, made `0700` as XDG asks when missing;
/// [`settle_root`] checks them at the start.
fn open_root(root: &Path, create: bool) -> io::Result<OwnedFd> {
    use std::os::unix::fs::DirBuilderExt;
    let above = root
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let name = root
        .file_name()
        .ok_or_else(|| refused(anyhow::anyhow!("{} names no folder", root.display())))?;
    if create && above.symlink_metadata().is_err() {
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(above)?;
    }
    let at = rustix::fs::open(
        above,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC,
        Mode::empty(),
    )?;
    step(&at, name, root, create)
}

/// The folder `name` in the directory `at` (at `path`), made `0700` when
/// missing and `create`: opened without following a link, and only one of
/// this user's ([`spyc_jar::store::trusted`]), closed to everyone else
/// if it was open, said once.
fn step(at: &OwnedFd, name: &std::ffi::OsStr, path: &Path, create: bool) -> io::Result<OwnedFd> {
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let opened = match rustix::fs::openat(at, name, flags, Mode::empty()) {
        Err(rustix::io::Errno::NOENT) if create => {
            match rustix::fs::mkdirat(at, name, Mode::RWXU) {
                Ok(()) | Err(rustix::io::Errno::EXIST) => {}
                Err(e) => return Err(e.into()),
            }
            rustix::fs::openat(at, name, flags, Mode::empty())
        }
        other => other,
    };
    let fd = match opened {
        Ok(fd) => fd,
        Err(rustix::io::Errno::LOOP | rustix::io::Errno::NOTDIR) => {
            let owner = rustix::fs::statat(at, name, rustix::fs::AtFlags::SYMLINK_NOFOLLOW)
                .map(|st| st.st_uid);
            return Err(refused(match owner {
                Ok(owner) => anyhow::anyhow!(
                    "{} isn't a directory (a link?), made by {}; spyc doesn't trust it",
                    path.display(),
                    owner_name(owner)
                ),
                Err(_) => untrusted(path, Untrusted::NotADirectory, this_uid()),
            }));
        }
        Err(e) => return Err(e.into()),
    };
    let st = rustix::fs::fstat(&fd)?;
    let uid = this_uid();
    let is_dir = FileType::from_raw_mode(st.st_mode) == FileType::Directory;
    match spyc_jar::store::trusted(is_dir, st.st_uid, mode_of(&st), uid) {
        Ok(()) => {}
        Err(Untrusted::Open(was)) => {
            rustix::fs::fchmod(&fd, Mode::RWXU)?;
            said_closed(path, was);
        }
        Err(why) => return Err(refused(untrusted(path, why, uid))),
    }
    Ok(fd)
}

/// The directory `dir` under the state root, opened by walking down from the
/// root's handle a folder at a time ([`step`]), made when `create`.
/// `None` for a directory outside the state root.
fn walk(dir: &Path, create: bool) -> io::Result<Option<OwnedFd>> {
    let Some((mut fd, root)) = anchor(dir, create)? else {
        return Ok(None);
    };
    let below = dir
        .strip_prefix(&root)
        .expect("anchor's root is a prefix of the directory");
    let mut at = root;
    for part in below.components() {
        let std::path::Component::Normal(name) = part else {
            return Err(refused(anyhow::anyhow!(
                "{} leaves the state directory; spyc doesn't use it",
                dir.display()
            )));
        };
        at.push(name);
        fd = step(&fd, name, &at, create)?;
    }
    Ok(Some(fd))
}

/// `dir` opened: under the state root by [`walk`]; elsewhere by its path,
/// made first by [`make_dir`] when `create`.
pub fn dir_fd(dir: &Path, create: bool) -> io::Result<OwnedFd> {
    if let Some(fd) = walk(dir, create)? {
        return Ok(fd);
    }
    if create {
        make_dir(dir)?;
    }
    Ok(rustix::fs::open(
        dir,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC,
        Mode::empty(),
    )?)
}

/// `path`'s directory, opened by [`dir_fd`], and its name in it.
fn split(path: &Path, create: bool) -> io::Result<(OwnedFd, &std::ffi::OsStr)> {
    let name = path
        .file_name()
        .ok_or_else(|| refused(anyhow::anyhow!("{} names no file", path.display())))?;
    let dir = path
        .parent()
        .filter(|d| !d.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    Ok((dir_fd(dir, create)?, name))
}

fn make_one(dir: &Path) -> io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    match std::fs::DirBuilder::new().mode(0o700).create(dir) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e),
    }
    if private_dir(dir).is_ok() {
        return Ok(());
    }
    close(dir)?;
    private_dir(dir).map_err(refused)
}

/// Close `dir`, this user's own directory and not a link, to everyone else:
/// `0700`, through a handle opened without following a link, said once. One
/// that is another's, or a link, is left for [`private_dir`] to refuse.
fn close(dir: &Path) -> io::Result<()> {
    let fd = match rustix::fs::open(
        dir,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    ) {
        Ok(fd) => fd,
        Err(rustix::io::Errno::LOOP | rustix::io::Errno::NOTDIR) => return Ok(()),
        Err(e) => return Err(e.into()),
    };
    let st = rustix::fs::fstat(&fd)?;
    if FileType::from_raw_mode(st.st_mode) != FileType::Directory || st.st_uid != this_uid() {
        return Ok(());
    }
    let was = st.st_mode & 0o777;
    let others = was & 0o077;
    if others == 0 {
        return Ok(());
    }
    rustix::fs::fchmod(&fd, Mode::RWXU)?;
    said_closed(dir, mode_of(&st));
    Ok(())
}

/// `st`'s mode as a `u32`: `mode_t` is 16 bits on macOS.
#[allow(clippy::useless_conversion)]
fn mode_of(st: &rustix::fs::Stat) -> u32 {
    u32::from(st.st_mode)
}

fn said_closed(dir: &Path, was: u32) {
    let _ = say_once(
        dir,
        &format!(
            "spyc: {} was open to other users (mode {:o}); it is 0700 now",
            dir.display(),
            was & 0o777
        ),
    );
}

/// Say `line` on stderr, once a run for `path`: whether it said it now.
fn say_once(path: &Path, line: &str) -> bool {
    static SAID: std::sync::Mutex<Vec<PathBuf>> = std::sync::Mutex::new(Vec::new());
    let mut said = SAID
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if said.iter().any(|p| p == path) {
        return false;
    }
    said.push(path.to_path_buf());
    drop(said);
    eprintln!("{line}");
    true
}

fn not_plain(path: &Path) -> io::Error {
    refused(anyhow::anyhow!(
        "{} isn't a plain file; spyc doesn't use it",
        path.display()
    ))
}

/// `fd`, opened at `path`, is a file of this user's.
fn own_file(fd: &impl std::os::fd::AsFd, path: &Path) -> io::Result<rustix::fs::Stat> {
    let st = rustix::fs::fstat(fd)?;
    if FileType::from_raw_mode(st.st_mode) != FileType::RegularFile {
        return Err(not_plain(path));
    }
    let uid = this_uid();
    if st.st_uid != uid {
        return Err(refused(anyhow::anyhow!(
            "{} belongs to {}, not this user (uid {uid}); spyc doesn't use it",
            path.display(),
            owner_name(st.st_uid)
        )));
    }
    Ok(st)
}

/// Open `path` to write, made `0600` when new and its directory by
/// [`make_dir`]: never through a link, and only a file of this user's, closed
/// to others if it was open. `more` adds `APPEND`, `TRUNC` or `EXCL`.
///
/// Every open here is `O_NONBLOCK`, which a plain file ignores: a FIFO
/// planted in the state directory is refused at once, never waited on for a
/// reader or a writer at its other end.
pub fn open_file(path: &Path, more: OFlags) -> io::Result<std::fs::File> {
    open_as(path, more, Mode::RUSR | Mode::WUSR)
}

/// [`open_file`] for a program spyc runs, a jar's binary: `0700`, this
/// user's alone.
pub fn open_executable(path: &Path, more: OFlags) -> io::Result<std::fs::File> {
    open_as(path, more, Mode::RWXU)
}

fn open_as(path: &Path, more: OFlags, mode: Mode) -> io::Result<std::fs::File> {
    let (dir, name) = split(path, true)?;
    let fd = match creating::openat(
        &dir,
        name,
        OFlags::CREATE
            | OFlags::WRONLY
            | OFlags::NOFOLLOW
            | OFlags::NONBLOCK
            | OFlags::CLOEXEC
            | more,
        mode,
    ) {
        Ok(fd) => fd,
        // What a FIFO no one reads answers a writer that doesn't wait.
        Err(rustix::io::Errno::NXIO) => return Err(not_plain(path)),
        Err(e) => return Err(e.into()),
    };
    let st = own_file(&fd, path)?;
    if let Some(why) = exposed(&st) {
        drop(fd);
        set_aside(&dir, name, path, &st, &why)?;
        return start_anew(&dir, name, path, more, mode).map(std::fs::File::from);
    }
    if st.st_mode & 0o077 != 0 {
        rustix::fs::fchmod(&fd, mode)?;
    }
    Ok(std::fs::File::from(fd))
}

/// Why a file of this user's that an open saw (`st`) isn't used as it is:
/// group or other could write it, or it has a second link, which may be
/// another file of the user's that someone who can write in its folder
/// linked in (macOS has no `protected_hardlinks`). `None` when it is used.
fn exposed(st: &rustix::fs::Stat) -> Option<String> {
    if st.st_nlink > 1 {
        return Some(format!(
            "has {} links, so it may be a file of the user's elsewhere",
            st.st_nlink
        ));
    }
    (st.st_mode & 0o022 != 0).then(|| {
        format!(
            "could be written by other users (mode {:o})",
            mode_of(st) & 0o777
        )
    })
}

/// An existing file of this user's at `path` (`name` in `dir`) that group
/// or other could write, or with a second link (`why`, from [`exposed`]),
/// `st` what an open of it saw: what they wrote isn't trusted, nor a handle
/// one of them may still hold, and it is never read, nor emptied or
/// replaced, which would lose what is the user's own in it. It is closed to
/// group and other, through every name, and moved to `<name>.open-to-others`
/// (`.open-to-others.2` and on when that is taken: an earlier one is never
/// replaced), said once.
///
/// Two spycs, or two threads, can find the same file at once: under a lock
/// on the folder, only the file that open saw is moved, so one that another
/// already moved, and the new file started in its place, stay.
fn set_aside(
    dir: &OwnedFd,
    name: &std::ffi::OsStr,
    path: &Path,
    st: &rustix::fs::Stat,
    why: &str,
) -> io::Result<()> {
    use rustix::fs::{AtFlags, FlockOperation};
    static IN_PROCESS: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _one = IN_PROCESS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    rustix::fs::flock(dir, FlockOperation::LockExclusive)?;
    let _unlock = std::mem::DropGuard::new((), |()| {
        let _ = rustix::fs::flock(dir, FlockOperation::Unlock);
    });
    match rustix::fs::statat(dir, name, AtFlags::SYMLINK_NOFOLLOW) {
        Ok(now) if now.st_dev == st.st_dev && now.st_ino == st.st_ino => {}
        // Moved already, by another spyc or thread.
        Ok(_) | Err(rustix::io::Errno::NOENT) => return Ok(()),
        Err(e) => return Err(e.into()),
    }
    // Closed first: a second name made while its folder was open lets no one in.
    let closed = Mode::from_raw_mode(st.st_mode & 0o700);
    rustix::fs::chmodat(dir, name, closed, AtFlags::empty())?;
    let mut n = 1;
    let aside = loop {
        let mut aside = name.to_os_string();
        aside.push(".open-to-others");
        if n > 1 {
            aside.push(format!(".{n}"));
        }
        match rustix::fs::linkat(dir, name, dir, aside.as_os_str(), AtFlags::empty()) {
            Ok(()) => break aside,
            Err(rustix::io::Errno::EXIST) if n < 1000 => n += 1,
            Err(e) => return Err(e.into()),
        }
    };
    rustix::fs::unlinkat(dir, name, AtFlags::empty())?;
    let _ = say_once(
        path,
        &format!(
            "spyc: {} {why}; it is now {} and spyc starts a new one",
            path.display(),
            path.with_file_name(&aside).display()
        ),
    );
    Ok(())
}

/// A file at `path` (`name` in `dir`) to write, once one others could
/// write was moved aside ([`set_aside`]): a new one, or the one another spyc
/// started there meanwhile, if it is this user's own and closed to others.
fn start_anew(
    dir: &OwnedFd,
    name: &std::ffi::OsStr,
    path: &Path,
    more: OFlags,
    mode: Mode,
) -> io::Result<OwnedFd> {
    let fd = creating::openat(
        dir,
        name,
        OFlags::CREATE
            | OFlags::WRONLY
            | OFlags::NOFOLLOW
            | OFlags::NONBLOCK
            | OFlags::CLOEXEC
            | more,
        mode,
    )?;
    let st = own_file(&fd, path)?;
    if st.st_nlink > 1 {
        return Err(refused(anyhow::anyhow!(
            "{} has a second link again; spyc doesn't use it",
            path.display()
        )));
    }
    if st.st_mode & 0o077 != 0 {
        return Err(refused(anyhow::anyhow!(
            "{} is open to others again (mode {:o}); spyc doesn't use it",
            path.display(),
            st.st_mode & 0o777
        )));
    }
    Ok(fd)
}

/// Open `path` to read: never through a link, and only a file of this user's
/// that no one else can write.
pub fn open_read(path: &Path) -> io::Result<std::fs::File> {
    open_existing(path, OFlags::RDONLY)
}

/// [`open_read`], to write as well: a log spyc reads and empties, which is
/// never emptied through a link or when it isn't this user's.
pub fn open_read_write(path: &Path) -> io::Result<std::fs::File> {
    open_existing(path, OFlags::RDWR)
}

fn open_existing(path: &Path, access: OFlags) -> io::Result<std::fs::File> {
    let (dir, name) = split(path, false)?;
    let fd = rustix::fs::openat(
        &dir,
        name,
        access | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
        Mode::empty(),
    )?;
    let st = own_file(&fd, path)?;
    if let Some(why) = exposed(&st) {
        // Never read; moved aside rather than refused, so a whole rewrite
        // after this read, finding nothing, loses nothing of the user's.
        drop(fd);
        set_aside(&dir, name, path, &st, &why)?;
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!(
                "{} {why}; it was moved aside and spyc starts anew",
                path.display()
            ),
        ));
    }
    Ok(std::fs::File::from(fd))
}

/// Open `path`, a file of this user's in a folder only this user can reach
/// (an archive's staging tree, whose members keep the archive's modes), to
/// read: through the held root, never through a link, and only a plain file
/// of this user's with one link. Unlike [`open_read`], one others could
/// write is read, not moved aside: no one else reaches it through its folder.
pub fn open_member(path: &Path) -> io::Result<std::fs::File> {
    let (dir, name) = split(path, false)?;
    let fd = rustix::fs::openat(
        &dir,
        name,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
        Mode::empty(),
    )?;
    let st = own_file(&fd, path)?;
    if st.st_nlink > 1 {
        return Err(refused(anyhow::anyhow!(
            "{} has {} links; spyc doesn't read it",
            path.display(),
            st.st_nlink
        )));
    }
    Ok(std::fs::File::from(fd))
}

/// What the link at `path` leads to, read through its folder's handle.
pub fn read_link(path: &Path) -> io::Result<PathBuf> {
    use std::os::unix::ffi::OsStringExt;
    let (dir, name) = split(path, false)?;
    let target = rustix::fs::readlinkat(&dir, name, Vec::new())?;
    Ok(PathBuf::from(std::ffi::OsString::from_vec(
        target.into_bytes(),
    )))
}

/// The bytes of `path`, opened by [`open_read`].
pub fn read(path: &Path) -> io::Result<Vec<u8>> {
    use std::io::Read as _;
    let mut out = Vec::new();
    open_read(path)?.read_to_end(&mut out)?;
    Ok(out)
}

/// The text of `path`, opened by [`open_read`].
pub fn read_to_string(path: &Path) -> io::Result<String> {
    use std::io::Read as _;
    let mut out = String::new();
    open_read(path)?.read_to_string(&mut out)?;
    Ok(out)
}

/// Replace `path` with `contents` whole: a new `0600` file in its
/// directory, renamed into place, both through the directory's handle
/// ([`dir_fd`]). Nothing is synced: after a power cut the file may be empty
/// or the one before it. What a user would miss, a saved session, goes
/// through [`write_synced`].
pub fn write(path: &Path, contents: &[u8]) -> io::Result<()> {
    use std::io::Write as _;
    put_whole(path, Put::Replace, |file| file.write_all(contents)).map(drop)
}

/// [`write`], on disk before it returns: the file synced before the rename,
/// and its directory after it, so a crash or a power cut once it has
/// returned can't lose it.
pub fn write_synced(path: &Path, contents: &[u8]) -> io::Result<()> {
    use std::io::Write as _;
    put_whole(path, Put::Durable, |file| file.write_all(contents)).map(drop)
}

/// [`write`], only where no file is: `false`, and nothing changed, when
/// `path` is there already. Another spyc's file is never replaced.
#[cfg(any(target_os = "linux", test))]
pub fn write_new(path: &Path, contents: &[u8]) -> io::Result<bool> {
    use std::io::Write as _;
    put_whole(path, Put::New, |file| file.write_all(contents))
}

/// Copy the file `from` (the user's, wherever it is) to `to` in the state
/// directory as a new `0600` file put in place whole.
pub fn copy_in(from: &Path, to: &Path) -> io::Result<()> {
    let mut source = std::fs::File::open(from)?;
    put_whole(to, Put::Replace, |file| {
        std::io::copy(&mut source, file).map(drop)
    })
    .map(drop)
}

/// How [`put_whole`] puts its file in place.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Put {
    /// Renamed over what is there.
    Replace,
    /// Renamed over what is there, the file and its directory synced.
    Durable,
    /// Linked in only where nothing is, never replacing a file.
    #[cfg(any(target_os = "linux", test))]
    New,
}

/// A new `0600` file beside `path`, filled by `fill` and put in place
/// as `how` says, all through the handle of `path`'s directory. Whether
/// it was put there: only [`Put::New`] finds a file in its way.
fn put_whole(
    path: &Path,
    how: Put,
    fill: impl FnOnce(&mut std::fs::File) -> io::Result<()>,
) -> io::Result<bool> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let (dir, name) = split(path, true)?;
    let mut tmp_name = std::ffi::OsString::from(".");
    tmp_name.push(name);
    tmp_name.push(format!(
        ".{}.{}.tmp",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let fd = rustix::fs::openat(
        &dir,
        tmp_name.as_os_str(),
        OFlags::CREATE | OFlags::EXCL | OFlags::WRONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::RUSR | Mode::WUSR,
    )?;
    let mut file = std::fs::File::from(fd);
    let tmp = tmp_name.as_os_str();
    let put = fill(&mut file).and_then(|()| {
        if how == Put::Durable {
            sync_file(&file)?;
        }
        match how {
            Put::Replace | Put::Durable => rustix::fs::renameat(&dir, tmp, &dir, name).map(|()| {
                did(Step::Renamed);
                true
            }),
            #[cfg(any(target_os = "linux", test))]
            Put::New => {
                let linked =
                    match rustix::fs::linkat(&dir, tmp, &dir, name, rustix::fs::AtFlags::empty()) {
                        Ok(()) => Ok(true),
                        Err(rustix::io::Errno::EXIST) => Ok(false),
                        Err(e) => Err(e),
                    };
                let _ = rustix::fs::unlinkat(&dir, tmp, rustix::fs::AtFlags::empty());
                linked
            }
        }
        .map_err(io::Error::from)
    });
    match put {
        Ok(placed) => {
            if how == Put::Durable {
                sync_dir(&dir)?;
            }
            Ok(placed)
        }
        Err(e) => {
            let _ = rustix::fs::unlinkat(&dir, tmp, rustix::fs::AtFlags::empty());
            Err(e)
        }
    }
}

/// An entry of a directory [`list`] read: its name, its path, and what
/// `lstat` saw of it, through the directory's handle.
pub struct Listed {
    pub name: std::ffi::OsString,
    pub path: PathBuf,
    stat: rustix::fs::Stat,
}

impl Listed {
    /// A regular file, not a link.
    pub fn is_file(&self) -> bool {
        FileType::from_raw_mode(self.stat.st_mode) == FileType::RegularFile
    }

    /// A directory, not a link.
    pub fn is_dir(&self) -> bool {
        FileType::from_raw_mode(self.stat.st_mode) == FileType::Directory
    }

    /// A link, itself.
    pub fn is_link(&self) -> bool {
        FileType::from_raw_mode(self.stat.st_mode) == FileType::Symlink
    }

    /// Its permission bits.
    pub fn mode(&self) -> u32 {
        mode_of(&self.stat) & 0o7777
    }

    /// Its size in bytes.
    pub fn len(&self) -> u64 {
        u64::try_from(self.stat.st_size).unwrap_or(0)
    }

    /// Its inode.
    #[allow(clippy::useless_conversion)]
    pub fn ino(&self) -> u64 {
        u64::from(self.stat.st_ino)
    }

    /// Whether it is the file `file` has open: the same device and inode.
    pub fn is_open_in(&self, file: &impl std::os::fd::AsFd) -> io::Result<bool> {
        let held = rustix::fs::fstat(file)?;
        Ok((held.st_dev, held.st_ino) == (self.stat.st_dev, self.stat.st_ino))
    }

    /// When it was last written.
    pub fn modified(&self) -> std::time::SystemTime {
        let secs = u64::try_from(i128::from(self.stat.st_mtime)).unwrap_or(0);
        let nanos = u64::try_from(i128::from(self.stat.st_mtime_nsec)).unwrap_or(0);
        std::time::UNIX_EPOCH
            + std::time::Duration::from_secs(secs)
            + std::time::Duration::from_nanos(nanos)
    }
}

/// The entries of the directory `dir`, read through its handle ([`dir_fd`]):
/// under the state root, the one walked down from the root spyc's start
/// checked, so a link swapped in for the root, or a folder above it, since
/// lists nothing of anyone's. Each is looked at without following a link.
pub fn list(dir: &Path) -> io::Result<Vec<Listed>> {
    use std::os::unix::ffi::OsStringExt;
    let fd = dir_fd(dir, false)?;
    let mut out = Vec::new();
    for entry in rustix::fs::Dir::read_from(&fd)? {
        let entry = entry?;
        let name = entry.file_name();
        if name == c"." || name == c".." {
            continue;
        }
        let Ok(stat) = rustix::fs::statat(&fd, name, rustix::fs::AtFlags::SYMLINK_NOFOLLOW) else {
            continue;
        };
        let name = std::ffi::OsString::from_vec(name.to_bytes().to_vec());
        out.push(Listed {
            path: dir.join(&name),
            name,
            stat,
        });
    }
    Ok(out)
}

/// What is at `path`, looked at through its directory's handle without
/// following a link.
pub fn look(path: &Path) -> io::Result<Listed> {
    let (dir, name) = split(path, false)?;
    let stat = rustix::fs::statat(&dir, name, rustix::fs::AtFlags::SYMLINK_NOFOLLOW)?;
    Ok(Listed {
        name: name.to_os_string(),
        path: path.to_path_buf(),
        stat,
    })
}

/// Remove the file `path` (a link itself, never what it leads to) through
/// its directory's handle.
pub fn remove(path: &Path) -> io::Result<()> {
    let (dir, name) = split(path, false)?;
    Ok(rustix::fs::unlinkat(
        &dir,
        name,
        rustix::fs::AtFlags::empty(),
    )?)
}

/// Make a link at `path` that leads to `target`, through its directory's
/// handle, the directory made when missing ([`dir_fd`]).
pub fn make_link(target: &Path, path: &Path) -> io::Result<()> {
    let (dir, name) = split(path, true)?;
    Ok(rustix::fs::symlinkat(target, &dir, name)?)
}

/// `name` in the folder `at` linked to `to`, never over what is there,
/// its folder made and checked as [`make_dir`] does ([`link_new`]).
fn link_to(at: &OwnedFd, name: &std::ffi::OsStr, to: &Path) -> io::Result<io::Result<()>> {
    let (dir, to_name) = split(to, true)?;
    let linked = rustix::fs::linkat(at, name, &dir, to_name, rustix::fs::AtFlags::empty());
    Ok(linked.map_err(io::Error::from))
}

/// Remove the directory `path` and everything in it, a folder at a time
/// through handles opened without following a link: a link in it goes
/// itself, and nothing it leads to is touched.
pub fn remove_tree(path: &Path) -> io::Result<()> {
    let (dir, name) = split(path, false)?;
    remove_tree_at(&dir, name)
}

fn remove_tree_at(at: &OwnedFd, name: &std::ffi::OsStr) -> io::Result<()> {
    use rustix::fs::AtFlags;
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let fd = match rustix::fs::openat(at, name, flags, Mode::empty()) {
        Ok(fd) => fd,
        Err(rustix::io::Errno::NOTDIR | rustix::io::Errno::LOOP) => {
            return Ok(rustix::fs::unlinkat(at, name, AtFlags::empty())?);
        }
        Err(e) => return Err(e.into()),
    };
    let mut names = Vec::new();
    for entry in rustix::fs::Dir::read_from(&fd)? {
        let entry = entry?;
        let n = entry.file_name();
        if n != c"." && n != c".." {
            use std::os::unix::ffi::OsStringExt;
            names.push(std::ffi::OsString::from_vec(n.to_bytes().to_vec()));
        }
    }
    for n in &names {
        remove_tree_at(&fd, n)?;
    }
    Ok(rustix::fs::unlinkat(at, name, AtFlags::REMOVEDIR)?)
}

/// Mark `path` as just used, its access and change times now, through its
/// folder's handle and never through a link.
pub fn touch(path: &Path) -> io::Result<()> {
    use rustix::fs::{AtFlags, Timespec, Timestamps, UTIME_NOW};
    let now = Timespec {
        tv_sec: 0,
        tv_nsec: UTIME_NOW,
    };
    let (dir, name) = split(path, false)?;
    let times = Timestamps {
        last_access: now,
        last_modification: now,
    };
    Ok(rustix::fs::utimensat(
        &dir,
        name,
        &times,
        AtFlags::SYMLINK_NOFOLLOW,
    )?)
}

/// Move `from` to `to`, both in the state directory, through their
/// directories' handles.
pub fn rename(from: &Path, to: &Path) -> io::Result<()> {
    let (from_dir, from_name) = split(from, false)?;
    let (to_dir, to_name) = split(to, false)?;
    Ok(rustix::fs::renameat(
        &from_dir, from_name, &to_dir, to_name,
    )?)
}

/// Connect to the Unix socket `sock`, a spyc's MCP socket in the state
/// directory: only one in a directory [`private_dir`] trusts, that is a
/// socket of this user's and not a link, and whose listener the kernel names
/// as this user. A refusal is `PermissionDenied` and says why; a socket
/// that isn't there, or that no one listens at, keeps its own error.
pub fn connect(sock: &Path) -> io::Result<std::os::unix::net::UnixStream> {
    use std::os::unix::fs::{FileTypeExt, MetadataExt};
    let dir = sock
        .parent()
        .filter(|d| !d.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    private_dir(dir).map_err(refused)?;
    let meta = sock.symlink_metadata()?;
    if !meta.file_type().is_socket() {
        return Err(refused(anyhow::anyhow!(
            "{} isn't a socket (a link?); spyc doesn't connect to it",
            sock.display()
        )));
    }
    let uid = this_uid();
    if meta.uid() != uid {
        return Err(refused(anyhow::anyhow!(
            "{} belongs to {}, not this user (uid {uid}); spyc doesn't connect to it",
            sock.display(),
            owner_name(meta.uid())
        )));
    }
    let stream = std::os::unix::net::UnixStream::connect(sock)?;
    if !spyc_jar::jar::peer_is(&stream, uid) {
        return Err(refused(anyhow::anyhow!(
            "the program listening at {} isn't this user's (uid {uid}); spyc doesn't talk to it",
            sock.display()
        )));
    }
    Ok(stream)
}

/// A nameless file under the system's temporary directory, `0600` whatever
/// the umask: on Linux tempfile opens it `O_TMPFILE`, at the umask's mode.
pub fn nameless_file() -> io::Result<std::fs::File> {
    let file = tempfile::tempfile()?;
    rustix::fs::fchmod(&file, Mode::RUSR | Mode::WUSR)?;
    Ok(file)
}

/// A new directory under the system's temporary directory, named `prefix`
/// and a random tail, `0700` whatever the umask and checked by
/// [`private_dir`]; removed when the handle drops. A file spyc writes in it
/// goes through [`open_file`] or [`write`], `0600`.
pub fn temp_dir(prefix: &str) -> io::Result<tempfile::TempDir> {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::Builder::new()
        .prefix(prefix)
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir()?;
    std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700))?;
    private_dir(dir.path()).map_err(refused)?;
    Ok(dir)
}
