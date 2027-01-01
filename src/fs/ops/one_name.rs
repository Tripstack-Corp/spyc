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
//! In a folder that may be written to but not listed, no name can be compared: what comes
//! is skipped where something is.
//!
//! [`Apart::given_back`]: super::Apart::given_back

use super::apart::is_beside_a_file;
use super::named::Named as _;
use super::own_source::{Copies, Id, id, there};
use crate::archive::given::fold;
use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::fs::{self, Metadata};
use std::io;
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::{DirEntryExt as _, MetadataExt as _};
use std::path::{Path, PathBuf};
use unicode_normalization::UnicodeNormalization as _;

/// One that was skipped, or that a move left where it was.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Skipped {
    pub at: PathBuf,
    pub because: Why,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Why {
    /// This one was brought to its place before it.
    TakenBy(PathBuf),
    /// This one has its place, there under another name.
    ThereAs(PathBuf),
    /// One is there by a name that can't be known, as its folder can't be listed.
    NotListed,
    /// A file came to its place since spyc looked, or since the user was asked.
    Came,
    /// The file at its place isn't as it was when the user was asked.
    Changed,
    /// A move copied it, and its disk said there was no such file to remove.
    NotRemoved,
}

impl Skipped {
    /// Why, in words: by the other's name, and its folder's where the two names are the
    /// same.
    pub fn why(&self) -> String {
        let taken_by = match &self.because {
            Why::TakenBy(at) | Why::ThereAs(at) => at,
            Why::NotListed => return "one is there, in a folder you can't list".to_owned(),
            Why::Came => return "one came there since spyc looked".to_owned(),
            Why::Changed => return "the one there changed since you were asked".to_owned(),
            Why::NotRemoved => return "copied, but the original couldn't be removed".to_owned(),
        };
        let name = Path::new(taken_by.file_name().unwrap_or_default());
        let folder = taken_by.parent().and_then(Path::file_name);
        let first = match folder.filter(|_| self.at.file_name() == taken_by.file_name()) {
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

/// The names in a folder, by how a disk may compare them, each with its number there. It is
/// listed again only for something that has a name or a number not listed then: another
/// program put it there since. On a disk where a file hasn't the number it is listed with,
/// as an empty one on FAT, one that took a listed name since is known by its name alone.
pub(super) struct Listed {
    names: HashMap<String, Vec<(OsString, u64)>>,
    /// Whether a file has the number it is listed with, which not every disk does.
    numbered: bool,
}

impl Listed {
    pub(super) fn of(folder: &Path) -> io::Result<Self> {
        #[cfg(test)]
        LISTINGS.set(LISTINGS.get() + 1);
        let mut names: HashMap<String, Vec<(OsString, u64)>> = HashMap::new();
        for entry in fs::read_dir(folder)? {
            let entry = entry?;
            let name = entry.file_name();
            let alike = names.entry(fold(&name.to_string_lossy())).or_default();
            alike.push((name, entry.ino()));
        }
        let numbered = true;
        Ok(Self { names, numbered })
    }

    /// Whether it lists `name`, its accents composed in either way.
    pub(super) fn has(&self, name: &OsStr) -> bool {
        let mut alike = self.alike(name).iter();
        alike.any(|(its, _)| same_but_for_accents(its, name) || its == name)
    }

    fn alike(&self, name: &OsStr) -> &[(OsString, u64)] {
        let alike = self.names.get(&fold(&name.to_string_lossy()));
        alike.map_or(&[], Vec::as_slice)
    }

    /// Whether `there` was listed as `name`, and is still the same file.
    fn still_has(&self, name: &OsStr, there: &Metadata) -> bool {
        (self.alike(name).iter())
            .any(|(listed, ino)| listed == name && (!self.numbered || *ino == there.ino()))
    }

    /// The name that `there`, found in `folder` as `name`, has in it: `name` itself if
    /// that is one.
    fn name_of(&self, folder: &Path, name: &OsStr, there: &Metadata) -> Option<&OsString> {
        let alike = || self.alike(name).iter().map(|(listed, _)| listed);
        (alike().find(|listed| *listed == name))
            .or_else(|| alike().find(|listed| is_at(&folder.join(listed), there)))
    }

    /// The same, of one whose two names [`fold`] doesn't know for one.
    fn any_name_of(&self, folder: &Path, there: &Metadata) -> Option<&OsString> {
        let mut all = self.names.values().flatten().map(|(name, _)| name);
        all.find(|name| is_at(&folder.join(name), there))
    }
}

#[cfg(test)]
thread_local! {
    /// How many times this thread listed a folder.
    pub(super) static LISTINGS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Whether what is at `at` is what is `there`.
fn is_at(at: &Path, there: &Metadata) -> bool {
    fs::symlink_metadata(at).is_ok_and(|at| id(&at) == id(there))
}

/// Whether `dst` is `src` itself, by another form of the name it has in its folder: on a
/// disk that takes `Notes` and `notes` for one. A file with two hard links there has both
/// its names listed, and neither is a form of the other.
pub fn is_new_form(src: &Path, dst: &Path) -> bool {
    let Some((name, new)) = src.file_name().zip(dst.file_name()) else {
        return false;
    };
    let folder = |at: &Path| fs::metadata(folder_of(at)).map(|folder| id(&folder)).ok();
    name != new
        && fs::symlink_metadata(dst).is_ok_and(|there| is_at(src, &there))
        && folder(src).is_some_and(|one| folder(dst) == Some(one))
        && Listed::of(folder_of(src))
            .is_ok_and(|listed| matches!(listed.alike(new), [(only, _)] if only == name))
}

/// Whether two names are one but for how their accents are composed.
pub(super) fn same_but_for_accents(a: &OsStr, b: &OsStr) -> bool {
    let both = a.to_str().zip(b.to_str());
    both.is_some_and(|(a, b)| a.nfd().eq(b.nfd()))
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
        let because = match self.brought_to(dst, &at, followed) {
            Some(first) if first == src => None,
            Some(first) => Some(Why::TakenBy(first.clone())),
            None if self.came_with_its_file(src, dst) => None,
            None => self.another_at(dst, &at)?,
        };
        let Some(because) = because else {
            return Ok(false);
        };
        let at = src.to_path_buf();
        let skipped = Skipped { at, because };
        if self.apart.unlocked {
            return Err(io::Error::new(io::ErrorKind::AlreadyExists, skipped.why()));
        }
        self.skipped.push(skipped);
        Ok(true)
    }

    /// What was brought to `dst`, where something is `there`.
    fn brought_to(&self, dst: &Path, at: &Metadata, followed: bool) -> Option<&PathBuf> {
        there(dst, at.clone(), followed)
            .find_map(|at| self.brought.get(&at))
            .or_else(|| self.empties.get(&empty(dst, at)?))
    }

    /// Whether `src` is where macOS keeps a file's attributes on a disk with none, and
    /// `dst` came as that file was brought.
    pub(super) fn came_with_its_file(&self, src: &Path, dst: &Path) -> bool {
        let file = |at: &Path| {
            let name = at.file_name().filter(|name| is_beside_a_file(name))?;
            Some(at.with_file_name(OsStr::from_bytes(&name.as_bytes()[2..])))
        };
        let Some((src, dst)) = file(src).zip(file(dst)) else {
            return false;
        };
        let at = fs::symlink_metadata(&dst).ok();
        at.is_some_and(|at| self.brought_to(&dst, &at, true) == Some(&src))
    }

    /// Why nothing is brought to `dst`, where something is `there`: it has another name, or
    /// its folder is one this user can't list. An error when its name can't be known for
    /// another reason: the folder can't be read, or the disk not asked.
    fn another_at(&mut self, dst: &Path, there: &Metadata) -> io::Result<Option<Why>> {
        let Some(name) = dst.file_name() else {
            return Ok(None);
        };
        let folder = folder_of(dst);
        let known = self.listed.get(folder);
        if known.is_some_and(|known| known.still_has(name, there)) {
            return Ok(None);
        }
        let known = known.and_then(|known| {
            // One listed as `name` was replaced since.
            let its = known.name_of(folder, name, there)?;
            (its != name).then(|| its.clone())
        });
        let its = if known.is_some() {
            known
        } else {
            let mut now = match Listed::of(folder) {
                Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
                    return Ok(Some(Why::NotListed));
                }
                now => now.at(folder)?,
            };
            let any = || now.any_name_of(folder, there);
            let its = now.name_of(folder, name, there).or_else(any).cloned();
            now.numbered = its.as_deref() != Some(name) || now.still_has(name, there);
            self.listed.insert(folder.to_path_buf(), now);
            its
        };
        let Some(its) = its else {
            // Gone again, or in no list, as some network disks have it.
            let there = fs::symlink_metadata(dst).is_ok();
            return Ok(there.then(|| Why::ThereAs(dst.to_path_buf())));
        };
        if its == name {
            return Ok(None);
        }
        let same = match self.apart.given_back(folder, name) {
            Ok(given_back) => given_back == its,
            Err(e) if same_but_for_accents(&its, name) => return Err(e).at(dst),
            Err(_) => false,
        };
        Ok((!same).then(|| Why::ThereAs(folder.join(its))))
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
        if self.just_skipped(src) {
            return Ok(());
        }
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

    /// What it couldn't give the copies it made.
    pub fn take_not_kept(&mut self) -> super::NotKept {
        std::mem::take(&mut self.not_kept)
    }

    /// The folders of its own that it couldn't remove, and why.
    pub fn take_stays(&mut self) -> Vec<(PathBuf, io::Error)> {
        self.apart.take_stays()
    }
}
