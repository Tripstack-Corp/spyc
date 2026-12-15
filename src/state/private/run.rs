//! What spyc runs from the state directory, and the paths it names its
//! files by when only a path will do: through the held state root's handle
//! where `/proc` can name it.

use std::io;
use std::path::{Path, PathBuf};

use super::{open_read, walk};
#[cfg(target_os = "linux")]
use super::HELD;

/// The path spyc runs the program at `path` by, a jar's binary in the
/// store. Under the state root it must be this user's own file that no one
/// else can write ([`open_read`]), or it is refused; and on Linux it is
/// run through the root's held handle (`/proc/self/fd/<fd>/...`), so a
/// link swapped in for the root, or a folder above it, since spyc's start
/// runs nothing of anyone's. macOS has neither `fexecve` nor `/proc`: there
/// the checked path is run, and a folder above the root another user could
/// write is refused at the start ([`super::settle_root`]). Elsewhere, `path`.
pub fn run_path(path: &Path) -> io::Result<PathBuf> {
    let Some(dir) = path.parent() else {
        return Ok(path.to_path_buf());
    };
    if walk(dir, false)?.is_none() {
        return Ok(path.to_path_buf());
    }
    drop(open_read(path)?);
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
/// nowhere else. Outside the state root, and on macOS, which has no
/// `/proc`, `path` itself.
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
    Ok(path.to_path_buf())
}

/// `path`, under a held state root, named through the root's handle in
/// `/proc/<proc>/fd` (`self`, or this process's pid for another process
/// to read), when `/proc` is there to name it.
#[cfg(target_os = "linux")]
fn through_held(path: &Path, proc: &str) -> Option<PathBuf> {
    use std::os::fd::AsRawFd;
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
    let via = PathBuf::from(format!("/proc/{proc}/fd/{}", fd.as_raw_fd()));
    rustix::fs::stat(&via).ok()?;
    Some(via.join(below))
}
