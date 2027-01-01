//! A tree of sizes taken apart into a list and put together again: how one
//! walked on another host comes here (`remote::far_tell`).
//!
//! The list holds only what the tree's rows can show ([`DiskTree::children`]):
//! of each directory its [`SHOWN`] largest entries, and how many more there are.
//! It goes breadth first and ends at a number of parts, so of a tree too large
//! for it the deeper directories stand there with their sums, all of what they
//! hold summed up in one row.
//!
//! What is put together was sent by a host that may lie, so sums that can't be
//! are no tree.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;

use super::{Child, Dir, DiskTree, Leaf, SHOWN, Usage};

/// The deepest directory a list goes into. Laying a tree out goes a call deeper
/// for each level.
const DEEPEST: usize = 128;

/// The most entries a directory is believed to have beyond those listed.
const MOST_MORE: u64 = 1 << 40;

/// One directory or file of a tree, or its root, which is the first of a list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Part {
    /// The place in the list of the directory it is in, an earlier one. The
    /// root's isn't read.
    pub parent: usize,
    pub name: String,
    /// Everything beneath it, its own entry included.
    pub total: Usage,
    pub kind: PartKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PartKind {
    File,
    Dir {
        /// Its own entry.
        own: Usage,
        /// How many entries it has that aren't in the list.
        more: u64,
    },
}

impl DiskTree {
    /// The tree as a list of at most `most` parts and a directory's children, and
    /// whether every directory's largest entries are in it.
    pub fn parts(&self, most: usize) -> (Vec<Part>, bool) {
        let part = |id: usize, parent: usize| {
            let dir: &Dir = &self.dirs[id];
            Part {
                parent,
                name: dir.name.clone(),
                total: dir.total,
                kind: PartKind::Dir {
                    own: dir.own,
                    more: dir.subdirs.len() as u64 + dir.files.files,
                },
            }
        };
        let mut parts = vec![part(0, 0)];
        let mut whole = true;
        let mut to_open = VecDeque::from([(0, 0)]);
        while let Some((id, at)) = to_open.pop_front() {
            if parts.len() >= most || self.dirs[id].depth >= DEEPEST {
                whole &= matches!(parts[at].kind, PartKind::Dir { more: 0, .. });
                continue;
            }
            let mut rest = 0;
            for child in self.children(id) {
                match child {
                    Child::Sub(sub) => {
                        to_open.push_back((sub, parts.len()));
                        parts.push(part(sub, at));
                    }
                    Child::File(leaf) => parts.push(Part {
                        parent: at,
                        name: leaf.name.clone(),
                        total: leaf.usage,
                        kind: PartKind::File,
                    }),
                    Child::More { entries, .. } => rest = entries,
                }
            }
            if let PartKind::Dir { more, .. } = &mut parts[at].kind {
                *more = rest;
            }
        }
        (parts, whole)
    }

    /// The tree `parts` list, its top row named `label`; `None` when they are none
    /// of a tree.
    pub fn of_parts(label: String, unreadable: u64, parts: Vec<Part>) -> Option<Self> {
        let mut dirs: Vec<Dir> = Vec::new();
        // The directory each part is, and what of it isn't in its children.
        let mut ids: Vec<Option<usize>> = Vec::with_capacity(parts.len());
        let mut left: Vec<Usage> = Vec::new();
        let mut label = Some(label);
        for part in parts {
            let parent = match dirs.len() {
                0 => None,
                _ => Some((*ids.get(part.parent)?)?),
            };
            if let Some(id) = parent {
                left[id] = left[id].less(part.total)?;
                if dirs[id].subdirs.len() + dirs[id].largest.len() == SHOWN {
                    return None;
                }
            }
            match (part.kind, parent) {
                (PartKind::File, None) => return None,
                (PartKind::File, Some(id)) => {
                    dirs[id].files.files += 1;
                    dirs[id].largest.push(Leaf {
                        name: part.name,
                        usage: part.total,
                    });
                    ids.push(None);
                }
                (PartKind::Dir { own, more }, parent) => {
                    let depth = parent.map_or(0, |id| dirs[id].depth + 1);
                    if depth > DEEPEST || more > MOST_MORE {
                        return None;
                    }
                    let id = dirs.len();
                    if let Some(parent) = parent {
                        dirs[parent].subdirs.push(id);
                    }
                    let mut dir = Dir::new(label.take().unwrap_or(part.name), parent, depth);
                    dir.own = own;
                    dir.total = part.total;
                    // Those not listed are counted with its files.
                    dir.files.files = more;
                    left.push(part.total.less(own)?);
                    dirs.push(dir);
                    ids.push(Some(id));
                }
            }
        }
        let deepest = dirs.iter().map(|dir| dir.depth).max()?;
        Some(Self {
            root: PathBuf::new(),
            dirs,
            index: HashMap::new(),
            links: HashSet::new(),
            deepest,
            unreadable,
        })
    }

    /// Say that `files` were counted so far, of a tree that is on its way whole.
    pub fn count_so_far(&mut self, files: u64) {
        self.dirs[0].total.files = files;
    }
}

