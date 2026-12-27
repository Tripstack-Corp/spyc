//! Paths in a mount's staging tree that another program may know a member by.
//!
//! A copy belongs to the member it was given out for, never to that member's
//! name or place, which another can have since: a save at its path is a change
//! to the member while there is one, and a file to add once it has gone.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use unicode_normalization::UnicodeNormalization as _;

use super::index::{inner_of_staged, staging_rel_for};
use super::journal::StagedStat;

/// Paths under a staging root that another program may know a member by, though
/// no record in `ArchiveMount::staged` is of the file there: a save at one is
/// the member's (`app::archive`'s `given`).
pub type GivenOut = BTreeMap<PathBuf, Given>;

/// One of [`GivenOut`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Given {
    pub owner: Owner,
    /// The file there when it was last taken as the member's.
    pub taken: Option<StagedStat>,
}

impl Given {
    pub const fn of(inner: String) -> Self {
        Self {
            owner: Owner::Here(inner),
            taken: None,
        }
    }
}

/// The member a path was given out for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Owner {
    /// The one at this path in the archive, or brought in under it.
    Here(String),
    /// One that was removed. Another may have its last `name` by now, and so may
    /// another that went: the `id` is its own.
    Gone { name: String, id: u64 },
}

impl Owner {
    /// The member last called `name` has just gone.
    pub fn gone(name: String) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        Self::Gone { name, id }
    }

    pub fn name(&self) -> &str {
        match self {
            Self::Here(name) | Self::Gone { name, .. } => name,
        }
    }

    pub const fn is_gone(&self) -> bool {
        matches!(self, Self::Gone { .. })
    }
}

/// The places in a staging tree that files hold, by their [`folded`] path: some
/// disks have one file for both spellings.
#[derive(Debug, Default)]
pub struct Places {
    /// Each such path, and the one member that may be there; `None` for no one.
    files: HashMap<String, Option<String>>,
    /// The folders they are in.
    folders: HashSet<String>,
}

impl Places {
    pub fn of(given: &GivenOut) -> Self {
        let mut places = Self::default();
        for (rel, Given { owner, .. }) in given {
            places.hold(rel, (!owner.is_gone()).then(|| owner.name()));
        }
        places
    }

    /// The file at `rel` is `owner`'s, or no one's to use.
    pub fn hold(&mut self, rel: &Path, owner: Option<&str>) {
        self.files
            .entry(folded(rel))
            .and_modify(|had| *had = had.take().filter(|had| Some(&**had) == owner))
            .or_insert_with(|| owner.map(str::to_string));
        self.hold_folders(rel.ancestors().skip(1));
    }

    /// The path given out at `rel` is only for a file of that name again.
    pub fn hold_for_its_name(&mut self, rel: &Path) {
        self.hold(rel, inner_of_staged(rel).to_str());
    }

    pub fn hold_folder(&mut self, inner: &str) {
        self.hold_folders(Path::new(inner).ancestors());
    }

    /// Hold each of `folders`, from the innermost: above one held, all are.
    fn hold_folders<'a>(&mut self, folders: impl Iterator<Item = &'a Path>) {
        for at in folders.map(folded).take_while(|at| !at.is_empty()) {
            if !self.folders.insert(at) {
                break;
            }
        }
    }

    /// Where the bytes of `inner`, a file being brought in, go under the staging
    /// root: a place no disk takes for another's. It is held from then on.
    pub fn place(&mut self, inner: &str) -> PathBuf {
        let mut rank = 0;
        let mut rel = staging_rel_for(inner, rank);
        while !self.have_room(&rel, inner) {
            rank += 1;
            rel = staging_rel_for(inner, rank);
        }
        self.hold(&rel, Some(inner));
        rel
    }

    /// Whether the file `inner` can be extracted to `rel`: no program knows
    /// another member by that path, by one above it or by one below.
    pub fn have_room(&self, rel: &Path, inner: &str) -> bool {
        let at = folded(rel);
        let its = |owner: &Option<String>| owner.as_deref() == Some(inner);
        (self.files.is_empty() && self.folders.is_empty())
            || self.files.get(&at).is_none_or(its)
                && !self.folders.contains(&at)
                && !(rel.ancestors().skip(1)).any(|above| self.files.contains_key(&folded(above)))
    }
}

/// [`fold`] of a path.
pub fn folded(path: &Path) -> String {
    fold(&path.to_string_lossy())
}

/// `name` as a disk compares it that ignores case and how an accent is composed,
/// as most Macs' do.
///
/// Two names some disk takes for one come out the same; so do a
/// few that no disk does (`ß` and `ss`), which only costs a place apart.
pub fn fold(name: &str) -> String {
    if name.is_ascii() {
        return name.to_ascii_lowercase();
    }
    // Each character by itself: a final sigma is lower-cased by its neighbours.
    let one_case = (name.nfd())
        .flat_map(char::to_uppercase)
        .flat_map(char::to_lowercase);
    one_case.nfd().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_place_given_out_is_its_own_members_only() {
        let mut given = GivenOut::new();
        given.insert("a.txt".into(), Given::of("a.txt".into()));
        given.insert("b.txt".into(), Given::of("old.txt".into()));
        let owner = Owner::gone("c.txt".into());
        given.insert("d/c.txt".into(), Given { owner, taken: None });
        // One file on a disk that ignores case.
        given.insert("E.txt".into(), Given::of("E.txt".into()));
        given.insert("e.txt".into(), Given::of("e.txt".into()));
        let places = Places::of(&given);
        let room = |rel: &str, inner: &str| places.have_room(Path::new(rel), inner);
        for (rel, inner, has) in [
            ("a.txt", "a.txt", true),
            ("A.txt", "A.txt", false),
            ("b.txt", "b.txt", false),
            ("b.txt", "old.txt", true),
            ("d/c.txt", "d/c.txt", false),
            ("d/other.txt", "d/other.txt", true),
            ("e.txt", "e.txt", false),
            // A file where another's folder is, and one in a folder where
            // another's file is.
            ("d", "d", false),
            ("a.txt/in.txt", "a.txt/in.txt", false),
        ] {
            assert_eq!(room(rel, inner), has, "{inner} at {rel}");
        }
        assert!(Places::default().have_room(Path::new("a.txt"), "a.txt"));
    }

    /// What APFS takes for one name, and what it doesn't.
    #[test]
    fn a_name_folds_as_a_disk_that_ignores_case_and_accents_composition_has_it() {
        for (one, other) in [
            ("K.txt", "k.txt"),
            ("caf\u{e9}", "cafe\u{301}"),
            ("CAF\u{c9}", "cafe\u{301}"),
            // Two marks on one letter, in either order.
            ("a\u{323}\u{302}", "a\u{302}\u{323}"),
            // The Kelvin sign, a long s and a final sigma.
            ("\u{212a}", "k"),
            ("\u{17f}", "s"),
            ("\u{39f}\u{3a3}", "\u{3bf}\u{3c2}"),
            ("stra\u{df}e", "STRASSE"),
        ] {
            assert_eq!(folded(Path::new(one)), folded(Path::new(other)), "{one}");
        }
        for (one, other) in [("cafe", "caf\u{e9}"), ("a.txt", "b.txt"), ("a/b", "ab")] {
            assert_ne!(folded(Path::new(one)), folded(Path::new(other)), "{one}");
        }
    }
}
