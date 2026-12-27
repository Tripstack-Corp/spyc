//! Two names that are one where they go: `Case` and `case` on a disk that ignores case,
//! an accent composed in two ways, or one name out of two folders. The first is brought.
//! The second would be written over it, or a folder's files among its files, so it is
//! skipped with all it holds, and noted. A move leaves it, and the folder it is in,
//! where they are.
//!
//! What is there is asked of the disk, by device and inode, as only the disk knows which
//! names it takes for one.
//!
//! What was there before is replaced, or joined, only under exactly the name that comes,
//! byte for byte as the folder lists it. Under another it is another file, which an
//! earlier `M` may have left with no other copy: the one that comes is skipped too. A
//! disk may list a name in another form than it was given, as HFS+ does an accent. Asked
//! what it makes of the name that comes ([`Apart::given_back`]), it answers with the one
//! it lists, where the two are the same. On HFS+ that is so of both ways to write an
//! accent: what is there doesn't say which of them it was given.
//!
//! [`Apart::given_back`]: super::Apart::given_back

use super::named::Named as _;
use super::own_source::{Copies, Id, id, there};
use crate::archive::given::fold;
use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::fs::{self, Metadata};
use std::io;
use std::path::{Path, PathBuf};

/// One that was skipped, and the one that has its place: brought before it, or there
/// under another name.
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

/// The empty file at `at`, if what is `there` is one. [`there`] doesn't know it.
fn empty(at: &Path, there: &Metadata) -> Option<Empty> {
    if !there.is_file() || there.len() > 0 {
        return None;
    }
    let folder = fs::metadata(folder_of(at)).ok()?;
    let name = fold(&at.file_name()?.to_string_lossy());
    Some((id(&folder), name, id(there)))
}

fn folder_of(at: &Path) -> &Path {
    let folder = at.parent().filter(|at| !at.as_os_str().is_empty());
    folder.unwrap_or(Path::new("."))
}

/// The names in a folder, by how a disk may compare them.
pub(super) struct Listed(HashMap<String, Vec<OsString>>);

impl Listed {
    fn of(folder: &Path) -> io::Result<Self> {
        let mut names: HashMap<String, Vec<OsString>> = HashMap::new();
        for entry in fs::read_dir(folder)? {
            let name = entry?.file_name();
            let alike = names.entry(fold(&name.to_string_lossy())).or_default();
            alike.push(name);
        }
        Ok(Self(names))
    }

    /// The name that `there`, found in `folder` as `name`, has in it: `name` itself if
    /// that is one.
    fn name_of(&self, folder: &Path, name: &OsStr, there: &Metadata) -> Option<&OsString> {
        let alike = self.0.get(&fold(&name.to_string_lossy()));
        let alike = || alike.into_iter().flatten();
        let is_it = |name: &&OsString| {
            fs::symlink_metadata(folder.join(name)).is_ok_and(|at| id(&at) == id(there))
        };
        alike()
            .find(|listed| *listed == name)
            .or_else(|| alike().find(is_it))
    }

    /// The same, of one whose two names [`fold`] doesn't know for one.
    fn any_name_of(&self, folder: &Path, there: &Metadata) -> Option<&OsString> {
        self.0.values().flatten().find(|name| {
            fs::symlink_metadata(folder.join(name)).is_ok_and(|at| id(&at) == id(there))
        })
    }
}

/// Whether what a link at the place of `src` leads to is written to: not by a link, which
/// is made at the place itself. What a new one leads to wasn't brought either.
fn follows(src: &Metadata) -> bool {
    !src.is_symlink()
}

/// [`follows`], of what a folder holds. A folder in it goes into one that a link there
/// leads to, with what that one has: the user joined the two, and they aren't one name.
fn follows_within(src: &Metadata) -> bool {
    !src.is_symlink() && !src.is_dir()
}

/// [`follows`], of what can't be looked at too.
fn follows_at(src: &Path) -> bool {
    fs::symlink_metadata(src).map_or(true, |src| follows(&src))
}

