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

use anyhow::Context;
use rustix::fs::{FileType, Mode, OFlags};
use spyc_jar::store::Untrusted;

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
    say_once(
        dir,
        &format!(
            "spyc: {} was open to other users (mode {:o}); it is 0700 now",
            dir.display(),
            was & 0o777
        ),
    );
}

/// Say `line` on stderr, once a run for `path`.
fn say_once(path: &Path, line: &str) {
    static SAID: std::sync::Mutex<Vec<PathBuf>> = std::sync::Mutex::new(Vec::new());
    let mut said = SAID
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if said.iter().any(|p| p == path) {
        return;
    }
    said.push(path.to_path_buf());
    drop(said);
    eprintln!("{line}");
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
    let fd = match rustix::fs::openat(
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
    if st.st_mode & 0o022 != 0 {
        drop(fd);
        return set_aside(&dir, name, path, mode_of(&st), more, mode).map(std::fs::File::from);
    }
    if st.st_mode & 0o077 != 0 {
        rustix::fs::fchmod(&fd, mode)?;
    }
    Ok(std::fs::File::from(fd))
}

/// An existing file of this user's at `path` (`name` in `dir`) that group
/// or other could write, `was` its mode: what they wrote isn't trusted, nor
/// a handle one of them may still hold. It is moved to
/// `<name>.open-to-others` and a new file started in its place, said once.
fn set_aside(
    dir: &OwnedFd,
    name: &std::ffi::OsStr,
    path: &Path,
    was: u32,
    more: OFlags,
    mode: Mode,
) -> io::Result<OwnedFd> {
    let mut aside = name.to_os_string();
    aside.push(".open-to-others");
    rustix::fs::renameat(dir, name, dir, aside.as_os_str())?;
    say_once(
        path,
        &format!(
            "spyc: {} could be written by other users (mode {:o}); it is now {} and spyc \
             starts a new one",
            path.display(),
            was & 0o777,
            path.with_file_name(&aside).display()
        ),
    );
    let fd = rustix::fs::openat(
        dir,
        name,
        OFlags::CREATE
            | OFlags::EXCL
            | OFlags::WRONLY
            | OFlags::NOFOLLOW
            | OFlags::NONBLOCK
            | OFlags::CLOEXEC
            | more,
        mode,
    )?;
    own_file(&fd, path)?;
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
    if st.st_mode & 0o022 != 0 {
        return Err(refused(anyhow::anyhow!(
            "{} can be written by other users (mode {:o}); spyc doesn't read it",
            path.display(),
            st.st_mode & 0o777
        )));
    }
    Ok(std::fs::File::from(fd))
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
/// ([`dir_fd`]).
pub fn write(path: &Path, contents: &[u8]) -> io::Result<()> {
    use std::io::Write as _;
    put_whole(path, |file| file.write_all(contents))
}

/// Copy the file `from` (the user's, wherever it is) to `to` in the state
/// directory as a new `0600` file put in place whole.
pub fn copy_in(from: &Path, to: &Path) -> io::Result<()> {
    let mut source = std::fs::File::open(from)?;
    put_whole(to, |file| std::io::copy(&mut source, file).map(drop))
}

/// A new `0600` file beside `path`, filled by `fill` and renamed over it,
/// all through the handle of `path`'s directory.
fn put_whole(
    path: &Path,
    fill: impl FnOnce(&mut std::fs::File) -> io::Result<()>,
) -> io::Result<()> {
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
    let put = fill(&mut file).and_then(|()| {
        Ok(rustix::fs::renameat(
            &dir,
            tmp_name.as_os_str(),
            &dir,
            name,
        )?)
    });
    if put.is_err() {
        let _ = rustix::fs::unlinkat(&dir, tmp_name.as_os_str(), rustix::fs::AtFlags::empty());
    }
    put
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

/// At spyc's start, before anything else: the state root and each directory
/// in it must be this user's. One of this user's open to others is closed
/// ([`close`]); one that is another's, or a link, is an error naming it and
/// its owner, and spyc stops: it runs nothing without its state.
///
/// The folders above the root up to `$HOME` are checked too: another user
/// who can write in one could swap the root for a link after this check.
/// One of this user's open to others is closed; another user's stops spyc.
/// The root, checked, is then held open, and every open under it walks
/// down from that handle.
pub fn settle_root() -> anyhow::Result<()> {
    match crate::state::state_root() {
        Some(root) => settle_root_at(&root),
        None => Ok(()),
    }
}

/// [`settle_root`] for the state root `root`, with `$HOME` from the
/// environment.
pub fn settle_root_at(root: &Path) -> anyhow::Result<()> {
    settle_root_in(root, std::env::var_os("HOME").map(PathBuf::from).as_deref())
}

/// [`settle_root`] for the state root `root` and the home `home`.
pub fn settle_root_in(root: &Path, home: Option<&Path>) -> anyhow::Result<()> {
    settle_parents(root, home)?;
    if root.symlink_metadata().is_err() {
        return Ok(());
    }
    settle_dir(root)?;
    let fd = open_root(root, false).with_context(|| {
        format!(
            "spyc's state directory isn't yours: {}. spyc stops here and runs nothing \
             without its state; check who made it",
            root.display()
        )
    })?;
    hold(root, fd);
    for entry in std::fs::read_dir(root).with_context(|| format!("read {}", root.display()))? {
        let entry = entry.with_context(|| format!("read {}", root.display()))?;
        let path = entry.path();
        let kind = entry
            .file_type()
            .with_context(|| format!("look at {}", path.display()))?;
        if kind.is_symlink() {
            use std::os::unix::fs::MetadataExt;
            let owner = path
                .symlink_metadata()
                .with_context(|| format!("look at {}", path.display()))?
                .uid();
            anyhow::bail!(
                "spyc's state directory holds a link: {}, made by {}. spyc stops here and runs \
                 nothing without its state; check who made it",
                path.display(),
                owner_name(owner)
            );
        }
        if kind.is_dir() {
            settle_dir(&path)?;
        }
    }
    Ok(())
}

/// Each folder above `root` and below `home`: this user's own closed to
/// others if it was open ([`close`]), another user's an error naming it and
/// its owner. A missing one is made `0700` when spyc first writes. A root
/// outside `home` is the user's own choice, and nothing above it is checked.
fn settle_parents(root: &Path, home: Option<&Path>) -> anyhow::Result<()> {
    use std::os::unix::fs::MetadataExt;
    let Some(home) = home.filter(|h| root.starts_with(h)) else {
        return Ok(());
    };
    let uid = this_uid();
    let mut at = root.parent();
    while let Some(dir) = at.filter(|d| *d != home && d.starts_with(home)) {
        match dir.symlink_metadata() {
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e).with_context(|| format!("look at {}", dir.display())),
            Ok(meta) if meta.uid() != uid => anyhow::bail!(
                "spyc's state directory isn't safe: {} above it belongs to {}, not this user \
                 (uid {uid}). spyc stops here and runs nothing without its state; check who \
                 made it",
                dir.display(),
                owner_name(meta.uid())
            ),
            Ok(meta) if meta.file_type().is_dir() => {
                close(dir).with_context(|| format!("close {} to other users", dir.display()))?;
            }
            // This user's own link: where it leads is theirs to choose.
            Ok(_) => {}
        }
        at = dir.parent();
    }
    Ok(())
}

/// `dir` closed to others if it is this user's, else why spyc stops.
fn settle_dir(dir: &Path) -> anyhow::Result<()> {
    if private_dir(dir).is_err() {
        close(dir).with_context(|| format!("close {} to other users", dir.display()))?;
    }
    private_dir(dir).with_context(|| {
        format!(
            "spyc's state directory isn't yours: {}. spyc stops here and runs nothing \
             without its state; check who made it",
            dir.display()
        )
    })
}
