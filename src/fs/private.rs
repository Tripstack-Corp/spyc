//! Private state: every folder spyc makes under its state root is `0700` and
//! every file it writes there `0600`, whatever the umask; a file it saved
//! there is read only when it is a plain file of this user's, never through a
//! link.
//!
//! Each check runs on the open descriptor (`O_NOFOLLOW`, then `fstat`), so a
//! file swapped between a check and its open can't slip past. Only the last
//! part of a path is checked: the folders above it are this user's `0700`
//! ones, which only this user can change.
//!
//! SPYC-TRAP(state-files-through-fs-private): a state folder or file made
//! any other way takes the umask's mode, `0755`/`0644` at the usual `022`.

use std::collections::BTreeSet;
use std::io::{self, Read};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

use rustix::fs::{FileType, Mode, OFlags};

/// This user's uid; a test may stand in another ([`as_uid`]).
pub fn this_uid() -> u32 {
    #[cfg(test)]
    if let Some(uid) = UID_OVERRIDE.with(std::cell::Cell::get) {
        return uid;
    }
    rustix::process::getuid().as_raw()
}

#[cfg(test)]
thread_local! {
    static UID_OVERRIDE: std::cell::Cell<Option<u32>> = const { std::cell::Cell::new(None) };
}

/// Runs `body` as if this user's uid were `uid`, so a file of the real user
/// reads as another's.
#[cfg(test)]
pub fn as_uid<R>(uid: u32, body: impl FnOnce() -> R) -> R {
    struct Guard(Option<u32>);
    impl Drop for Guard {
        fn drop(&mut self) {
            UID_OVERRIDE.with(|c| c.set(self.0));
        }
    }
    let _guard = Guard(UID_OVERRIDE.with(|c| c.replace(Some(uid))));
    body()
}

#[cfg(test)]
thread_local! {
    static OWNER_OVERRIDE: std::cell::RefCell<std::collections::HashMap<u64, u32>> =
        std::cell::RefCell::new(std::collections::HashMap::new());
}

/// From now on, on this thread, the file at `path` (not a link's target)
/// reads as `uid`'s, so one file of the real user's can stand in for
/// another user's beside the user's own.
#[cfg(test)]
pub fn owned_by(uid: u32, path: &Path) {
    let ino = path.symlink_metadata().expect("the file exists").ino();
    OWNER_OVERRIDE.with(|m| m.borrow_mut().insert(ino, uid));
}

/// Who owns the file `st` describes.
#[cfg(not(test))]
const fn owner(st: &rustix::fs::Stat) -> u32 {
    st.st_uid
}

/// Who owns the file `st` describes, or who a test stands in ([`owned_by`]).
#[cfg(test)]
fn owner(st: &rustix::fs::Stat) -> u32 {
    OWNER_OVERRIDE
        .with(|m| m.borrow().get(&st.st_ino).copied())
        .unwrap_or(st.st_uid)
}

/// Makes `path` and any missing folders above it `0700`. The last folder, if
/// it already exists and is this user's (not a link), is closed to `0700` too.
pub fn make_dir(path: &Path) -> io::Result<()> {
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(path)?;
    close(path)
}

