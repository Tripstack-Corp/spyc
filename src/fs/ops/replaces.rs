//! The files a copy or a move would put another in the place of. They are looked for
//! before anything is written, so that the user is asked once, and what they said yes to
//! is then all that is replaced: each file as it was when it was looked at. One that came
//! or changed since is left as it is, and what was to go there is skipped.
//!
//! Only names, times and lengths are read. No file is opened, as a named pipe holds up
//! whoever opens one.

use super::apart::is_beside_a_file;
use super::one_name::{Listed, Skipped, Why};
use super::own_source::{Copies, Id, Was, as_it_is, id, on_two_disks};
use super::{led_to, same_file, two_links_alike};
use crate::fs::entry::Seen;
use std::collections::{HashMap, HashSet};
use std::ffi::OsStr;
use std::fs::{self, Metadata};
use std::io;
use std::os::unix::ffi::OsStrExt as _;
use std::path::{Path, PathBuf};

/// The files that may be replaced, each as it was when it was looked at.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct May {
    files: HashMap<PathBuf, File>,
    /// Where each source that replaces any goes, and whether that is a folder.
    under: Vec<(PathBuf, bool)>,
    /// What each source was then.
    sources: Seen,
}

#[derive(Debug, PartialEq, Eq)]
struct File {
    was: Was,
    /// Which file it is, `None` where that can't be told: an empty one, as macOS gives all
    /// on a FAT disk one number, and a member of an archive.
    id: Option<Id>,
    /// The path it is written to by, which a link there may lead on from.
    by: PathBuf,
}

impl File {
    fn of(there: &Metadata, by: &Path) -> Self {
        Self {
            was: as_it_is(there),
            id: (there.len() > 0).then(|| id(there)),
            by: by.to_path_buf(),
        }
    }

    fn is_as(&self, other: &Self) -> bool {
        self.was == other.was && self.id == other.id
    }
}

/// The file whose attributes macOS keeps at `at`, if that is where it does.
fn its_file(at: &Path) -> Option<PathBuf> {
    let name = at.file_name().filter(|name| is_beside_a_file(name))?;
    Some(at.with_file_name(OsStr::from_bytes(&name.as_bytes()[2..])))
}

impl May {
    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }

    /// How many files it is. Where macOS keeps a file's attributes in one beside it, the
    /// two are one.
    pub fn count(&self) -> usize {
        self.named().len()
    }

    /// The one file it is, if it is one.
    pub fn only(&self) -> Option<&Path> {
        match self.named()[..] {
            [only] => Some(only),
            _ => None,
        }
    }

    fn named(&self) -> Vec<&Path> {
        let all: HashSet<&Path> = self.files.values().map(|file| &*file.by).collect();
        let beside = |by: &Path| its_file(by).is_some_and(|its| all.contains(&*its));
        all.iter().copied().filter(|by| !beside(by)).collect()
    }

    /// The folder that is there already and has them all, when one source brings them.
    pub fn one_folder(&self) -> Option<&Path> {
        match &self.under[..] {
            [(folder, true)] => Some(folder),
            _ => None,
        }
    }

    /// These, of `sources` as each was seen.
    #[must_use]
    pub fn with_sources(mut self, sources: Seen) -> Self {
        self.sources = sources;
        self
    }

    /// The first source, by its path, that another came to the path of, and why, in words.
    pub fn another_source(&self) -> Option<(&Path, String)> {
        let all = self.sources.iter();
        all.filter_map(|(path, seen)| Some((path.as_path(), seen.another_at(path)?)))
            .min()
    }

    /// Whether each file of `others` is one of these, and as it was then.
    pub fn covers(&self, others: &Self) -> bool {
        (others.files.iter())
            .all(|(at, other)| self.files.get(at).is_some_and(|file| file.is_as(other)))
    }

    /// Add the file at `at`, `len` bytes long, which isn't one on the disk by that path.
    pub fn add(&mut self, at: PathBuf, time: (i64, i64), len: u64) {
        let (was, by) = ((time, len), at.clone());
        self.files.insert(at, File { was, id: None, by });
    }

    /// Why the file at `at`, which is as `there` says, isn't to be replaced.
    fn refuses(&self, at: &Path, there: &Metadata) -> Option<Why> {
        match self.files.get(at) {
            None => Some(Why::Came),
            Some(file) if !file.is_as(&File::of(there, at)) => Some(Why::Changed),
            Some(_) => None,
        }
    }

    /// The same of the file whose attributes `src` has, where `src` is only that: the two
    /// stay together.
    fn refuses_its_file(&self, src: &Path, at: &Path) -> Option<Why> {
        let (from, to) = (its_file(src)?, its_file(at)?);
        fs::symlink_metadata(from).ok()?;
        self.refuses(&to, &fs::metadata(&to).ok()?)
    }
}