impl Usage {
    /// What is left of it without `part`; `None` if that is more than all of it.
    fn less(self, part: Self) -> Option<Self> {
        Some(Self {
            apparent: self.apparent.checked_sub(part.apparent)?,
            disk: self.disk.checked_sub(part.disk)?,
            files: self.files.checked_sub(part.files)?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Folds, Found, Row, RowKind};
    use super::*;

    fn found(path: &str, is_dir: bool, disk: u64) -> Found {
        Found {
            path: PathBuf::from(path),
            is_dir,
            apparent: disk / 2,
            disk,
            link: None,
        }
    }

    /// `/r` with 30 files, and a chain of directories in it with one file at the
    /// end.
    fn tree() -> DiskTree {
        let mut tree = DiskTree::new("/r".into(), "r".into());
        tree.add(found("/r", true, 8));
        for n in 0..30 {
            tree.add(found(&format!("/r/f{n:02}"), false, 10 + n));
        }
        tree.add(found("/r/a", true, 4));
        tree.add(found("/r/a/b", true, 4));
        tree.add(found("/r/a/b/c", true, 4));
        tree.add(found("/r/a/b/c/big", false, 900));
        tree.add(found("/r/a/b/empty", true, 0));
        tree
    }

    /// The rows with every level open. A directory's id is by the order it was
    /// found in, which isn't the list's.
    fn rows(tree: &DiskTree) -> Vec<Row> {
        let mut folds = Folds::new(1);
        folds.open_all();
        let mut rows = tree.rows(&folds);
        for row in &mut rows {
            row.parent = None;
            if let RowKind::Dir { id, .. } = &mut row.kind {
                *id = 0;
            }
        }
        rows
    }

    #[test]
    fn a_tree_put_together_again_shows_the_same_rows() {
        let was = tree();
        let (parts, whole) = was.parts(1000);
        assert!(whole);
        assert!(parts.len() < 30, "only what shows is listed: {parts:?}");
        let is = DiskTree::of_parts("r".into(), 0, parts).unwrap();
        assert_eq!(rows(&is), rows(&was));
        assert_eq!((is.total(), is.deepest()), (was.total(), was.deepest()));
    }

    /// A tree too large for the list keeps its sums, and says that it is cut.
    #[test]
    fn a_list_that_is_cut_keeps_the_sums() {
        let was = tree();
        let (parts, whole) = was.parts(2);
        assert!(!whole);
        let is = DiskTree::of_parts("r".into(), 0, parts).unwrap();
        assert_eq!(is.total(), was.total());
        let rows = rows(&is);
        let a = rows.iter().position(|row| row.name == "a").unwrap();
        let same = |row: &&Row| row.name == "a";
        assert_eq!(
            rows[a].usage,
            self::rows(&was).iter().find(same).unwrap().usage
        );
        assert_eq!(rows[a + 1].kind, RowKind::More { entries: 1 });
        assert_eq!(rows[a + 1].usage.disk, 908, "all of what `a` holds");
    }

    #[test]
    fn a_very_deep_tree_is_cut_where_it_is_believed_to() {
        let mut deep = DiskTree::new("/r".into(), "r".into());
        let path = "/r".to_string() + &"/d".repeat(DEEPEST * 2);
        deep.add(found(&path, true, 4));
        let (parts, whole) = deep.parts(10_000);
        assert!(!whole);
        let is = DiskTree::of_parts("r".into(), 0, parts).unwrap();
        assert_eq!(is.deepest(), DEEPEST);
        assert_eq!(is.total(), deep.total());
    }

    #[test]
    fn parts_that_lie_are_no_tree() {
        let used = |disk, files| Usage {
            apparent: 0,
            disk,
            files,
        };
        let dir = |parent, disk, files| Part {
            parent,
            name: "d".into(),
            total: used(disk, files),
            kind: PartKind::Dir {
                own: used(1, 0),
                more: 0,
            },
        };
        let file = |parent, disk| Part {
            parent,
            name: "f".into(),
            total: used(disk, 1),
            kind: PartKind::File,
        };
        let of = |parts: Vec<Part>| DiskTree::of_parts("r".into(), 0, parts).is_some();
        assert!(of(vec![dir(0, 10, 1), file(0, 9)]), "premise");
        let mut endless = dir(0, 10, 1);
        endless.kind = PartKind::Dir {
            own: used(1, 0),
            more: u64::MAX,
        };
        let mut chain = vec![dir(0, 10_000, 0)];
        chain.extend((0..=DEEPEST).map(|n| dir(n, 9_000 - n as u64, 0)));
        let mut wide = vec![dir(0, 1000, 100)];
        wide.extend((0..=SHOWN).map(|_| file(0, 1)));
        for lie in [
            vec![],
            vec![file(0, 1)],
            vec![dir(0, 10, 1), file(0, 10)],
            vec![dir(0, 10, 0), file(0, 1)],
            vec![dir(0, 10, 2), file(0, 5), file(0, 5)],
            vec![dir(0, 10, 1), file(1, 1)],
            vec![dir(0, 10, 2), file(0, 1), file(1, 1)],
            vec![dir(0, 10, 0), dir(1, 1, 0)],
            vec![dir(0, 0, 0)],
            vec![
                dir(0, u64::MAX, 2),
                file(0, u64::MAX - 1),
                file(0, u64::MAX - 1),
            ],
            vec![endless],
            chain,
            wide,
        ] {
            assert!(!of(lie.clone()), "{lie:?}");
        }
    }
}