/// Sets this user's folder `path` to `0700` unless it is already; a link or
/// another user's folder is left alone.
fn close(path: &Path) -> io::Result<()> {
    let meta = path.symlink_metadata()?;
    if meta.is_dir() && meta.uid() == this_uid() && meta.mode() & 0o777 != 0o700 {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

/// Opens `path` for writing as a `0600` file of this user's, with `extra`
/// flags (`APPEND`, `TRUNC`, `EXCL`). A link at `path` is refused; an
/// existing file of this user's is tightened to `0600`, as an older spyc
/// left its files `0644`.
pub fn create_file(path: &Path, extra: OFlags) -> io::Result<std::fs::File> {
    let flags = OFlags::CREATE | OFlags::WRONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | extra;
    let fd = rustix::fs::open(path, flags, Mode::RUSR | Mode::WUSR).map_err(|e| why(path, e))?;
    let st = rustix::fs::fstat(&fd)?;
    check(path, &st)?;
    if st.st_mode & 0o777 != 0o600 {
        rustix::fs::fchmod(&fd, Mode::RUSR | Mode::WUSR)?;
    }
    Ok(std::fs::File::from(fd))
}

/// The bytes of `path`, a plain file of this user's. A link, a FIFO or
/// another user's file is refused at once, with an error that says which.
pub fn read_own(path: &Path) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    open_own(path, OFlags::RDONLY)?.read_to_end(&mut bytes)?;
    Ok(bytes)
}

/// [`read_own`] as UTF-8.
pub fn read_own_to_string(path: &Path) -> io::Result<String> {
    String::from_utf8(read_own(path)?).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

/// [`read_own_to_string`] for a state file read on its own, with a refusal
/// said on stderr under `what`, as sessions say theirs, but once a run: some
/// of these files are read many times.
pub fn read_own_or_say(path: &Path, what: &str) -> io::Result<String> {
    let read = read_own_to_string(path);
    if let Err(e) = &read
        && e.kind() == io::ErrorKind::PermissionDenied
        && said().insert(path.to_path_buf())
    {
        eprintln!("spyc: {what}: {e}");
    }
    read
}

/// The files [`read_own_or_say`] has said a refusal of.
fn said() -> MutexGuard<'static, BTreeSet<PathBuf>> {
    static SAID: Mutex<BTreeSet<PathBuf>> = Mutex::new(BTreeSet::new());
    SAID.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Whether a refusal of `path` was said.
#[cfg(test)]
pub fn was_said(path: &Path) -> bool {
    said().contains(path)
}

/// `path`, a plain file of this user's, opened to read; refused as
/// [`read_own`] refuses. Read and copy from this file, not from `path` again.
pub fn open_own_read(path: &Path) -> io::Result<std::fs::File> {
    open_own(path, OFlags::RDONLY)
}

/// [`open_own_read`], with a refusal said on stderr under `what`, as sessions
/// say theirs: while the TUI is up, stderr is the run's log (the bar's `⚠N`).
pub fn open_own_or_say(path: &Path, what: &str) -> io::Result<std::fs::File> {
    let opened = open_own_read(path);
    if let Err(e) = &opened
        && e.kind() == io::ErrorKind::PermissionDenied
    {
        eprintln!("spyc: {what}: {e}");
    }
    opened
}

/// `path`, a plain file of this user's, opened to read and write; refused as
/// [`read_own`] refuses.
pub fn open_own_rw(path: &Path) -> io::Result<std::fs::File> {
    open_own(path, OFlags::RDWR)
}

fn open_own(path: &Path, mode: OFlags) -> io::Result<std::fs::File> {
    let flags = mode | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
    let fd = rustix::fs::open(path, flags, Mode::empty()).map_err(|e| why(path, e))?;
    check(path, &rustix::fs::fstat(&fd)?)?;
    let file = std::fs::File::from(fd);
    // Back to blocking reads; `NONBLOCK` only kept a FIFO from hanging the open.
    rustix::fs::fcntl_setfl(&file, rustix::fs::fcntl_getfl(&file)? - OFlags::NONBLOCK)?;
    Ok(file)
}

/// A plain file of this user's, or why not.
fn check(path: &Path, st: &rustix::fs::Stat) -> io::Result<()> {
    if FileType::from_raw_mode(st.st_mode) != FileType::RegularFile {
        return Err(refused(format!(
            "{} isn't a plain file, not read",
            path.display()
        )));
    }
    if owner(st) != this_uid() {
        return Err(refused(format!("{} isn't yours, not read", path.display())));
    }
    Ok(())
}

/// The open's error, said as a refusal when `path` is a link or closed to
/// this user, as another user's `0600` file is.
fn why(path: &Path, e: rustix::io::Errno) -> io::Error {
    if e == rustix::io::Errno::LOOP {
        refused(format!("{} is a link, not read", path.display()))
    } else if e == rustix::io::Errno::ACCESS {
        refused(format!("{} is closed to you, not read", path.display()))
    } else {
        e.into()
    }
}

fn refused(message: String) -> io::Error {
    io::Error::new(io::ErrorKind::PermissionDenied, message)
}

/// Replaces `dst` with a `0600` copy of `src`'s bytes, by rename, so a
/// read-only `dst` is replaced too.
pub fn copy_in(src: &Path, dst: &Path) -> io::Result<()> {
    let dir = dst.parent().unwrap_or_else(|| Path::new("."));
    // `NamedTempFile` makes its file `0600`; `io::copy` brings no mode across.
    let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
    io::copy(&mut std::fs::File::open(src)?, tmp.as_file_mut())?;
    tmp.persist(dst).map_err(|e| e.error)?;
    Ok(())
}

/// A new `0700` folder in the temp dir, removed when dropped.
pub fn temp_dir(prefix: &str) -> io::Result<tempfile::TempDir> {
    tempfile::Builder::new()
        .prefix(prefix)
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir()
}

/// At spyc's start, before anything is written: the state root `root`, if it
/// exists, must be a folder of this user's and not a link, or spyc stops.
/// The folders above it are the user's to choose, links included.
pub fn check_state_root(root: &Path) -> anyhow::Result<()> {
    let meta = match root.symlink_metadata() {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        other => other.map_err(|e| anyhow::anyhow!("look at {}: {e}", root.display()))?,
    };
    let stop = "spyc stops here, before writing anything; make it a folder of your own, \
                or point $XDG_STATE_HOME elsewhere";
    if meta.file_type().is_symlink() {
        let to = std::fs::read_link(root).map_or_else(|_| "?".into(), |p| p.display().to_string());
        anyhow::bail!(
            "spyc's state folder {} is a link (to {to}), and spyc won't keep its state \
             through one. {stop}",
            root.display()
        );
    }
    if !meta.is_dir() {
        anyhow::bail!(
            "spyc's state folder {} isn't a folder. {stop}",
            root.display()
        );
    }
    let uid = this_uid();
    if meta.uid() != uid {
        anyhow::bail!(
            "spyc's state folder {} belongs to uid {}, not to you (uid {uid}), so another \
             user could change what spyc reads back. {stop}",
            root.display(),
            meta.uid()
        );
    }
    Ok(())
}

/// At start, after [`check_state_root`]: closes what an older spyc left open
/// in the state root `root`, the root and each folder and file one or two
/// levels down. A folder becomes `0700`, a file loses its group and other
/// bits (`0644` to `0600`). A link, or another user's entry, is left alone,
/// and nothing is followed. A file of this user's that is also hard-linked
/// from elsewhere is one file, so it loses its group and other bits there
/// too. An older spyc's inventory item first takes its copy's mode, which a
/// put gives back.
pub fn tighten_state_dirs(root: &Path) {
    if tighten(root) != Some(true) {
        return;
    }
    crate::state::inventory::record_older_modes(&root.join("inventory"));
    for child in entries(root) {
        if tighten(&child) == Some(true) {
            for grandchild in entries(&child) {
                tighten(&grandchild);
            }
        }
    }
}

fn entries(dir: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(dir).map_or_else(
        |_| Vec::new(),
        |it| it.filter_map(Result::ok).map(|e| e.path()).collect(),
    )
}

/// Closes `path` as [`tighten_state_dirs`] says. `Some(true)` for a folder
/// of this user's, `Some(false)` for a file, `None` for anything left alone.
fn tighten(path: &Path) -> Option<bool> {
    let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
    let fd = rustix::fs::open(path, flags, Mode::empty()).ok()?;
    let st = rustix::fs::fstat(&fd).ok()?;
    if st.st_uid != this_uid() {
        return None;
    }
    let mode = st.st_mode & 0o7777;
    let (is_dir, want) = match FileType::from_raw_mode(st.st_mode) {
        FileType::Directory => (true, 0o700),
        FileType::RegularFile => (false, mode & 0o700),
        _ => return None,
    };
    if mode != want {
        rustix::fs::fchmod(&fd, Mode::from_raw_mode(want)).ok()?;
    }
    Some(is_dir)
}
