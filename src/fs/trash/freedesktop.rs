//! The freedesktop trash, on the disk. A file goes to the home trash when it is on that
//! one's disk, else to a trash at the top of its own, and when it can have none there to
//! the home trash after all, as a copy.
//!
//! In a trash, `info/NAME.trashinfo` is made first, and only where there is none: that
//! takes the name, so of two spycs, or a spyc and a desktop, one gets it. `files/NAME`
//! comes after, never over anything. A desktop lists what has both.

use super::{about, of, rules};
use crate::fs::ops;
use std::fs::{self, DirBuilder, OpenOptions};
use std::io::{self, Write as _};
use std::os::unix::fs::{DirBuilderExt as _, MetadataExt as _, OpenOptionsExt as _};
use std::path::{Path, PathBuf};

/// Move each of `paths` to a trash, `home` being the user's own. Each is absolute, with
/// no link in its folder's path.
pub(super) fn put(paths: &[PathBuf], home: &Path) -> io::Result<()> {
    paths.iter().try_for_each(|at| put_one(at, home))
}

fn put_one(at: &Path, home: &Path) -> io::Result<()> {
    let folder = at.parent().ok_or_else(|| about(at, "it has no folder"))?;
    // The folder's, not the file's: on an overlay the two may differ.
    let disk = folder.metadata().map_err(|e| of(folder, &e))?.dev();
    // Before there is a trash, that of the nearest folder above it.
    let homes = home.ancestors().find_map(|above| above.metadata().ok());
    if homes.is_none_or(|homes| homes.dev() != disk) {
        let top = top_of(folder, disk);
        let uid = rustix::process::getuid().as_raw();
        if let Ok(trash) = Trash::of_disk(top, uid) {
            return trash.take(at, at.strip_prefix(top).unwrap_or(at));
        }
    }
    Trash::at(home)?.take(at, at)
}

/// The highest folder on the disk `disk` that `folder`, on it, is in.
fn top_of(folder: &Path, disk: u64) -> &Path {
    let on_it = |at: &&Path| at.metadata().is_ok_and(|there| there.dev() == disk);
    let above = folder.ancestors().take_while(on_it);
    above.last().unwrap_or(folder)
}

pub(super) struct Trash {
    files: PathBuf,
    info: PathBuf,
}

impl Trash {
    /// The one at `at`, made if it isn't there.
    pub(super) fn at(at: &Path) -> io::Result<Self> {
        let made = |name| {
            let folder = at.join(name);
            let mut new = DirBuilder::new();
            let made = new.recursive(true).mode(0o700).create(&folder);
            made.map_err(|e| of(&folder, &e)).map(|()| folder)
        };
        Ok(Self {
            files: made("files")?,
            info: made("info")?,
        })
    }

    /// The user `uid`'s on the disk whose top is `top`: in the `.Trash` an administrator
    /// made there for all, or one of its own.
    pub(super) fn of_disk(top: &Path, uid: u32) -> io::Result<Self> {
        let shared = top.join(".Trash");
        let there = fs::symlink_metadata(&shared);
        if there.is_ok_and(|there| rules::may_be_shared(there.is_dir(), there.mode()))
            && let Ok(trash) = Self::own(&shared.join(uid.to_string()), uid)
        {
            return Ok(trash);
        }
        Self::own(&top.join(format!(".Trash-{uid}")), uid)
    }

    /// The one at `at`, where another user may have put a folder of theirs, or a link.
    fn own(at: &Path, uid: u32) -> io::Result<Self> {
        match DirBuilder::new().mode(0o700).create(at) {
            Err(e) if e.kind() != io::ErrorKind::AlreadyExists => return Err(of(at, &e)),
            _ => {}
        }
        let there = fs::symlink_metadata(at).map_err(|e| of(at, &e))?;
        if !there.is_dir() || there.uid() != uid {
            return Err(about(at, "it isn't a folder of this user's"));
        }
        Self::at(at)
    }

    /// Move `from` in, its `.trashinfo` saying that it was at `was`.
    pub(super) fn take(&self, from: &Path, was: &Path) -> io::Result<()> {
        let name = from.file_name();
        let name = name.ok_or_else(|| about(from, "it has no name"))?;
        let now = jiff::ZonedDateTime::now().strftime("%Y-%m-%dT%H:%M:%S");
        let text = rules::info(was, &now.to_string());
        let mut nth = 0;
        loop {
            nth += 1;
            let name = rules::name_in_trash(name, nth);
            let info = self.info.join(rules::info_name(&name));
            match write_new(&info, &text) {
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                written => written.map_err(|e| of(&info, &e))?,
            }
            let to = self.files.join(name);
            let Err(e) = ops::move_or_copy_new(from, &to) else {
                return Ok(());
            };
            let taken = e.kind() == io::ErrorKind::AlreadyExists;
            // A whole copy stays when what it is of can't be removed, so this does too.
            if taken || fs::symlink_metadata(&to).is_err() {
                let _ = fs::remove_file(&info);
            }
            if !taken {
                return Err(e);
            }
        }
    }
}

/// Write `text` to a new file at `at`, or leave none.
fn write_new(at: &Path, text: &str) -> io::Result<()> {
    let mut new = OpenOptions::new();
    let mut file = new.write(true).create_new(true).mode(0o600).open(at)?;
    file.write_all(text.as_bytes()).inspect_err(|_| {
        let _ = fs::remove_file(at);
    })
}
