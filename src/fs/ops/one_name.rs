//! Two names that are one where they go: `Case` and `case` on a disk that ignores case,
//! an accent composed in two ways, or one name out of two folders. The first is brought.
//! The second would be written over it, or a folder's files among its files, so it is
//! skipped with all it holds, and noted. A move leaves it, and the folder it is in,
//! where they are.
//!
//! What is there is asked of the disk, by device and inode, as only the disk knows which
//! names it takes for one.

use super::own_source::{Copies, Id, id, there};
use crate::archive::given::fold;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// One that was skipped, and the one brought before it that has its place.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Skipped {
    pub at: PathBuf,
    pub taken_by: PathBuf,
}

impl Skipped {
    /// Why, in words: by the other's name, and its folder's where the two names are the
    /// same.
    pub fn why(&self) -> String {
        let name = Path::new(self.taken_by.file_name().unwrap_or_default());
        let folder = self.taken_by.parent().and_then(Path::file_name);
        let first = match folder.filter(|_| self.at.file_name() == self.taken_by.file_name()) {
            Some(folder) => super::in_brief(Path::new(folder).join(name)),
            None => super::in_brief(name),
        };
        format!("{first} is in its place")
    }
}

/// An empty file by its folder, its name as a disk may compare it and itself.
pub(super) type Empty = (Id, String, Id);

/// The empty file at `at`, if that is one. [`there`] doesn't know it.
fn empty(at: &Path) -> Option<Empty> {
    let there = fs::symlink_metadata(at).ok()?;
    if !there.is_file() || there.len() > 0 {
        return None;
    }
    let folder = at.parent().filter(|at| !at.as_os_str().is_empty());
    let folder = fs::metadata(folder.unwrap_or(Path::new("."))).ok()?;
    let name = fold(&at.file_name()?.to_string_lossy());
    Some((id(&folder), name, id(&there)))
}

/// How much of [`there`] is what `src` is written to: a link goes to the place itself,
/// whatever one there leads to. What a new one leads to wasn't brought either.
fn ways(src: &Path) -> usize {
    let is_link = fs::symlink_metadata(src).is_ok_and(|there| there.is_symlink());
    if is_link { 1 } else { 2 }
}

/// [`ways`], of what a folder holds. A folder in it goes into one that a link there leads
/// to, with what that one has: the user joined the two, and they aren't one name.
fn ways_within(src: &Path) -> usize {
    match fs::symlink_metadata(src) {
        Ok(there) if there.is_dir() => 1,
        _ => ways(src),
    }
}

impl Copies {
    /// Whether something else was brought to `dst` before `src`, which is then skipped,
    /// and noted. An error in an archive, which isn't to be written without it.
    pub fn is_taken(&mut self, src: &Path, dst: &Path) -> io::Result<bool> {
        self.is_taken_by(src, dst, ways(src))
    }

    /// [`Self::is_taken`], of what a folder holds.
    pub(super) fn is_taken_within(&mut self, src: &Path, dst: &Path) -> io::Result<bool> {
        self.is_taken_by(src, dst, ways_within(src))
    }

    fn is_taken_by(&mut self, src: &Path, dst: &Path, ways: usize) -> io::Result<bool> {
        let mut there = there(dst).take(ways);
        let first = there.find_map(|at| self.brought.get(&at));
        let first = first.or_else(|| self.empties.get(&empty(dst)?));
        let Some(first) = first.filter(|first| *first != src) else {
            return Ok(false);
        };
        let skipped = Skipped {
            at: src.to_path_buf(),
            taken_by: first.clone(),
        };
        if self.apart.unlocked {
            return Err(io::Error::new(io::ErrorKind::AlreadyExists, skipped.why()));
        }
        self.skipped.push(skipped);
        Ok(true)
    }

    /// Bring `src` to `dst` with `bring`, and know what is there from then on.
    pub(super) fn brings(
        &mut self,
        src: &Path,
        dst: &Path,
        bring: impl FnOnce(&mut Self) -> io::Result<()>,
    ) -> io::Result<()> {
        // A move leaves nothing at `src` to ask.
        self.brings_by(src, dst, ways(src), bring)
    }

    /// [`Self::brings`], of what a folder holds.
    pub(super) fn brings_within(
        &mut self,
        src: &Path,
        dst: &Path,
        bring: impl FnOnce(&mut Self) -> io::Result<()>,
    ) -> io::Result<()> {
        self.brings_by(src, dst, ways_within(src), bring)
    }

    fn brings_by(
        &mut self,
        src: &Path,
        dst: &Path,
        ways: usize,
        bring: impl FnOnce(&mut Self) -> io::Result<()>,
    ) -> io::Result<()> {
        bring(self)?;
        for at in there(dst).take(ways) {
            self.brought.insert(at, src.to_path_buf());
        }
        if let Some(empty) = empty(dst) {
            self.empties.insert(empty, src.to_path_buf());
        }
        Ok(())
    }

    /// How many were left out or skipped until now.
    pub const fn missed(&self) -> usize {
        self.left_out.len() + self.skipped.len()
    }

    /// Those that were skipped, which [`Self::whole`] then says nothing of.
    pub fn take_skipped(&mut self) -> Vec<Skipped> {
        std::mem::take(&mut self.skipped)
    }

    /// The sources that a move to another disk left where they are, all of each, as
    /// something in them was skipped.
    pub fn take_kept(&mut self) -> Vec<PathBuf> {
        std::mem::take(&mut self.kept)
    }
}
