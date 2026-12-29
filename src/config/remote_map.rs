//! A remote host's path map (#2182): `[remote.hosts.<name>] map = { "<directory
//! there>" = "<the same checkout here>" }`.
//!
//! spyc's search and git tools read this machine's files, so an agent on that
//! host is answered through the map alone: its paths go in as the ones
//! here, and come back as the host's. Paths are compared by their
//! components, and one that climbs with `..` is in no directory of the map.

use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};

/// Directories on a host, each with the one here that holds the same files.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PathMap(Vec<(String, PathBuf)>);

impl PathMap {
    /// The map of `pairs`, each a directory there and the one here.
    pub const fn new(pairs: Vec<(String, PathBuf)>) -> Self {
        Self(pairs)
    }

    /// The map a config file's `map` gives, `~` standing for the home here on
    /// this machine's side alone, and why each pair left out was.
    pub(super) fn read(map: BTreeMap<String, String>) -> (Self, Vec<String>) {
        let (mut pairs, mut unusable) = (Vec::new(), Vec::new());
        for (there, here) in map {
            let local = crate::paths::expand(&here);
            if whole(Path::new(&there)) && whole(&local) {
                pairs.push((there, local));
            } else {
                unusable.push(format!(
                    "{there:?} = {here:?} isn't two directories from `/`, with no `..`"
                ));
            }
        }
        (Self(pairs), unusable)
    }

    pub const fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Each directory there and the one here.
    pub fn pairs(&self) -> &[(String, PathBuf)] {
        &self.0
    }

    /// The directories there.
    pub fn roots(&self) -> impl Iterator<Item = &str> {
        self.0.iter().map(|(there, _)| there.as_str())
    }

    /// The deepest directory of the map that holds `there`, a path on the
    /// host: the one here it is paired with, and the path here.
    pub fn holding(&self, there: &str) -> Option<(&Path, PathBuf)> {
        self.0
            .iter()
            .filter_map(|(root, here)| {
                let rest = under(Path::new(there), Path::new(root))?;
                let depth = Path::new(root).components().count();
                Some((depth, here.as_path(), join(here, &rest)))
            })
            .max_by_key(|(depth, ..)| *depth)
            .map(|(_, root, path)| (root, path))
    }

    /// `there`, a path on the host, as the one here.
    pub fn to_local(&self, there: &str) -> Option<PathBuf> {
        self.holding(there).map(|(_, here)| here)
    }

    /// `here`, a path on this machine, as the host's, through the deepest
    /// directory here that holds it.
    pub fn to_remote(&self, here: &Path) -> Option<String> {
        self.0
            .iter()
            .filter_map(|(root, local)| Some((local, join(Path::new(root), &under(here, local)?))))
            .max_by_key(|(local, _)| local.components().count())
            .map(|(_, there)| there.to_string_lossy().into_owned())
    }
}

/// Whether `path` is absolute and climbs nowhere.
fn whole(path: &Path) -> bool {
    path.is_absolute() && !path.components().any(|c| c == Component::ParentDir)
}

/// What `path` holds below `root`, when it is below it and doesn't climb.
fn under(path: &Path, root: &Path) -> Option<PathBuf> {
    if !whole(path) || !whole(root) {
        return None;
    }
    path.strip_prefix(root).ok().map(Path::to_path_buf)
}

/// `root` and `rest` below it; `root` itself for an empty `rest`.
fn join(root: &Path, rest: &Path) -> PathBuf {
    if rest.as_os_str().is_empty() {
        root.to_path_buf()
    } else {
        root.join(rest)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A path there goes to the same file here through the deepest directory
    /// that holds it, and back again; one outside them all, or one that climbs
    /// out of one, has no file here.
    #[test]
    fn the_map_translates_both_ways_through_the_deepest_directory() {
        let map = PathMap::new(vec![
            ("/home/me/src".into(), "/Users/me/src".into()),
            ("/home/me/src/app".into(), "/Users/me/work/app".into()),
        ]);
        for (there, here) in [
            ("/home/me/src/app/src/a.rs", "/Users/me/work/app/src/a.rs"),
            ("/home/me/src/lib", "/Users/me/src/lib"),
            ("/home/me/src", "/Users/me/src"),
        ] {
            assert_eq!(map.to_local(there), Some(here.into()));
            assert_eq!(map.to_remote(Path::new(here)).as_deref(), Some(there));
        }
        for outside in [
            "/home/me/srcx/a",
            "/home/me/src/../../../etc/passwd",
            "/home/me/src/..",
            "src/app",
            "",
            "/",
        ] {
            assert_eq!(map.to_local(outside), None, "{outside:?}");
        }
        assert_eq!(map.to_remote(Path::new("/Users/me/other")), None);
        assert_eq!(map.to_remote(Path::new("/Users/me/src/../.ssh")), None);
    }
}