/// A look for what is replaced, stopped once `goes_on` says no.
pub struct Look<'a> {
    may: May,
    listed: HashMap<PathBuf, Option<Listed>>,
    /// The folders there that a source has joined.
    joined: HashSet<Id>,
    goes_on: &'a dyn Fn() -> bool,
}

/// The look was stopped.
#[derive(Debug)]
pub struct Stopped;

impl<'a> Look<'a> {
    pub fn new(goes_on: &'a dyn Fn() -> bool) -> Self {
        Self {
            may: May::default(),
            listed: HashMap::new(),
            joined: HashSet::new(),
            goes_on,
        }
    }

    pub fn found(self) -> May {
        self.may
    }

    /// Look at what to copy `src` to `dest`, or to move it, replaces.
    pub fn at(&mut self, src: &Path, dest: &Path, moves: bool) -> Result<(), Stopped> {
        let Some(dst) = lands_at(src, dest) else {
            return Ok(());
        };
        self.within(&dst, |look| {
            if moves && !on_two_disks(src, &dst) {
                look.renamed(src, &dst)
            } else {
                look.copied(src, &dst)
            }
        })
    }

    /// Do `look` for one source, which goes to `dst`. One for a folder that another source
    /// has joined before is skipped with all it holds, and so is one for a folder there by
    /// another name.
    pub fn within(
        &mut self,
        dst: &Path,
        look: impl FnOnce(&mut Self) -> Result<(), Stopped>,
    ) -> Result<(), Stopped> {
        if let Ok(there) = fs::metadata(dst)
            && there.is_dir()
            && !(self.is_named(dst) && self.joined.insert(id(&there)))
        {
            return Ok(());
        }
        let before = self.may.files.len();
        look(self)?;
        if self.may.files.len() > before {
            self.may.under.push((dst.to_path_buf(), dst.is_dir()));
        }
        Ok(())
    }

    fn copied(&mut self, src: &Path, dst: &Path) -> Result<(), Stopped> {
        let Ok(from) = fs::symlink_metadata(src) else {
            return Ok(());
        };
        if from.is_file() {
            return self.file(dst);
        }
        // A link and a named pipe are made only where nothing is.
        if !from.is_dir() || !dst.is_dir() || !self.is_named(dst) {
            return Ok(());
        }
        self.goes_on()?;
        #[cfg(test)]
        crate::fs::read_watch::on_read(src);
        for entry in fs::read_dir(src).into_iter().flatten().flatten() {
            self.copied(&entry.path(), &dst.join(entry.file_name()))?;
        }
        Ok(())
    }

    /// A file is copied to `within`, a path in `dst`, or to `dst` itself.
    pub fn file_in(&mut self, dst: &Path, within: &str) -> Result<(), Stopped> {
        let mut at = dst.to_path_buf();
        let mut names = within.split('/').filter(|name| !name.is_empty()).peekable();
        while let Some(name) = names.next() {
            at.push(name);
            if names.peek().is_some() && (!at.is_dir() || !self.is_named(&at)) {
                return Ok(());
            }
        }
        self.file(&at)
    }

    /// A file is copied to `dst`.
    fn file(&mut self, dst: &Path) -> Result<(), Stopped> {
        self.goes_on()?;
        let Ok(at) = led_to(dst) else {
            return Ok(());
        };
        // One that can't be written to is refused, or was brought before and stays.
        if let Ok(there) = fs::metadata(&at)
            && there.is_file()
            && rustix::fs::access(&at, rustix::fs::Access::WRITE_OK).is_ok()
        {
            self.replaces(at, dst, &there);
        }
        Ok(())
    }

