//! Atomic file writes.
//!
//! Write the new contents to a temporary file in the *same directory* as the
//! destination, then rename it over the target. On a POSIX filesystem the
//! rename is atomic, so a concurrent reader (a claude/codex process reading
//! `.mcp.json` / `.codex/config.toml`, the next spyc launch loading marks)
//! sees either the old file or the complete new one — never a half-written
//! one. A crash mid-write leaves the original intact and discards the temp
//! file, instead of truncating the real file to nothing.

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
    write_atomic_inner(path, contents, None)
}

/// Replace a file atomically with explicit permission bits. The caller supplies
/// the existing permissions after checking its own destination policy. Set them
/// on the temporary file before rename so readers never see an intermediate mode.
pub fn write_atomic_with_permissions(
    path: &Path,
    contents: &[u8],
    permissions: std::fs::Permissions,
) -> std::io::Result<()> {
    write_atomic_inner(path, contents, Some(permissions))
}

fn write_atomic_inner(
    path: &Path,
    contents: &[u8],
    permissions: Option<std::fs::Permissions>,
) -> std::io::Result<()> {
    let dir = path.parent().unwrap_or_else(|| Path::new("."));
    let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
    tmp.write_all(contents)?;
    if let Some(permissions) = permissions {
        tmp.as_file().set_permissions(permissions)?;
    }
    // `persist` does the rename; on failure it hands back the io::Error.
    tmp.persist(path).map_err(|e| e.error)?;
    did(Step::Renamed);
    Ok(())
}

/// What putting a file in place did, in order, for a test to read: whether
/// its bytes were on disk before the rename shows in no file it leaves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    FileSynced,
    Renamed,
    DirSynced,
}

#[cfg(test)]
thread_local! {
    static STEPS: std::cell::RefCell<Vec<Step>> = const { std::cell::RefCell::new(Vec::new()) };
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
    use super::{Step, steps_of, write_atomic, write_atomic_with_permissions};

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