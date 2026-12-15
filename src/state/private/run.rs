//! What spyc runs from the state directory, and the paths it names its
//! files by when only a path will do: through the held state root's handle
//! where `/proc` can name it.

use std::io;
use std::path::{Path, PathBuf};

#[cfg(any(target_os = "linux", target_os = "macos"))]
use super::HELD;
use super::{open_read, walk};

/// The path spyc runs the program at `path` by, a jar's binary in the
/// store. Under the state root it must be this user's own file that no one
/// else can write ([`open_read`]), or it is refused; and on Linux it is
/// run through the root's held handle (`/proc/self/fd/<fd>/...`), so a
/// link swapped in for the root, or a folder above it, since spyc's start
/// runs nothing of anyone's. macOS has neither `fexecve` nor `/proc`: there
/// it is run at the path [`through_owned_folders`] names, where the root is
/// now, once no folder above it is one another user can change. Elsewhere,
/// `path`.
pub fn run_path(path: &Path) -> io::Result<PathBuf> {
    let Some(dir) = path.parent() else {
        return Ok(path.to_path_buf());
    };
    if walk(dir, false)?.is_none() {
        return Ok(path.to_path_buf());
    }
    drop(open_read(path)?);
    #[cfg(target_os = "macos")]
    if let Some(named) = through_owned_folders(path)? {
        return Ok(named);
    }
    Ok(held_path(path))
}

/// `path` named through the held handle of the state root it is under,
/// `/proc/self/fd/<fd>/...` on Linux, so a link swapped in for the root, or
/// a folder above it, since spyc's start leads nowhere: for what can only be
/// made by its path, a socket bound. Elsewhere, and on macOS, which has no
/// `/proc`, `path` itself.
pub fn held_path(path: &Path) -> PathBuf {
    #[cfg(target_os = "linux")]
    if let Some(via) = through_held(path, "self") {
        return via;
    }
    path.to_path_buf()
}

/// The path a jar of this user's reaches the store file at `path` by, to
/// run it on an upgrade: checked as [`run_path`] checks it ([`open_read`]),
/// and named as [`for_another`] names it. The jar reads that path while
/// this spyc runs, which it does for the whole upgrade, waiting for the
/// answer.
pub fn jar_path(path: &Path) -> io::Result<PathBuf> {
    for_another(path, open_read)
}

/// The path the pager, or a program spyc starts, reads an archive member
/// staged at `path` by: checked by [`super::open_member`] and named as
/// [`for_another`] names it.
pub fn member_path(path: &Path) -> io::Result<PathBuf> {
    for_another(path, super::open_member)
}

/// `path`, under the state root, once `check` opened it through the held
/// root, named for this process or another of this user's: on Linux through
/// this spyc's held handle of the root, `/proc/<pid>/fd/<fd>/...`, so a link
/// swapped in for the root, or a folder above it, since spyc's start leads
/// nowhere else; on macOS, which has no `/proc`, as
/// [`through_owned_folders`] names it. Outside the state root, `path`
/// itself.
fn for_another(
    path: &Path,
    check: fn(&Path) -> io::Result<std::fs::File>,
) -> io::Result<PathBuf> {
    let Some(dir) = path.parent() else {
        return Ok(path.to_path_buf());
    };
    if walk(dir, false)?.is_none() {
        return Ok(path.to_path_buf());
    }
    drop(check(path)?);
    #[cfg(target_os = "linux")]
    if let Some(via) = through_held(path, &std::process::id().to_string()) {
        return Ok(via);
    }
    #[cfg(target_os = "macos")]
    if let Some(named) = through_owned_folders(path)? {
        return Ok(named);
    }
    Ok(path.to_path_buf())
}

/// The held state root `path` is under, its handle, and `path` below it:
/// `None` when no held root is above `path`, the root was removed since
/// spyc's start, or `path` climbs out of it.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn held_for(path: &Path) -> Option<(std::sync::Arc<std::os::fd::OwnedFd>, PathBuf)> {
    let (root, fd) = HELD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .iter()
        .filter(|(r, _)| path.starts_with(r))
        .max_by_key(|(r, _)| r.as_os_str().len())
        .map(|(r, fd)| (r.clone(), fd.clone()))?;
    if rustix::fs::fstat(&*fd).ok()?.st_nlink == 0 {
        return None;
    }
    let below = path.strip_prefix(&root).ok()?;
    if below
        .components()
        .any(|c| !matches!(c, std::path::Component::Normal(_)))
    {
        return None;
    }
    Some((fd, below.to_path_buf()))
}

/// On macOS, `path` under a held state root named by where the root is now
/// (`F_GETPATH` on its handle), once that path still leads to the held root
/// and no folder above it is one another user can change
/// ([`loose_folder`]): then no one else can swap a link in for the root or
/// a folder above it before the path is used. `None` when no held root is
/// above `path`; refused when a folder above the root fails the check.
#[cfg(target_os = "macos")]
fn through_owned_folders(path: &Path) -> io::Result<Option<PathBuf>> {
    use std::os::unix::ffi::OsStringExt;
    let Some((fd, below)) = held_for(path) else {
        return Ok(None);
    };
    let now = PathBuf::from(std::ffi::OsString::from_vec(
        rustix::fs::getpath(&*fd)?.into_bytes(),
    ));
    let uid = rustix::process::getuid().as_raw();
    let mut at = now.parent();
    while let Some(dir) = at {
        let st = rustix::fs::lstat(dir)?;
        let is_dir = rustix::fs::FileType::from_raw_mode(st.st_mode)
            == rustix::fs::FileType::Directory;
        if let Some(why) = loose_folder(is_dir, st.st_uid, u32::from(st.st_mode), uid) {
            return Err(super::refused(anyhow::anyhow!(
                "{} {why}; spyc uses nothing under it",
                dir.display()
            )));
        }
        at = dir.parent();
    }
    let (held, there) = (rustix::fs::fstat(&*fd)?, rustix::fs::lstat(&now)?);
    if (held.st_dev, held.st_ino) != (there.st_dev, there.st_ino) {
        return Err(super::refused(anyhow::anyhow!(
            "{} is no longer the state folder spyc started with",
            now.display()
        )));
    }
    Ok(Some(now.join(below)))
}

/// Why a folder above the state root is one another user could change,
/// given what `lstat` says of it: not a directory (a link), owned by
/// someone other than root or `uid`, or writable by others without the
/// sticky bit, which keeps them from moving what is in it. `None` when
/// only root or `uid` can change it.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(super) const fn loose_folder(
    is_dir: bool,
    owner: u32,
    mode: u32,
    uid: u32,
) -> Option<&'static str> {
    if !is_dir {
        return Some("isn't a folder");
    }
    if owner != 0 && owner != uid {
        return Some("belongs to another user");
    }
    if mode & 0o022 != 0 && mode & 0o1000 == 0 {
        return Some("could be written by other users");
    }
    None
}

/// `path`, under a held state root, named through the root's handle in
/// `/proc/<proc>/fd` (`self`, or this process's pid for another process
/// to read), when `/proc` is there to name it.
#[cfg(target_os = "linux")]
fn through_held(path: &Path, proc: &str) -> Option<PathBuf> {
    use std::os::fd::AsRawFd;
    let (fd, below) = held_for(path)?;
    let via = PathBuf::from(format!("/proc/{proc}/fd/{}", fd.as_raw_fd()));
    rustix::fs::stat(&via).ok()?;
    Some(via.join(below))
}