    /// `src` is renamed to `dst`: over a link there, not over what that leads to.
    fn renamed(&mut self, src: &Path, dst: &Path) -> Result<(), Stopped> {
        self.goes_on()?;
        let is_dir = |at| fs::symlink_metadata(at).is_ok_and(|there| there.is_dir());
        if let Ok(there) = fs::symlink_metadata(dst)
            && !there.is_dir()
            && !is_dir(src)
            && !same_file(src, dst)
            && !two_links_alike(src, dst)
        {
            self.replaces(dst.to_path_buf(), dst, &there);
        }
        Ok(())
    }

    fn replaces(&mut self, at: PathBuf, by: &Path, there: &Metadata) {
        if self.is_named(by) {
            self.may.files.insert(at, File::of(there, by));
        }
    }

    /// Whether what is at `at` is listed by that name. One there by another is another
    /// file, which nothing replaces ([`super::one_name`]). Of two ways to write an accent
    /// only the disk knows whether they are one: asking it writes, so they are taken for
    /// one here.
    fn is_named(&mut self, at: &Path) -> bool {
        let (Some(folder), Some(name)) = (at.parent(), at.file_name()) else {
            return false;
        };
        let listed = (self.listed.entry(folder.to_path_buf())).or_insert_with(|| {
            let folder = Some(folder).filter(|at| !at.as_os_str().is_empty());
            Listed::of(folder.unwrap_or(Path::new("."))).ok()
        });
        listed.as_ref().is_some_and(|listed| listed.has(name))
    }

    fn goes_on(&self) -> Result<(), Stopped> {
        crate::reads_here::reading();
        if (self.goes_on)() {
            Ok(())
        } else {
            Err(Stopped)
        }
    }
}

/// Where `src` lands when it is brought to `dest`: in the folder there, or by that name
/// where nothing is.
pub fn lands_at(src: &Path, dest: &Path) -> Option<PathBuf> {
    if dest.is_dir() {
        return Some(dest.join(src.file_name()?));
    }
    (!dest.exists()).then(|| dest.to_path_buf())
}

impl Copies {
    /// Replace no file but those of `may`.
    #[must_use]
    pub fn only(mut self, may: May) -> Self {
        self.may = Some(may);
        self
    }

    /// Whether `src` isn't to go to `at`, where a file is as `there` says. It is then
    /// skipped, and noted.
    pub(super) fn may_not(&mut self, src: &Path, at: &Path, there: &Metadata) -> bool {
        let why = (self.may.as_ref()).and_then(|may| {
            may.refuses(at, there)
                .or_else(|| may.refuses_its_file(src, at))
        });
        why.is_some_and(|why| self.skips(src, why))
    }

    /// Skip `src`, for `because`.
    pub(super) fn skips(&mut self, src: &Path, because: Why) -> bool {
        let at = src.to_path_buf();
        self.skipped.push(Skipped { at, because });
        true
    }

    /// Whether `src` was the last skipped, for what came or changed at its place.
    pub(super) fn just_skipped(&self, src: &Path) -> bool {
        let last = self.skipped.last();
        last.is_some_and(|last| last.at == src && matches!(last.because, Why::Came | Why::Changed))
    }

    /// Put `made` at `at`, by `replace` where a file it may replace is. `old` when there
    /// was one as the copy began. Whether it is there; if not, `src` is skipped.
    pub(super) fn put(
        &mut self,
        (src, made): (&Path, &Path),
        at: &Path,
        old: bool,
        replace: fn(&Path, &Path) -> io::Result<()>,
    ) -> io::Result<bool> {
        if self.may.is_none() {
            return replace(made, at).map(|()| true);
        }
        if old && let Ok(there) = fs::symlink_metadata(at) {
            if self.may_not(src, at, &there) {
                return Ok(false);
            }
            return replace(made, at).map(|()| true);
        }
        match super::arrive::rename_new(made, at) {
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                self.skips(src, Why::Came);
                Ok(false)
            }
            done => done.map(|()| true),
        }
    }
}

#[cfg(test)]
mod tests;
