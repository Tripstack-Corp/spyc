//! The staging tree of an archive that is read again after a write. While it is
//! read spyc puts nothing in the tree: a compressed tar's members are extracted
//! beside it, and take its place once what another program saved there is held
//! ([`super::held::ReadBack::fill`]). So until then each file in the tree is a
//! save, and afterwards one that isn't as spyc left it, by its size and time
//! (#2562).
//!
//! Until the loop has the mount, no journal has such a save and no list of
//! unwritten changes. So the files spyc puts in the tree are listed beside it
//! before they are there ([`READING`]), and the sweep of the next spyc to start
//! keeps what a killed one's tree has besides them ([`super::held::keep_saved`]).

use std::collections::HashMap;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use super::kept::beside;
use crate::archive::journal::StagedStat;
use crate::archive::mount::ArchiveMount;
use crate::state::private;

/// What a staging tree's name is followed by in the list of its files, while
/// its archive is read again.
pub(super) const READING: &str = ".reading";

/// Files spyc put in a staging tree, by their path in it.
pub(in crate::app) type Extracted = HashMap<PathBuf, StagedStat>;

/// The staging tree of an archive being read again, or of one that spyc moved or
/// removed.
#[derive(Debug)]
pub struct Tree {
    pub root: PathBuf,
    /// The archive's path.
    pub archive: PathBuf,
    files: Extracted,
    /// Its list, unless that can't be written: only a killed spyc's saves are
    /// lost without it.
    list: Option<std::fs::File>,
}

/// The first line of the list.
#[derive(serde::Serialize, serde::Deserialize)]
struct Head {
    archive: PathBuf,
}

/// A line of the list: a file.
#[derive(serde::Serialize, serde::Deserialize)]
struct Line {
    rel: PathBuf,
    size: u64,
    mtime: SystemTime,
}

impl Line {
    fn of(rel: &Path, stat: &StagedStat) -> Self {
        Self {
            rel: rel.to_path_buf(),
            size: stat.size,
            mtime: stat.mtime,
        }
    }
}

impl Tree {
    /// The tree at `root`, empty, and its list.
    pub fn start(root: PathBuf, archive: PathBuf) -> Self {
        let list = private::open_file(&beside(&root, READING), rustix::fs::OFlags::TRUNC);
        let mut tree = Self {
            root,
            archive: archive.clone(),
            files: Extracted::new(),
            list: list.ok(),
        };
        tree.add_line(&Head { archive });
        tree
    }

    /// The tree the list at `list` is of, left by a spyc that has gone. A line
    /// that can't be read, as one it was killed in the middle of, names no file,
    /// and what no line names is a save.
    pub fn left(root: PathBuf, list: &Path) -> Self {
        let text = private::read(list).unwrap_or_default();
        let mut lines = text.split(|b| *b == b'\n');
        let head = lines.next().unwrap_or_default();
        let archive = serde_json::from_slice(head)
            .map_or_else(|_| PathBuf::from("an archive"), |Head { archive }| archive);
        let files = lines
            .filter_map(|line| serde_json::from_slice::<Line>(line).ok())
            .map(|Line { rel, size, mtime }| {
                let is_dir = false;
                (
                    rel,
                    StagedStat {
                        size,
                        mtime,
                        is_dir,
                    },
                )
            })
            .collect();
        Self {
            root,
            archive,
            files,
            list: None,
        }
    }

    /// The tree of `mount`, which has no changes, as its archive is taken away.
    pub(super) fn of_taken(mount: &ArchiveMount) -> Self {
        let members = mount.staged.iter().filter_map(|(inner, stat)| {
            let entry = mount.index.get(inner)?;
            Some((entry.staging_rel(), *stat))
        });
        let given = mount.given.iter();
        let given = given.filter_map(|(rel, given)| Some((rel.clone(), given.taken?)));
        Self {
            root: mount.staging_root.clone(),
            archive: mount.archive().to_path_buf(),
            files: given.chain(members).collect(),
            list: None,
        }
    }

    /// Remove it (BLOCKING), unless it has a file that isn't as spyc put it there: that
    /// may be somebody's only copy.
    pub fn remove_unless_saved_in(&self) {
        if self.saved().is_empty() {
            let _ = private::remove_tree(&self.root);
        }
    }

    /// spyc puts the file `rel` in the tree, as `stat` has it.
    pub fn put(&mut self, rel: &Path, stat: StagedStat) {
        self.add_line(&Line::of(rel, &stat));
        self.files.insert(rel.to_path_buf(), stat);
    }

    fn add_line(&mut self, line: &impl serde::Serialize) {
        if let Some(list) = &mut self.list
            && let Ok(mut line) = serde_json::to_vec(line)
        {
            line.push(b'\n');
            let _ = list.write_all(&line);
        }
    }

