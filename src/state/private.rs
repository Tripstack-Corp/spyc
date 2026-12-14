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
    use std::os::unix::fs::DirBuilderExt;
    let root = crate::state::state_root();
    let anchor = root.as_deref().filter(|r| dir.starts_with(r));
    // The directories above the state root are the user's own, made `0700`
    // as XDG asks when missing, and not checked.
    if let Some(above) = anchor
        .and_then(Path::parent)
        .filter(|p| p.symlink_metadata().is_err())
    {
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(above)?;
    }
    let mut chain: Vec<PathBuf> = Vec::new();
    let mut at = Some(dir);
    while let Some(p) = at {
        chain.push(p.to_path_buf());
        if anchor == Some(p) || (anchor.is_none() && p.symlink_metadata().is_ok()) {
            break;
        }
        at = p.parent();
    }
    for p in chain.iter().rev() {
        make_one(p)?;
    }
    Ok(())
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
    say_once(
        dir,
        &format!(
            "spyc: {} was open to other users (mode {was:o}); it is 0700 now",
            dir.display()
        ),
    );
    Ok(())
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
    if let Some(dir) = path.parent() {
        make_dir(dir)?;
    }
    let fd = match rustix::fs::open(
        path,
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
    if st.st_mode & 0o077 != 0 {
        rustix::fs::fchmod(&fd, mode)?;
    }
    Ok(std::fs::File::from(fd))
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
    let fd = rustix::fs::open(
        path,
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

/// Replace `path` with `contents` whole (`crate::fs::write_atomic`, a new
/// `0600` file renamed into place), its directory made by [`make_dir`].
pub fn write(path: &Path, contents: &[u8]) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        make_dir(dir)?;
    }
    crate::fs::write_atomic(path, contents)
}

/// Copy the file `from` (the user's, wherever it is) to `to` in the state
/// directory as a new `0600` file put in place whole.
pub fn copy_in(from: &Path, to: &Path) -> io::Result<()> {
    let dir = to.parent().unwrap_or_else(|| Path::new("."));
    make_dir(dir)?;
    let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
    std::io::copy(&mut std::fs::File::open(from)?, tmp.as_file_mut())?;
    tmp.persist(to).map_err(|e| e.error)?;
    Ok(())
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
pub fn settle_root() -> anyhow::Result<()> {
    match crate::state::state_root() {
        Some(root) => settle_root_at(&root),
        None => Ok(()),
    }
}

/// [`settle_root`] for the state root `root`.
pub fn settle_root_at(root: &Path) -> anyhow::Result<()> {
    if root.symlink_metadata().is_err() {
        return Ok(());
    }
    settle_dir(root)?;
    for entry in std::fs::read_dir(root).with_context(|| format!("read {}", root.display()))? {
        let entry = entry.with_context(|| format!("read {}", root.display()))?;
        // A link is no folder here: spyc refuses one where it uses it.
        if entry.file_type().is_ok_and(|t| t.is_dir()) {
            settle_dir(&entry.path())?;
        }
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