impl Copies {
    /// Whether something else was brought to `dst` before `src`, or is there under a name
    /// of its own. `src` is then skipped, and noted. An error in an archive, which isn't
    /// to be written without it.
    pub fn is_taken(&mut self, src: &Path, dst: &Path) -> io::Result<bool> {
        let Ok(there) = fs::symlink_metadata(dst) else {
            return Ok(false);
        };
        self.is_taken_by(src, dst, there, follows_at(src))
    }

    /// [`Self::is_taken`], of what a folder holds, where something is `there` at `dst`.
    pub(super) fn is_taken_within(
        &mut self,
        src: (&Path, &Metadata),
        dst: &Path,
        there: Metadata,
    ) -> io::Result<bool> {
        self.is_taken_by(src.0, dst, there, follows_within(src.1))
    }

    fn is_taken_by(
        &mut self,
        src: &Path,
        dst: &Path,
        at: Metadata,
        followed: bool,
    ) -> io::Result<bool> {
        let first = there(dst, at.clone(), followed).find_map(|at| self.brought.get(&at));
        let first = first.or_else(|| self.empties.get(&empty(dst, &at)?));
        let taken_by = match first {
            Some(first) if first == src => None,
            Some(first) => Some(first.clone()),
            None => self.another_at(dst, &at)?,
        };
        let Some(taken_by) = taken_by else {
            return Ok(false);
        };
        let at = src.to_path_buf();
        let skipped = Skipped { at, taken_by };
        if self.apart.unlocked {
            return Err(io::Error::new(io::ErrorKind::AlreadyExists, skipped.why()));
        }
        self.skipped.push(skipped);
        Ok(true)
    }

    /// What is `there` at `dst`, by the name it has, if that is another. An error when its
    /// folder can't be read, which leaves that unknown.
    fn another_at(&mut self, dst: &Path, there: &Metadata) -> io::Result<Option<PathBuf>> {
        let Some(name) = dst.file_name() else {
            return Ok(None);
        };
        let folder = folder_of(dst);
        let known = self.listed.get(folder);
        let mut its = known.and_then(|known| known.name_of(folder, name, there).cloned());
        if its.is_none() {
            // It may have come since the folder was listed.
            let now = Listed::of(folder).at(folder)?;
            let any = || now.any_name_of(folder, there);
            its = now.name_of(folder, name, there).or_else(any).cloned();
            self.listed.insert(folder.to_path_buf(), now);
        }
        let Some(its) = its else {
            // Gone again, or in no list, as some network disks have it.
            let there = fs::symlink_metadata(dst).is_ok();
            return Ok(there.then(|| dst.to_path_buf()));
        };
        let same = its == name
            || (self.apart.given_back(folder, name)).is_ok_and(|given_back| given_back == its);
        Ok((!same).then(|| folder.join(its)))
    }

    /// Bring `src` to `dst` with `bring`, and know what is there from then on.
    pub(super) fn brings(
        &mut self,
        src: &Path,
        dst: &Path,
        bring: impl FnOnce(&mut Self) -> io::Result<()>,
    ) -> io::Result<()> {
        // A move leaves nothing at `src` to ask.
        self.brings_by(src, dst, follows_at(src), bring)
    }

    /// [`Self::brings`], of what a folder holds.
    pub(super) fn brings_within(
        &mut self,
        src: (&Path, &Metadata),
        dst: &Path,
        bring: impl FnOnce(&mut Self) -> io::Result<()>,
    ) -> io::Result<()> {
        self.brings_by(src.0, dst, follows_within(src.1), bring)
    }

    fn brings_by(
        &mut self,
        src: &Path,
        dst: &Path,
        followed: bool,
        bring: impl FnOnce(&mut Self) -> io::Result<()>,
    ) -> io::Result<()> {
        bring(self)?;
        let Ok(at) = fs::symlink_metadata(dst) else {
            return Ok(());
        };
        if let Some(empty) = empty(dst, &at) {
            self.empties.insert(empty, src.to_path_buf());
        }
        for at in there(dst, at, followed) {
            self.brought.insert(at, src.to_path_buf());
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
