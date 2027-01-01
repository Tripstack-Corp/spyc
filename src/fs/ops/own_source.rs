//! What an operation copies or moves is never what it writes to, though a link where
//! it goes may lead back there. Each file and folder is known by its device and
//! inode, so no way to the same place hides it. A copy is looked through before
//! anything is written, then each step as it comes: the links of one source may be
//! what the next one meets.
//!
//! A move to another disk removes its source only once every file of it is found in
//! one of its own at the end and is on that disk ([`super::flushed`]), and only what is
//! still as it was when it was copied ([`Sources::remove_as_copied`]).

use super::apart::{self, Apart};
use super::flushed::{Arrived, ToDisk};
use super::moved::{Closes, NotKept};
use super::named::Named as _;
use super::one_name::{Empty, Listed, Skipped, Why, is_new_form};
use super::replaces::May;
use super::special::{self, LeftOut};
use super::{led_to, reject_self_or_nested};
use std::cell::OnceCell;
use std::collections::{HashMap, HashSet};
use std::fs::{self, Metadata};
use std::io;
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};

pub(super) type Id = (u64, u64);

pub(super) fn id(of: &Metadata) -> Id {
    (of.dev(), of.ino())
}

/// What is at `at`, which is as `there` says, and, when it is `followed`, what a link
/// there leads to. No empty file: those lose nothing, and macOS gives all on a FAT disk
/// one number.
pub(super) fn there(at: &Path, there: Metadata, followed: bool) -> impl Iterator<Item = Id> {
    let led_to = (followed && there.is_symlink()).then(|| fs::metadata(at).ok());
    let both = [Some(there), led_to.flatten()].into_iter().flatten();
    both.filter(|there| !there.is_file() || there.len() > 0)
        .map(|there| id(&there))
}

/// One operation's copies or moves.
pub struct Copies {
    pub(super) apart: Apart,
    pub(super) sources: Sources,
    /// What it brought, by what is there now.
    pub(super) brought: HashMap<Id, PathBuf>,
    /// The empty files among it.
    pub(super) empties: HashMap<Empty, PathBuf>,
    /// The names in the folders that had something where it was to bring one.
    pub(super) listed: HashMap<PathBuf, Listed>,
    /// What it didn't, though nothing failed.
    pub(super) left_out: Vec<LeftOut>,
    /// What it skipped, as its place was taken.
    pub(super) skipped: Vec<Skipped>,
    /// The sources a move left whole, for what was skipped in them.
    pub(super) kept: Vec<PathBuf>,
    /// What it couldn't give the copies it made.
    pub(super) not_kept: NotKept,
    /// The folders that a move is to close at its end.
    pub(super) closes: Vec<Closes>,
    /// What a move copied whole, whose source is still to go.
    pub(super) arrived: Vec<Arrived>,
    /// The files it may replace; `None` for a copy of spyc's own, which may any.
    pub(super) may: Option<May>,
}

impl Copies {
    pub fn of(sources: &[&Path], mut apart: Apart, verb: &'static str) -> Self {
        apart.spare(sources);
        let roots = sources.iter().map(|at| at.to_path_buf()).collect();
        let sources = Sources {
            roots,
            verb,
            known: OnceCell::new(),
            moved: HashMap::new(),
            unflushed: 0,
        };
        Self {
            apart,
            sources,
            brought: HashMap::new(),
            empties: HashMap::new(),
            listed: HashMap::new(),
            left_out: Vec::new(),
            skipped: Vec::new(),
            kept: Vec::new(),
            not_kept: NotKept::default(),
            closes: Vec::new(),
            arrived: Vec::new(),
            may: None,
        }
    }

    /// Those that bring each of `pairs` to its place, or into the folder there, if
    /// none of them would write to a source or to one of `also`. A move on one disk, or
    /// to a new form of its name, is left to the rename.
    pub fn begin(pairs: &[(&Path, &Path)], also: &[&Path], verb: &'static str) -> io::Result<Self> {
        let all: Vec<&Path> = (pairs.iter().map(|(src, _)| *src))
            .chain(also.iter().copied())
            .collect();
        let copies = Self::of(&all, Apart::default(), verb);
        for (src, dest) in pairs {
            let name = src.file_name().filter(|_| dest.is_dir());
            let dst = name.map_or_else(|| dest.to_path_buf(), |name| dest.join(name));
            if verb == "move" && (!on_two_disks(src, &dst) || is_new_form(src, dest)) {
                continue;
            }
            reject_self_or_nested(src, &dst, verb)?;
            copies.sources.look_through(src, &dst)?;
        }
        Ok(copies)
    }
}

