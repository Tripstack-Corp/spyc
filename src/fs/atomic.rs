//! Atomic file writes.
//!
//! Write the new contents to a temporary file in the *same directory* as the
//! destination, then rename it over the target. On a POSIX filesystem the
//! rename is atomic, so a concurrent reader (a claude/codex process reading
//! `.mcp.json` / `.codex/config.toml`, the next spyc launch loading marks)
//! sees either the old file or the complete new one — never a half-written
//! one. A crash mid-write leaves the original intact and discards the temp
//! file, instead of truncating the real file to nothing.
//!
//! The temporary file is synced to disk before the rename, and the directory
//! after it (#2101): a rename can reach the disk before the bytes it puts in
//! place, so without the first a power cut or a kernel crash can leave an
//! empty file, and without the second the old one. A file nothing reads after
//! this boot goes through [`write_atomic_unsynced`], which waits on no disk.

use std::io::Write;
use std::path::Path;

/// Atomically replace `path` with `contents`.
///
/// The temp file is created in `path`'s parent directory so the final rename
/// stays on one filesystem (a cross-device rename is not atomic and would
/// fail). The caller must ensure that parent directory exists first. The temp
/// file inherits `NamedTempFile`'s owner-only (0600) permissions — appropriate
/// for the per-user config/state files this is used for.
pub fn write_atomic(path: &Path, contents: &[u8]) -> std::io::Result<()> {
    write_atomic_inner(path, contents, None, true)
}

/// [`write_atomic`] with nothing synced: whole for a reader, and maybe lost or
/// empty after a power cut. For a file that says nothing once this boot has
/// ended, and that spyc writes from its loop or as it quits.
pub fn write_atomic_unsynced(path: &Path, contents: &[u8]) -> std::io::Result<()> {
    write_atomic_inner(path, contents, None, false)
}

/// Replace a file atomically with explicit permission bits. The caller supplies
/// the existing permissions after checking its own destination policy. Set them
/// on the temporary file before rename so readers never see an intermediate mode.
pub fn write_atomic_with_permissions(
    path: &Path,
    contents: &[u8],
    permissions: std::fs::Permissions,
) -> std::io::Result<()> {
    write_atomic_inner(path, contents, Some(permissions), true)
}

fn write_atomic_inner(
    path: &Path,
    contents: &[u8],
    permissions: Option<std::fs::Permissions>,
    synced: bool,
) -> std::io::Result<()> {
    let dir = path
        .parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
    tmp.write_all(contents)?;
    if let Some(permissions) = permissions {
        tmp.as_file().set_permissions(permissions)?;
    }
    if synced {
        sync_file(tmp.as_file())?;
    }
    // `persist` does the rename; on failure it hands back the io::Error.
    tmp.persist(path).map_err(|e| e.error)?;
    did(Step::Renamed);
    // A directory this user can write but not read can't be opened to sync;
    // the file in it is whole all the same.
    if synced && let Ok(dir) = std::fs::File::open(dir) {
        sync_dir(&dir)?;
    }
    Ok(())
}

/// `file`'s bytes on disk before this returns. A filesystem that refuses the
/// whole sync (`F_FULLFSYNC` on macOS, which some network mounts do) gets a
/// plain `fsync`, and one with no sync at all is written as it can be.
pub fn sync_file(file: &std::fs::File) -> std::io::Result<()> {
    unless_failing()?;
    let synced = match file.sync_all() {
        Err(e) if has_no_sync(&e) => rustix::fs::fsync(file).map_err(std::io::Error::from),
        synced => synced,
    };
    where_there_is_one(synced)?;
    did(Step::FileSynced);
    Ok(())
}

/// `file`'s bytes given to its disk before this returns, so that one with no room
/// for them has said so. Lighter than [`sync_file`] on macOS: a power cut may
/// still lose them.
pub fn flush_file(file: &std::fs::File) -> std::io::Result<()> {
    unless_failing()?;
    where_there_is_one(rustix::fs::fsync(file).map_err(std::io::Error::from))?;
    did(Step::FileSynced);
    Ok(())
}

/// What was renamed in `dir` on disk before this returns, on a filesystem
/// that syncs a directory.
pub fn sync_dir(dir: &impl std::os::fd::AsFd) -> std::io::Result<()> {
    unless_failing()?;
    where_there_is_one(rustix::fs::fsync(dir).map_err(std::io::Error::from))?;
    did(Step::DirSynced);
    Ok(())
}

/// All that was written to the disk `on_it` is on, on it before this returns. On Linux that
/// is all that waits for it, whoever wrote it. Elsewhere it is what [`flush_file`] and
/// [`sync_dir`] have given it, kept through a power cut.
pub fn sync_disk(on_it: &std::fs::File) -> std::io::Result<()> {
    unless_failing()?;
    #[cfg(target_os = "linux")]
    let synced = rustix::fs::syncfs(on_it).map_err(std::io::Error::from);
    #[cfg(not(target_os = "linux"))]
    let synced = match on_it.sync_all() {
        Err(e) if has_no_sync(&e) => rustix::fs::fsync(on_it).map_err(std::io::Error::from),
        synced => synced,
    };
    where_there_is_one(synced)?;
    did(Step::DiskSynced);
    Ok(())
}

