//! Picks, the per-directory multi-select, kept by path so a re-read listing
//! doesn't lose them.

use std::collections::HashSet;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::Arc;

#[cfg(test)]
thread_local! {
    static WALKS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// How many times `step` goes through a set of picks on this thread.
#[cfg(test)]
pub fn walks_of(step: impl FnOnce()) -> usize {
    let before = WALKS.get();
    step();
    WALKS.get() - before
}

/// Per-directory multi-select. Path-keyed so it is resilient to the listing
/// being re-read (new/removed entries do not desynchronize the selection).
///
/// A clone shares the set until either changes, so a save takes 100,000 picks
/// to its worker for nothing.
#[derive(Debug, Default, Clone)]
pub struct Picks {
    set: Arc<HashSet<PathBuf>>,
    /// Each pick's hash, summed: a set has no order.
    sum: u64,
    changes: u64,
}

fn hash_of(path: &Path) -> u64 {
    let mut hasher = DefaultHasher::new();
    path.hash(&mut hasher);
    hasher.finish()
}

impl Picks {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn clear(&mut self) {
        *self = Self {
            changes: self.changes + 1,
            ..Self::default()
        };
    }

    pub fn toggle(&mut self, path: &Path) {
        if self.contains(path) {
            self.remove(path);
        } else {
            self.insert(path);
        }
    }

    pub fn insert(&mut self, path: &Path) {
        if !self.set.contains(path) {
            Arc::make_mut(&mut self.set).insert(path.to_path_buf());
            self.sum = self.sum.wrapping_add(hash_of(path));
            self.changes += 1;
        }
    }

    /// What differs once the picks do, kept as they change: the loop asks on
    /// every pass.
    pub fn fingerprint(&self) -> (usize, u64) {
        (self.set.len(), self.sum)
    }

    /// The picks in order, as a save keeps them.
    pub fn sorted(&self) -> Vec<PathBuf> {
        let mut picks: Vec<_> = self.iter().cloned().collect();
        picks.sort();
        picks
    }

    pub fn remove(&mut self, path: &Path) {
        if self.set.contains(path) {
            Arc::make_mut(&mut self.set).remove(path);
            self.sum = self.sum.wrapping_sub(hash_of(path));
            self.changes += 1;
        }
    }

    /// Another number once anything was picked or unpicked, or the picks were
    /// cleared, as on leaving the folder.
    pub const fn changes(&self) -> u64 {
        self.changes
    }

    pub fn contains(&self, path: &Path) -> bool {
        self.set.contains(path)
    }

    pub fn is_empty(&self) -> bool {
        self.set.is_empty()
    }

    pub fn len(&self) -> usize {
        self.set.len()
    }

    pub fn iter(&self) -> impl Iterator<Item = &PathBuf> {
        #[cfg(test)]
        WALKS.set(WALKS.get() + 1);
        self.set.iter()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn new_is_empty() {
        let p = Picks::new();
        assert!(p.is_empty());
        assert_eq!(p.len(), 0);
    }

    #[test]
    fn toggle_adds_and_removes() {
        let mut p = Picks::new();
        let path = Path::new("/tmp/a.txt");
        p.toggle(path);
        assert!(p.contains(path));
        assert_eq!(p.len(), 1);
        p.toggle(path);
        assert!(!p.contains(path));
        assert!(p.is_empty());
    }

    #[test]
    fn insert_is_idempotent() {
        let mut p = Picks::new();
        let path = Path::new("/tmp/b.txt");
        p.insert(path);
        p.insert(path);
        assert_eq!(p.len(), 1);
    }

    /// However the same picks came about, and only for the same ones.
    #[test]
    fn the_fingerprint_is_the_picks_own() {
        let of = |paths: &[&str]| {
            let mut p = Picks::new();
            for path in paths {
                p.insert(Path::new(path));
            }
            p
        };
        let two = of(&["/a", "/b"]).fingerprint();
        assert_eq!(of(&["/b", "/a", "/b"]).fingerprint(), two);
        assert_ne!(of(&["/a", "/c"]).fingerprint(), two);
        let mut p = of(&["/a", "/c"]);
        let shared = p.clone();
        p.toggle(Path::new("/c"));
        p.toggle(Path::new("/b"));
        assert_eq!(p.fingerprint(), two);
        assert_eq!(shared.sorted(), ["/a", "/c"].map(PathBuf::from));
        p.clear();
        assert_eq!(p.fingerprint(), Picks::new().fingerprint());
    }

    #[test]
    fn clear_empties_all() {
        let mut p = Picks::new();
        p.insert(Path::new("/a"));
        p.insert(Path::new("/b"));
        p.insert(Path::new("/c"));
        assert_eq!(p.len(), 3);
        p.clear();
        assert!(p.is_empty());
    }

    #[test]
    fn contains_is_path_exact() {
        let mut p = Picks::new();
        p.insert(Path::new("/tmp/foo"));
        assert!(p.contains(Path::new("/tmp/foo")));
        assert!(!p.contains(Path::new("/tmp/bar")));
        assert!(!p.contains(Path::new("/tmp/foo.txt")));
    }
}
