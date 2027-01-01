//! What a move brought to another disk is on that disk before its source goes: a system
//! keeps what is written in memory for a while, and a power cut would lose the copy with
//! the source gone (#2792).
//!
//! Linux writes all that waits for a disk at one call. Elsewhere each file and folder is
//! handed over by itself, which tells of a write that failed, and the disk is then told
//! once to keep what it was given. So sources that come one after another are flushed and
//! removed together ([`Copies::finish_moves`]).

use super::own_source::{Copies, Id, id};
use super::{led_to, named::Named as _};
use crate::fs::atomic;
use std::collections::HashMap;
use std::fs::{self, File, Metadata};
use std::io;
use std::path::{Path, PathBuf};

/// The bytes a move brings before what has arrived is flushed and its sources go, though
/// more is to come: what is moved by then stays moved should spyc end.
const TOGETHER: u64 = 256 * 1024 * 1024;

/// A source that a move has copied whole and is to remove.
pub(super) struct Arrived {
    pub(super) src: PathBuf,
    pub(super) dst: PathBuf,
    /// The folders to close once it has gone.
    pub(super) closes: Vec<super::moved::Closes>,
}

/// What is to be on its disk.
#[derive(Default)]
pub(super) struct ToDisk {
    /// Something on each disk, by its device number.
    disks: HashMap<u64, File>,
    /// Those handed over, each with why it couldn't be: a system may tell of that once, and
    /// say that the next flush went well.
    folders: HashMap<Id, Option<String>>,
}

impl ToDisk {
    /// Hand over the file at `dst`, which is as `there` says, or what a link there leads
    /// to, with the name it has in its folder.
    pub(super) fn file(&mut self, dst: &Path, there: &Metadata) -> io::Result<()> {
        if cfg!(not(target_os = "linux")) || !self.has_disk_of(there) {
            // One that its owner can't read may be written, and one that is closed to both
            // is on its disk as far as spyc can tell.
            let opened = File::open(dst).or_else(|_| File::options().write(true).open(dst));
            if let Some(file) = unless_closed(opened).at(dst)? {
                self.hand_over(file, there, atomic::flush_file)?;
            }
        }
        let is_link = fs::symlink_metadata(dst).is_ok_and(|there| there.is_symlink());
        if is_link {
            self.folder_of(&led_to(dst).at(dst)?)?;
        }
        Ok(())
    }

    /// Hand over the names in the folder at `at`.
    pub(super) fn folder(&mut self, at: &Path) -> io::Result<()> {
        let there = fs::metadata(at).at(at)?;
        if let Some(failed) = self.folders.get(&id(&there)) {
            return (failed.clone()).map_or(Ok(()), |why| Err(io::Error::other(why)));
        }
        if cfg!(target_os = "linux") && self.has_disk_of(&there) {
            return Ok(());
        }
        let done = match unless_closed(File::open(at)).at(at)? {
            Some(folder) => self.hand_over(folder, &there, atomic::sync_dir),
            None => Ok(()),
        };
        let failed = done.as_ref().err().map(io::Error::to_string);
        self.folders.insert(id(&there), failed);
        done
    }

    /// [`Self::folder`], of the one that `at` is in.
    pub(super) fn folder_of(&mut self, at: &Path) -> io::Result<()> {
        let folder = at.parent().filter(|at| !at.as_os_str().is_empty());
        self.folder(folder.unwrap_or(Path::new(".")))
    }

    /// Hand over all that is at `at`, which spyc has just unpacked. A link and a pipe are
    /// only names in their folder, and to open one may lead elsewhere or wait.
    fn tree(&mut self, at: &Path) -> io::Result<()> {
        let there = fs::symlink_metadata(at).at(at)?;
        if there.is_file() {
            return self.file(at, &there);
        }
        if !there.is_dir() {
            return Ok(());
        }
        let held = unless_closed(fs::read_dir(at)).at(at)?;
        for entry in held.into_iter().flatten() {
            self.tree(&entry.at(at)?.path())?;
        }
        self.folder(at)
    }