/// `synced`, a sync the filesystem doesn't have counting as done.
fn where_there_is_one(synced: std::io::Result<()>) -> std::io::Result<()> {
    match synced {
        Err(e) if has_no_sync(&e) => Ok(()),
        synced => synced,
    }
}

/// Whether `e` says the filesystem has no such sync, not that one failed: a
/// full disk or a failed write is told at the sync, and is an error.
fn has_no_sync(e: &std::io::Error) -> bool {
    use rustix::io::Errno;
    Errno::from_io_error(e).is_some_and(|e| {
        [
            Errno::INVAL,
            Errno::NOTSUP,
            Errno::OPNOTSUPP,
            Errno::NOTTY,
            Errno::NOSYS,
        ]
        .contains(&e)
    })
}

/// What putting a file in place did, in order, for a test to read: whether
/// its bytes were on disk before the rename shows in no file it leaves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    FileSynced,
    Renamed,
    DirSynced,
    DiskSynced,
}

#[cfg(test)]
thread_local! {
    static STEPS: std::cell::RefCell<Vec<Step>> = const { std::cell::RefCell::new(Vec::new()) };
}

#[cfg(test)]
thread_local! {
    static UNTIL_ONE_FAILS: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
}

/// Test-only: of this thread's next syncs, the one after `n` others fails, as on a disk
/// that is going. How many were still to come is given back by the next call.
#[cfg(test)]
pub fn fail_a_sync_after(n: Option<usize>) -> Option<usize> {
    UNTIL_ONE_FAILS.replace(n)
}

#[cfg(test)]
fn unless_failing() -> std::io::Result<()> {
    match UNTIL_ONE_FAILS.take() {
        Some(0) => Err(rustix::io::Errno::IO.into()),
        n => {
            UNTIL_ONE_FAILS.set(n.map(|n| n - 1));
            Ok(())
        }
    }
}

#[cfg(not(test))]
#[allow(clippy::unnecessary_wraps)]
const fn unless_failing() -> std::io::Result<()> {
    Ok(())
}

/// Note `step` for [`steps_of`]; nothing outside a test.
#[cfg(test)]
pub fn did(step: Step) {
    STEPS.with(|s| s.borrow_mut().push(step));
}

#[cfg(not(test))]
pub const fn did(_: Step) {}

/// The steps this thread took in `body`.
#[cfg(test)]
pub fn steps_of(body: impl FnOnce()) -> Vec<Step> {
    STEPS.with(|s| s.borrow_mut().clear());
    body();
    STEPS.with(|s| s.borrow_mut().drain(..).collect())
}

#[cfg(test)]
mod tests {
    use super::{
        Step, steps_of, where_there_is_one, write_atomic, write_atomic_unsynced,
        write_atomic_with_permissions,
    };
    use rustix::io::Errno;

    /// #2101: a power cut after a rename may keep it and lose the bytes, so
    /// the file is on disk before the rename, and the rename before the
    /// write returns.
    #[test]
    fn a_file_is_synced_before_it_is_renamed_and_its_directory_after() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        let whole = [Step::FileSynced, Step::Renamed, Step::DirSynced];
        assert_eq!(steps_of(|| write_atomic(&path, b"{}").unwrap()), whole);
        let mode = std::fs::metadata(&path).unwrap().permissions();
        assert_eq!(
            steps_of(|| write_atomic_with_permissions(&path, b"[]", mode).unwrap()),
            whole
        );
        assert_eq!(
            steps_of(|| write_atomic_unsynced(&path, b"{}").unwrap()),
            [Step::Renamed]
        );
    }

    /// A filesystem with no such sync fails no save, and a disk that is full
    /// or failing does.
    #[test]
    fn only_a_missing_sync_is_let_pass() {
        for (e, passes) in [
            (Errno::INVAL, true),
            (Errno::NOTSUP, true),
            (Errno::NOTTY, true),
            (Errno::NOSPC, false),
            (Errno::IO, false),
            (Errno::DQUOT, false),
        ] {
            assert_eq!(where_there_is_one(Err(e.into())).is_ok(), passes, "{e}");
        }
    }

    #[test]
    fn writes_and_replaces_contents() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("cfg.json");
        write_atomic(&path, b"first").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"first");
        // Overwrite: the destination ends up with exactly the new bytes.
        write_atomic(&path, b"second longer contents").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"second longer contents");
    }

    #[test]
    fn leaves_no_temp_files_behind() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("marks.toml");
        write_atomic(&path, b"x").unwrap();
        // The directory holds only the destination — the temp file was renamed.
        let entries: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(entries, vec![std::ffi::OsString::from("marks.toml")]);
    }
}