    /// Its files as spyc put them there.
    pub const fn files(&self) -> &Extracted {
        &self.files
    }

    /// The files another program has saved in it.
    pub fn saved(&self) -> Vec<PathBuf> {
        self.saved_in(&self.root)
    }

    /// The same with the tree moved to `at`. A link spyc put there isn't
    /// recorded, and none is a save.
    pub fn saved_in(&self, at: &Path) -> Vec<PathBuf> {
        let mut found = files_under(at);
        found.retain(|rel| match self.files.get(rel) {
            Some(put) => saved_since(&at.join(rel), put),
            None => private::look(&at.join(rel)).is_ok_and(|at| at.is_file()),
        });
        found
    }

    /// The loop has the mount, or what was saved in the tree is held aside.
    pub fn unlist(&self) {
        unlist(&self.root);
    }
}

/// List the `files` of the staging tree at `root`, or about to be there, before
/// spyc looks for saves in it a last time: the next start finds those of a
/// spyc killed meanwhile by it, as with a [`Tree`]'s own list (#2590).
pub(super) fn list_files(root: &Path, archive: &Path, files: &Extracted) {
    let archive = archive.to_path_buf();
    let mut text = serde_json::to_vec(&Head { archive }).unwrap_or_default();
    for (rel, stat) in files {
        text.push(b'\n');
        let _ = serde_json::to_writer(&mut text, &Line::of(rel, stat));
    }
    let _ = private::write(&beside(root, READING), &text);
}

/// The tree at `root` has nothing left to find.
pub(super) fn unlist(root: &Path) {
    let _ = private::remove(&beside(root, READING));
}

/// Whether the file `at` isn't as spyc `put` it there.
pub(super) fn saved_since(at: &Path, put: &StagedStat) -> bool {
    private::look(at)
        .is_ok_and(|now| now.is_file() && (now.len(), now.modified()) != (put.size, put.mtime))
}

/// Every file under `root`, by its path there.
pub(super) fn files_under(root: &Path) -> Vec<PathBuf> {
    let (mut found, mut dirs) = (Vec::new(), vec![root.to_path_buf()]);
    while let Some(dir) = dirs.pop() {
        for entry in private::list(&dir).unwrap_or_default() {
            if entry.is_dir() {
                dirs.push(entry.path);
            } else if let Ok(rel) = entry.path.strip_prefix(root) {
                found.push(rel.to_path_buf());
            }
        }
    }
    found.sort();
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `rel` in `tree`, holding `text` and saved at `mtime`.
    fn save(tree: &Path, rel: &str, text: &str, mtime: SystemTime) -> StagedStat {
        let at = tree.join(rel);
        std::fs::write(&at, text).unwrap();
        let file = std::fs::File::options().write(true).open(&at).unwrap();
        file.set_modified(mtime).unwrap();
        StagedStat {
            size: text.len() as u64,
            mtime,
            is_dir: false,
        }
    }

    /// A file as spyc put it, one saved since at the same length, and one spyc
    /// hasn't put there; as the tree has it, and as its list, cut short in a
    /// line, gives it.
    #[test]
    fn a_file_spyc_didnt_leave_so_is_a_save_by_the_tree_and_by_its_list() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("1-tree");
        std::fs::create_dir(&root).unwrap();
        let (then, now) = (SystemTime::UNIX_EPOCH, SystemTime::now());
        let mut tree = Tree::start(root.clone(), "/p/pkg.tar.gz".into());
        for rel in ["own.txt", "saved.txt"] {
            tree.put(Path::new(rel), save(&root, rel, "put\n", then));
        }
        save(&root, "saved.txt", "new\n", now);
        save(&root, "early.txt", "not put yet\n", now);
        let saves = [Path::new("early.txt"), Path::new("saved.txt")];
        assert_eq!(tree.saved(), saves);
        let list = beside(&root, READING);
        let mut cut = std::fs::read(&list).unwrap();
        cut.extend_from_slice(b"{\"rel\":\"early.txt\",\"si");
        std::fs::write(&list, cut).unwrap();
        let tree = Tree::left(root.clone(), &list);
        assert_eq!(tree.archive, Path::new("/p/pkg.tar.gz"));
        assert_eq!(tree.saved(), saves, "its list says otherwise");
        // Nothing says what is spyc's own.
        std::fs::write(&list, "{\"arch").unwrap();
        let all = ["early.txt", "own.txt", "saved.txt"].map(Path::new);
        assert_eq!(Tree::left(root, &list).saved(), all, "a save is lost");
    }
}