    fn has_disk_of(&self, there: &Metadata) -> bool {
        self.disks.contains_key(&id(there).0)
    }

    fn hand_over(
        &mut self,
        opened: File,
        there: &Metadata,
        flush: impl FnOnce(&File) -> io::Result<()>,
    ) -> io::Result<()> {
        if cfg!(not(target_os = "linux")) {
            flush(&opened)?;
        }
        self.disks.entry(id(there).0).or_insert(opened);
        Ok(())
    }

    /// Have each disk keep what it was given.
    pub(super) fn flush(self) -> io::Result<()> {
        self.disks
            .into_values()
            .try_for_each(|on_it| atomic::sync_disk(&on_it))
    }
}

/// The first of `failed`, one for each source that stays, and how many others there are.
pub(super) fn first_of(failed: Vec<io::Error>) -> io::Result<()> {
    let more = failed.len().saturating_sub(1);
    match failed.into_iter().next() {
        None => Ok(()),
        Some(first) if more == 0 => Err(first),
        Some(first) => Err(io::Error::new(
            first.kind(),
            format!("{first} (and {more} more)"),
        )),
    }
}

/// Have `take` move `paths`, all that spyc has unpacked in the folder `within`, to the
/// system trash. After an `Ok` they are kept there through a power cut, so that the
/// graveyard's copy may go (#2749).
///
/// They are handed to their disk before, as macOS may not let spyc read in its trash. The
/// disk is told to keep them after, with the names that changed: what is renamed leaves
/// `within` and arrives in one step of the disk, so `within` stands for both folders.
pub fn kept_by_the_trash(
    paths: &[PathBuf],
    within: &Path,
    take: impl FnOnce(&[PathBuf]) -> io::Result<()>,
) -> io::Result<()> {
    let mut disk = ToDisk::default();
    let but = |said: &str, e: &io::Error| io::Error::new(e.kind(), format!("{said}: {e}"));
    let given = paths.iter().try_for_each(|at| disk.tree(at));
    given.map_err(|e| but("it can't be flushed to its disk", &e))?;
    take(paths)?;
    let kept = disk.folder(within).and_then(|()| disk.flush());
    kept.map_err(|e| {
        but(
            "it is in the system trash, but may not be on the disk yet",
            &e,
        )
    })
}

/// `opened`, or nothing where this user may not.
fn unless_closed<T>(opened: io::Result<T>) -> io::Result<Option<T>> {
    match opened {
        Err(e) if e.kind() == io::ErrorKind::PermissionDenied => Ok(None),
        opened => opened.map(Some),
    }
}

impl Copies {
    /// `src` was copied whole to `dst`, on another disk, and goes with the next
    /// [`Self::finish_moves`].
    pub(super) fn has_arrived(&mut self, src: &Path, dst: &Path) -> io::Result<()> {
        self.arrived.push(Arrived {
            src: src.to_path_buf(),
            dst: dst.to_path_buf(),
            closes: std::mem::take(&mut self.closes),
        });
        if self.sources.unflushed < TOGETHER {
            return Ok(());
        }
        self.finish_moves()
    }

    /// Remove the source of each that has arrived, once all of them are on their disk. One
    /// that isn't there whole stays, and so do all when the disk can't keep them: the error
    /// names the first and counts the others. One that stays is copied again by the next move, into the same
    /// folders, so they aren't closed.
    pub(super) fn finish_moves(&mut self) -> io::Result<()> {
        self.sources.unflushed = 0;
        let arrived = std::mem::take(&mut self.arrived);
        let (there, mut failed) = self.sources.on_disk(arrived);
        for one in there {
            let skipped = self.skipped.len();
            let gone = (self.sources).remove_as_copied(&one.src, &one.dst, &mut self.skipped);
            if gone.is_ok() && self.skipped.len() == skipped {
                self.closes = one.closes;
                self.close();
            }
            failed.extend(gone.err());
        }
        first_of(failed)
    }
}