pub(super) fn on_two_disks(src: &Path, dst: &Path) -> bool {
    let to = dst.parent().and_then(|folder| fs::metadata(folder).ok());
    let from = fs::symlink_metadata(src).ok();
    from.zip(to)
        .is_some_and(|(from, to)| from.dev() != to.dev())
}

/// What is copied or moved, or copied from.
pub(super) struct Sources {
    roots: Vec<PathBuf>,
    /// `copy` or `move`.
    verb: &'static str,
    known: OnceCell<Known>,
    /// Each file and link that is moved, as it was just before its copy.
    moved: HashMap<PathBuf, Was>,
    /// The bytes of those since the last flush.
    pub(super) unflushed: u64,
}

/// A file's time and length.
pub(super) type Was = ((i64, i64), u64);

pub(super) fn as_it_is(there: &Metadata) -> Was {
    ((there.mtime(), there.mtime_nsec()), there.len())
}

#[derive(Default)]
struct Known {
    /// Every folder in them.
    folders: HashMap<Id, PathBuf>,
    /// Each that is a file, with the folder it is in: a hard link elsewhere is
    /// replaced, not written to.
    files: HashMap<(Id, Id), PathBuf>,
}

impl Sources {
    fn known(&self) -> &Known {
        self.known.get_or_init(|| {
            let mut known = Known::default();
            for root in &self.roots {
                known.add(root);
            }
            known
        })
    }

    pub(super) const fn verb(&self) -> &'static str {
        self.verb
    }

    /// Whether what is copied is then removed.
    pub(super) fn moves(&self) -> bool {
        self.verb == "move"
    }

    /// `src`, which is as `there` says, is copied next.
    pub(super) fn copies_next(&mut self, src: &Path, there: &Metadata) {
        if self.moves() {
            self.moved.insert(src.to_path_buf(), as_it_is(there));
            self.unflushed += there.len();
        }
    }

    /// An error when to bring `src` to `dst` would write to one of these.
    pub(super) fn look_through(&self, src: &Path, dst: &Path) -> io::Result<()> {
        if let Some(folder) = dst.parent() {
            self.not_a_folder(folder)?;
        }
        self.look_in(src, dst)
    }

    fn onto(&self, dst: &Path, source: &Path) -> io::Error {
        let (verb, dst, source) = (self.verb, dst.display(), source.display());
        let why = format!("cannot {verb} onto its own source: '{dst}' is '{source}'");
        io::Error::new(io::ErrorKind::InvalidInput, why)
    }

    fn look_in(&self, src: &Path, dst: &Path) -> io::Result<()> {
        // What can't be read, the copy says.
        let Ok(there) = fs::symlink_metadata(src) else {
            return Ok(());
        };
        if !there.is_dir() {
            return self.not_at(src, dst);
        }
        self.not_a_folder(dst)?;
        if !dst.is_dir() {
            return Ok(());
        }
        for entry in fs::read_dir(src).into_iter().flatten().flatten() {
            self.look_in(&entry.path(), &dst.join(entry.file_name()))?;
        }
        Ok(())
    }

    /// An error when `dst` is one of the folders.
    pub(super) fn not_a_folder(&self, dst: &Path) -> io::Result<()> {
        let there = fs::metadata(dst).ok();
        let source = there.and_then(|there| self.known().folders.get(&id(&there)));
        source.map_or(Ok(()), |source| Err(self.onto(dst, source)))
    }

    /// An error when the file `src`, written to `dst`, would be one of these or a new
    /// file in one. The folder `dst` is in was looked at.
    pub(super) fn not_at(&self, src: &Path, dst: &Path) -> io::Result<()> {
        // A link is made at `dst` itself, which has to be free.
        if fs::symlink_metadata(src).is_ok_and(|there| there.is_symlink()) {
            return Ok(());
        }
        let Ok(at) = led_to(dst) else {
            return Ok(());
        };
        let known = self.known();
        if at == dst && known.files.is_empty() {
            return Ok(());
        }
        let folder = at.parent().filter(|at| !at.as_os_str().is_empty());
        let Ok(folder) = fs::metadata(folder.unwrap_or(Path::new("."))) else {
            return Ok(());
        };
        if let Some(source) = known.folders.get(&id(&folder)) {
            let name = at.file_name().unwrap_or_default();
            return Err(self.onto(dst, &source.join(name)));
        }
        let file = fs::metadata(&at).ok();
        let source = file.and_then(|file| known.files.get(&(id(&folder), id(&file))));
        source.map_or(Ok(()), |source| Err(self.onto(dst, source)))
    }
}

