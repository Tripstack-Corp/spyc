//! What a copy out of an archive takes, and what of it can't come, named.
//!
//! That is a member, or a folder with everything the mount lists in it, the pending
//! changes and all. Pure: [`super::read::take_out`] makes the files.

use std::path::PathBuf;

use super::index::{ArchiveEntryKind, IndexEntry};
use super::mount::ArchiveMount;

/// One thing to make.
#[derive(Debug)]
pub struct Piece {
    /// Its path in the archive, as the mount lists it.
    pub at: String,
    pub what: What,
}

#[derive(Debug)]
pub enum What {
    Folder,
    /// A member the archive has. The user's own text is in its extracted copy when
    /// it is `changed`, and nowhere else.
    Stored {
        entry: IndexEntry,
        changed: bool,
    },
    /// A file brought in, at this path in the staging tree.
    BroughtIn(PathBuf),
}

/// A file that doesn't come out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Left {
    pub at: String,
    pub why: String,
}

impl Left {
    pub fn new(at: impl Into<String>, why: impl Into<String>) -> Self {
        let (at, why) = (at.into(), why.into());
        Self { at, why }
    }
}

/// What copying one row takes.
#[derive(Debug, Default)]
pub struct Taking {
    pub pieces: Vec<Piece>,
    pub left: Vec<Left>,
    /// Why there may be more in the folder than spyc knows of.
    pub unsure: Option<&'static str>,
}

impl Taking {
    /// How many files and links the row has, those that can't come among them.
    pub fn files(&self) -> usize {
        let files = self.pieces.iter().filter(|p| !p.is_folder());
        files.count() + self.left.len()
    }
}

impl Piece {
    pub const fn is_folder(&self) -> bool {
        match &self.what {
            What::Folder => true,
            What::Stored { entry, .. } => matches!(entry.kind, ArchiveEntryKind::Dir),
            What::BroughtIn(_) => false,
        }
    }
}

/// Whether `at` is `folder` or in it.
pub fn is_in(at: &str, folder: &str) -> bool {
    at.strip_prefix(folder)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

/// What `mount` lists at `shown` and, for a folder, in it.
pub fn taking(mount: &ArchiveMount, shown: &str) -> Taking {
    let (index, journal) = (&mount.index, &mount.journal);
    let within = |at: &str| is_in(at, shown);
    let mut taking = Taking::default();
    // As `listing_for`: a rename may list a member anywhere.
    let (own, below) = if journal.has_renames() {
        (None, &index.entries[..])
    } else {
        (index.get(shown), index.subtree(shown))
    };
    for entry in own.into_iter().chain(below) {
        if journal.is_deleted(&entry.inner) {
            continue;
        }
        let at = journal.effective(&entry.inner);
        if within(&at) {
            let changed = journal.is_replaced(&entry.inner);
            let entry = entry.clone();
            let what = What::Stored { entry, changed };
            taking.pieces.push(Piece { at, what });
        }
    }
    let is_folder = (taking.pieces.iter()).any(|p| p.at == shown && p.is_folder());
    for added in journal.additions() {
        let at = journal.effective(added);
        let parent = at.rsplit_once('/').map_or("", |(parent, _)| parent);
        // One in a folder removed since isn't listed.
        let listed = || (taking.pieces.iter()).any(|p| p.at == parent && p.is_folder());
        if at == shown || (within(&at) && listed()) {
            let what = What::BroughtIn(mount.place_of(added));
            taking.pieces.push(Piece { at, what });
        }
    }
    if is_folder {
        for unlisted in &index.unlisted {
            let folder = unlisted.folder();
            if !journal.is_deleted(&folder) && within(&journal.effective(&folder)) {
                taking.left.push(Left::new(&unlisted.name, unlisted.why));
            }
        }
        taking.unsure = if index.truncated {
            Some("the archive has more members than spyc lists ([archive] max_entries)")
        } else if index.damaged {
            Some("the archive is damaged, and entries after the damage aren't listed")
        } else {
            None
        };
    }
    if taking.pieces.is_empty() {
        taking.left.push(Left::new(shown, "not in the archive"));
    }
    taking
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::archive::index::{Draft, IndexBuilder, Locator};
    use crate::archive::journal::StagedStats;
    use crate::archive::{ArchiveFormat, Capability, Journal};

    fn mount_of(names: &[&str]) -> ArchiveMount {
        let mut b = IndexBuilder::new(100);
        for name in names {
            let draft = Draft::file(1, Locator::Zip { index: 0 });
            let draft = if name.ends_with('/') {
                Draft::dir(Locator::Zip { index: 0 })
            } else {
                draft
            };
            b.push(name, draft);
        }
        let (index, _) = b.finish(PathBuf::from("/src/pkg.zip"), ArchiveFormat::Zip, 10);
        ArchiveMount {
            index,
            journal: Journal::default(),
            staged: StagedStats::default(),
            capability: Capability::ReadWrite,
            warnings: Vec::new(),
            staging_root: PathBuf::from("/staging"),
            last_used: 0,
            depth: 0,
            editing: Vec::new(),
            given: crate::archive::mount::GivenOut::new(),
        }
    }

    fn names(taking: &Taking) -> Vec<&str> {
        let mut names: Vec<&str> = taking.pieces.iter().map(|p| p.at.as_str()).collect();
        names.sort_unstable();
        names
    }

    fn left(taking: &Taking) -> Vec<&str> {
        taking.left.iter().map(|l| l.at.as_str()).collect()
    }

    #[test]
    fn a_folder_takes_its_own_and_nothing_beside_it() {
        let mount = mount_of(&["in/a", "in/deep/b", "in.txt", "inside/c", "z/in/d"]);
        assert_eq!(
            names(&taking(&mount, "in")),
            ["in", "in/a", "in/deep", "in/deep/b"]
        );
        assert_eq!(names(&taking(&mount, "in/a")), ["in/a"]);
        let none = taking(&mount, "gone");
        assert_eq!((names(&none), left(&none)), (vec![], vec!["gone"]));
    }

    #[test]
    fn it_takes_what_the_changes_make_of_it() {
        let mut mount = mount_of(&["in/a", "in/deep/b", "in/deep/c", "other/d"]);
        mount.journal.rename("other/d", "in/d");
        mount.journal.rename("in/deep", "in/low");
        mount.journal.delete("in/deep/c");
        mount.journal.add("in/new");
        assert_eq!(
            names(&taking(&mount, "in")),
            ["in", "in/a", "in/d", "in/low", "in/low/b", "in/new"]
        );
        mount.journal.delete("in/deep");
        mount.journal.rename("in", "out");
        assert_eq!(
            names(&taking(&mount, "out")),
            ["out", "out/a", "out/d", "out/new"]
        );
    }

    #[test]
    fn it_names_the_members_the_index_left_out() {
        let names = [
            "in/a",
            "in/../../b",
            "/in/deep/../../../c",
            "../d",
            "e/../f",
        ];
        let mut mount = mount_of(&names);
        assert_eq!(
            left(&taking(&mount, "in")),
            ["in/../../b", "/in/deep/../../../c"]
        );
        mount.journal.rename("in", "out");
        assert_eq!(left(&taking(&mount, "out")).len(), 2);
        assert_eq!(left(&taking(&mount, "out/a")), Vec::<&str>::new());
    }
}
