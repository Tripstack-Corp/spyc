//! What spyc has put in an archive's staging tree as it reads the archive again
//! after a write: each file, with its size and time as spyc left it. A file
//! with others since was saved by another program (#2562). A compressed tar's
//! read puts every member there, which takes seconds for a large one; any
//! other's puts back only the copies the write carried, so there a file spyc
//! didn't put is another program's too.
//!
//! Until the loop has the mount, no journal has such a save and no list of
//! unwritten changes. So the files are listed beside the tree as they are put
//! there ([`READING`]), and the sweep of the next spyc to start keeps what a
//! killed one's tree has besides them ([`super::held::keep_saved`]).

use std::collections::HashMap;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use super::kept::beside;
use crate::archive::journal::StagedStat;
use crate::state::private;

/// What a staging tree's name is followed by in the list of its files, while
/// its archive is read again.
pub(super) const READING: &str = ".reading";

/// Files spyc put in a staging tree, by their path in it.
pub(in crate::app) type Extracted = HashMap<PathBuf, StagedStat>;

/// The staging tree of an archive being read again.
#[derive(Debug)]
pub(super) struct Tree {
    pub root: PathBuf,
    /// The archive's path.
    pub archive: PathBuf,
    /// Whether the read extracts every member.
    streamed: bool,
    files: Extracted,
    /// Its list, unless that can't be written: only a killed spyc's saves are
    /// lost without it.
    list: Option<std::fs::File>,
}

/// The first line of the list.
#[derive(serde::Serialize, serde::Deserialize)]
struct Head {
    archive: PathBuf,
    streamed: bool,
}

/// A line of the list: a file.
#[derive(serde::Serialize, serde::Deserialize)]
struct Line {
    rel: PathBuf,
    size: u64,
    mtime: SystemTime,
}

impl Tree {
    /// The tree at `root`, empty, and its list.
    pub fn start(root: PathBuf, archive: PathBuf, streamed: bool) -> Self {
        let list = private::open_file(&beside(&root, READING), rustix::fs::OFlags::TRUNC);
        let mut tree = Self {
            root,
            archive: archive.clone(),
            streamed,
            files: Extracted::new(),
            list: list.ok(),
        };
        tree.add_line(&Head { archive, streamed });
        tree
    }

    /// The tree the list at `list` is of, left by a spyc that has gone. A line
    /// it was killed in the middle of is of a file it hadn't finished with.
    pub fn left(root: PathBuf, list: &Path) -> Option<Self> {
        let text = private::read(list).ok()?;
        let mut lines = text.split(|b| *b == b'\n');
        let head: Head = serde_json::from_slice(lines.next()?).ok()?;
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
        Some(Self {
            root,
            archive: head.archive,
            streamed: head.streamed,
            files,
            list: None,
        })
    }

    /// spyc put the file `rel` in the tree, and left it as `stat` has it.
    pub fn put(&mut self, rel: &Path, stat: StagedStat) {
        self.add_line(&Line {
            rel: rel.to_path_buf(),
            size: stat.size,
            mtime: stat.mtime,
        });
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

    /// The files another program has saved in it.
    pub fn saved(&self) -> Vec<PathBuf> {
        let since = |(rel, put): &(&PathBuf, &StagedStat)| saved_since(&self.root.join(rel), put);
        let mut saved: Vec<PathBuf> = (self.files.iter().filter(since))
            .map(|(rel, _)| rel.clone())
            .collect();
        if !self.streamed {
            let there = files_under(&self.root).into_iter();
            // A link put back isn't recorded.
            let file =
                |rel: &PathBuf| private::look(&self.root.join(rel)).is_ok_and(|at| at.is_file());
            saved.extend(there.filter(|rel| !self.files.contains_key(rel) && file(rel)));
        }
        saved.sort();
        saved
    }

    /// The loop has the mount, or what was saved in the tree is held aside.
    pub fn unlist(&self) {
        let _ = private::remove(&beside(&self.root, READING));
    }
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

    /// A tree with a file as spyc put it, one saved since at the same length,
    /// and one it hasn't put there; as its list, cut short in a line, gives it.
    fn left(streamed: bool) -> Vec<PathBuf> {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("1-tree");
        std::fs::create_dir(&root).unwrap();
        let (then, now) = (SystemTime::UNIX_EPOCH, SystemTime::now());
        let mut tree = Tree::start(root.clone(), "/p/pkg.tar.gz".into(), streamed);
        for rel in ["own.txt", "saved.txt"] {
            tree.put(Path::new(rel), save(&root, rel, "put\n", then));
        }
        save(&root, "saved.txt", "new\n", now);
        save(&root, "half", "of its", now);
        let live = tree.saved();
        let list = beside(&root, READING);
        let mut cut = std::fs::read(&list).unwrap();
        cut.extend_from_slice(b"{\"rel\":\"half\",\"si");
        std::fs::write(&list, cut).unwrap();
        let tree = Tree::left(root, &list).unwrap();
        assert_eq!(tree.archive, Path::new("/p/pkg.tar.gz"));
        assert_eq!(tree.saved(), live, "the list says other than the spyc");
        live
    }

    /// `half` is the member the read was in the middle of.
    #[test]
    fn what_a_read_of_every_member_was_writing_isnt_a_save() {
        assert_eq!(left(true), [Path::new("saved.txt")]);
    }

    #[test]
    fn a_file_that_a_read_of_no_member_finds_is_a_save() {
        assert_eq!(left(false), [Path::new("half"), Path::new("saved.txt")]);
    }
}