impl Known {
    fn add(&mut self, root: &Path) {
        let Ok(there) = fs::symlink_metadata(root) else {
            return;
        };
        if !there.is_dir() {
            let folder = root.parent().filter(|at| !at.as_os_str().is_empty());
            if let Ok(folder) = fs::metadata(folder.unwrap_or(Path::new("."))) {
                self.files
                    .insert((id(&folder), id(&there)), root.to_path_buf());
            }
            return;
        }
        let mut folders = vec![(root.to_path_buf(), there)];
        while let Some((at, there)) = folders.pop() {
            for entry in fs::read_dir(&at).into_iter().flatten().flatten() {
                // Of the entry itself: a link isn't followed.
                if entry.file_type().is_ok_and(|kind| kind.is_dir())
                    && let Ok(there) = entry.metadata()
                {
                    folders.push((entry.path(), there));
                }
            }
            self.folders.insert(id(&there), at);
        }
    }
}

impl Sources {
    /// Those of `arrived` that are there whole, each file in one of its own, and on their
    /// disk, and an error for each of the others. All of a source stays unless it is given
    /// back here.
    pub(super) fn on_disk(&self, arrived: Vec<Arrived>) -> (Vec<Arrived>, Vec<io::Error>) {
        let mut disk = ToDisk::default();
        let mut failed = Vec::new();
        let mut there = Vec::new();
        for one in arrived {
            let (src, dst) = (&one.src, &one.dst);
            let whole = (self.all_there(src, dst, &mut HashSet::new(), &mut disk))
                .and_then(|()| disk.folder_of(dst).map_err(|e| not_flushed(src, dst, &e)));
            match whole {
                Ok(()) => there.push(one),
                Err(e) => failed.push(e),
            }
        }
        if !there.is_empty()
            && let Err(e) = disk.flush()
        {
            let stays = std::mem::take(&mut there).into_iter();
            failed.extend(stays.map(|one| not_flushed(&one.src, &one.dst, &e)));
        }
        if !there.is_empty() {
            apart::reached("move.arrived");
        }
        (there, failed)
    }

    /// Remove `src`, copied to `dst` on another disk, once it is on that one.
    #[cfg(any(not(target_os = "macos"), test))]
    pub(super) fn remove_moved(
        &self,
        src: &Path,
        dst: &Path,
        skipped: &mut Vec<Skipped>,
    ) -> io::Result<()> {
        let one = Arrived {
            src: src.to_path_buf(),
            dst: dst.to_path_buf(),
            closes: Vec::new(),
        };
        super::flushed::first_of(self.on_disk(vec![one]).1)?;
        self.remove_as_copied(src, dst, skipped)
    }

