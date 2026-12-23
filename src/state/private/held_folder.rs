//! A folder of this user's under the state root that spyc holds open, for a
//! file another program writes by its path: the copy of an archive member an
//! editor is handed (`App::editor_target`). What spyc reads back from it
//! goes through the held handle, so a folder swapped in for it since is never
//! read, and only a plain file of this user's with one link, at most
//! [`MAX_READ_BACK`] bytes, is: a link, a FIFO or a device planted as the
//! file is refused, never read.

use std::io;
use std::os::fd::OwnedFd;
use std::path::{Path, PathBuf};

use rustix::fs::{AtFlags, Mode, OFlags};

/// The most spyc reads back from a held folder, 256 MiB. The file is read
/// whole into memory on the loop's thread, so the bound keeps a planted or
/// runaway file from taking spyc's memory; a file someone edits by hand is
/// far smaller.
pub const MAX_READ_BACK: u64 = 256 << 20;

/// What a held folder's name is followed by in the note beside it
/// ([`HeldFolder::note`]).
const NOTE: &str = ".note";

/// A new folder under the state root, `0700` and checked from the held
/// root down, held open; removed, with what is in it and the note beside it,
/// when this drops.
#[derive(Debug)]
pub struct HeldFolder {
    fd: OwnedFd,
    path: PathBuf,
}

/// A new [`HeldFolder`] for an editor's copy: `edits/<pid>-<unique>` under
/// the state root. Refused when there is no state root.
pub fn edit_folder() -> io::Result<HeldFolder> {
    let root = crate::state::state_root().ok_or_else(|| {
        super::refused(anyhow::anyhow!(
            "no state directory to hold an editor's copy in"
        ))
    })?;
    let path = root.join("edits").join(format!(
        "{}-{}",
        std::process::id(),
        uuid::Uuid::now_v7().simple()
    ));
    let fd = super::walk(&path, true)?.ok_or_else(|| {
        super::refused(anyhow::anyhow!(
            "{} isn't under the state directory",
            path.display()
        ))
    })?;
    Ok(HeldFolder { fd, path })
}

/// Where the note beside the held folder `path` is.
pub fn note_beside(path: &Path) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(NOTE);
    path.with_file_name(name)
}

impl HeldFolder {
    /// Write `text` beside the folder, for the spyc that starts after this
    /// one was killed, when nothing removes either.
    pub fn note(&self, text: &str) -> io::Result<()> {
        super::write(&note_beside(&self.path), text.as_bytes())
    }

    /// The folder's path, as a program spyc starts names a file in it.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The size and modification time of `name` in the held folder, looked
    /// at without following a link.
    pub fn stamp(&self, name: &std::ffi::OsStr) -> Option<(u64, std::time::SystemTime)> {
        let st = rustix::fs::statat(&self.fd, name, AtFlags::SYMLINK_NOFOLLOW).ok()?;
        let listed = super::Listed {
            name: name.to_os_string(),
            path: self.path.join(name),
            stat: st,
        };
        Some((listed.len(), listed.modified()))
    }

    /// The bytes of `name` in the held folder: opened through its handle
    /// without following a link or waiting on a FIFO, and read only when the
    /// file opened is a plain file of this user's with one link, at most
    /// `limit` bytes.
    pub fn read(&self, name: &std::ffi::OsStr, limit: u64) -> io::Result<Vec<u8>> {
        use std::io::Read as _;
        let at = self.path.join(name);
        let fd = rustix::fs::openat(
            &self.fd,
            name,
            OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
            Mode::empty(),
        )?;
        let st = super::own_file(&fd, &at)?;
        if st.st_nlink > 1 {
            return Err(super::refused(anyhow::anyhow!(
                "{} has {} links; spyc doesn't read it",
                at.display(),
                st.st_nlink
            )));
        }
        let len = u64::try_from(st.st_size).unwrap_or(u64::MAX);
        if len > limit {
            return Err(too_big(&at, len, limit));
        }
        let mut out = Vec::new();
        std::fs::File::from(fd)
            .take(limit + 1)
            .read_to_end(&mut out)?;
        let read = u64::try_from(out.len()).unwrap_or(u64::MAX);
        if read > limit {
            return Err(too_big(&at, read, limit));
        }
        Ok(out)
    }
}

impl Drop for HeldFolder {
    fn drop(&mut self) {
        let _ = super::remove_tree(&self.path);
        let _ = super::remove(&note_beside(&self.path));
    }
}

fn too_big(at: &Path, len: u64, limit: u64) -> io::Error {
    super::refused(anyhow::anyhow!(
        "{} is {len} bytes or more, past the {limit} spyc reads back; spyc doesn't read it",
        at.display()
    ))
}