    /// An error unless all of `src` is at `dst`, which is handed to its `disk`.
    fn all_there(
        &self,
        src: &Path,
        dst: &Path,
        files: &mut HashSet<Id>,
        disk: &mut ToDisk,
    ) -> io::Result<()> {
        let from = fs::symlink_metadata(src).at(src)?;
        if !from.is_dir() {
            self.unchanged(src, dst, &from)?;
        }
        let there = if from.is_symlink() {
            fs::read_link(dst).at(dst)? == fs::read_link(src).at(src)?
        } else if special::what(from.file_type()).is_some() {
            let to = fs::symlink_metadata(dst).at(dst)?;
            to.file_type() == from.file_type() && id(&to) != id(&from)
        } else {
            let to = fs::metadata(dst).map_err(|e| kept(src, dst, &e.to_string()))?;
            if from.is_dir() {
                for entry in fs::read_dir(src).at(src)? {
                    let entry = entry.at(src)?;
                    self.all_there(&entry.path(), &dst.join(entry.file_name()), files, disk)?;
                }
                let there = to.is_dir() && id(&to) != id(&from);
                if there {
                    disk.folder(dst).map_err(|e| not_flushed(src, dst, &e))?;
                }
                there
            } else {
                // Empty ones lose nothing, and macOS gives all on a FAT disk one number.
                let its_own = from.len() == 0 || id(&to) != id(&from) && files.insert(id(&to));
                let there = to.is_file() && to.len() == from.len() && its_own;
                if there {
                    (disk.file(dst, &to)).map_err(|e| not_flushed(src, dst, &e))?;
                }
                there
            }
        };
        if there {
            return Ok(());
        }
        Err(kept(src, dst, "that isn't a whole copy of its own"))
    }

    /// An error unless `src`, now as `there` says, is as it was copied.
    fn unchanged(&self, src: &Path, dst: &Path, there: &Metadata) -> io::Result<()> {
        if self.moved.get(src) == Some(&as_it_is(there)) {
            return Ok(());
        }
        Err(kept(src, dst, "it changed or came since the copy"))
    }

    /// Remove what of `src` is as it was copied. What another program changes or puts there
    /// from then on stays, with the folders it is in. So does what its disk won't remove,
    /// which is noted in `skipped`. What has gone already is no error.
    pub(super) fn remove_as_copied(
        &self,
        src: &Path,
        dst: &Path,
        skipped: &mut Vec<Skipped>,
    ) -> io::Result<()> {
        let Some(there) = unless_gone(fs::symlink_metadata(src)).at(src)? else {
            return Ok(());
        };
        if !there.is_dir() {
            self.unchanged(src, dst, &there)?;
            return removed(fs::remove_file(src), src, skipped).map_err(|e| stays(src, dst, &e));
        }
        if !dst.is_dir() {
            return Err(kept(src, dst, "it came since the copy"));
        }
        let Some(listed) = unless_gone(fs::read_dir(src)).at(src)? else {
            return Ok(());
        };
        let before = skipped.len();
        // Listed first: a removal may upset the rest of the listing.
        for entry in listed.collect::<io::Result<Vec<_>>>().at(src)? {
            self.remove_as_copied(&entry.path(), &dst.join(entry.file_name()), skipped)?;
        }
        if skipped.len() > before {
            return Ok(());
        }
        removed(fs::remove_dir(src), src, skipped).map_err(|e| stays(src, dst, &e))
    }
}

fn unless_gone<T>(done: io::Result<T>) -> io::Result<Option<T>> {
    match done {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        done => done.map(Some),
    }
}

/// What came of removing `src`, that it has gone already being no error. exFAT says so too
/// of one that is there, asked by the name it lists it by rather than the one it was made
/// with: that one is noted in `skipped`.
fn removed(done: io::Result<()>, src: &Path, skipped: &mut Vec<Skipped>) -> io::Result<()> {
    if unless_gone(done)?.is_none() && fs::symlink_metadata(src).is_ok() {
        let (at, because) = (src.to_path_buf(), Why::NotRemoved);
        skipped.push(Skipped { at, because });
    }
    Ok(())
}

fn not_flushed(src: &Path, dst: &Path, e: &io::Error) -> io::Error {
    kept(src, dst, &format!("it can't be flushed to its disk: {e}"))
}

/// Why `src`, which is whole at `dst`, wasn't removed.
fn stays(src: &Path, dst: &Path, e: &io::Error) -> io::Error {
    let (src, dst) = (src.display(), dst.display());
    let why = format!("copied '{src}' to '{dst}', but couldn't remove the original: {e}");
    io::Error::new(e.kind(), why)
}

fn kept(src: &Path, dst: &Path, why: &str) -> io::Error {
    let (src, dst) = (src.display(), dst.display());
    io::Error::other(format!(
        "'{src}' wasn't removed in the move to '{dst}': {why}"
    ))
}
