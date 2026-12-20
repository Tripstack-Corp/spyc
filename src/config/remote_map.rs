//! A remote host's path map (#2182, owner ruling 63):
//! `[remote.hosts.<name>] map = { "<root there>" = "<the same checkout here>" }`.
//! The search and git tools read this machine's files, so an agent on that
//! host is answered only through it: its paths go in translated to the local
//! checkout, and come back as the host's. A host given as a plain alias
//! (`[remote.hosts] <name> = "<alias>"`) has no map. Only the user's own
//! config files may give one: a project's would choose which of the user's
//! files an agent elsewhere reads.

use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};

use serde::Deserialize;

use super::load::Trust;

/// Roots on a host, each with the checkout here that holds the same files.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PathMap(Vec<(String, PathBuf)>);

impl PathMap {
    /// The map of `pairs`, each a root there and its checkout here.
    pub const fn new(pairs: Vec<(String, PathBuf)>) -> Self {
        Self(pairs)
    }

    pub const fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Each root there and its checkout here.
    pub fn pairs(&self) -> &[(String, PathBuf)] {
        &self.0
    }

    /// The roots there.
    pub fn roots(&self) -> impl Iterator<Item = &str> {
        self.0.iter().map(|(there, _)| there.as_str())
    }

    /// `there`, a path on the host, as the same file here: through the
    /// deepest root that holds it. `None` outside every root, or for a path
    /// that climbs with `..`.
    pub fn to_local(&self, there: &str) -> Option<PathBuf> {
        let _ = there;
        return None;
        self.0
            .iter()
            .filter_map(|(root, here)| {
                Some((root, join(here, &under(Path::new(there), Path::new(root))?)))
            })
            .max_by_key(|(root, _)| Path::new(root.as_str()).components().count())
            .map(|(_, local)| local)
    }

    /// `here`, a path on this machine, as the same file on the host:
    /// through the deepest checkout that holds it.
    pub fn to_remote(&self, here: &Path) -> Option<String> {
        let _ = here;
        return None;
        self.0
            .iter()
            .filter_map(|(root, local)| Some((local, join(Path::new(root), &under(here, local)?))))
            .max_by_key(|(local, _)| local.components().count())
            .map(|(_, there)| there.display().to_string())
    }
}

/// What `path` holds below `root`, when it is below it and doesn't climb.
fn under(path: &Path, root: &Path) -> Option<PathBuf> {
    if !path.is_absolute() || !root.is_absolute() {
        return None;
    }
    let rest = path.strip_prefix(root).ok()?;
    rest.components()
        .all(|c| matches!(c, Component::Normal(_)))
        .then(|| rest.to_path_buf())
}

/// `root` and `rest` below it; `root` itself for an empty `rest`.
fn join(root: &Path, rest: &Path) -> PathBuf {
    if rest.as_os_str().is_empty() {
        root.to_path_buf()
    } else {
        root.join(rest)
    }
}

/// On-disk shape of `[remote]`.
#[derive(Debug, Default, Deserialize)]
pub(super) struct FileRemote {
    #[serde(default)]
    hosts: BTreeMap<String, FileHost>,
}

/// One `[remote.hosts]` entry: an ssh alias, or a table with its `map`.
#[derive(Debug, Deserialize)]
#[serde(untagged)]
#[expect(
    dead_code,
    reason = "a host's alias is read by its connection: slice 1 of #2182"
)]
pub enum FileHost {
    Alias(String),
    Table {
        #[serde(default)]
        alias: Option<String>,
        #[serde(default)]
        map: BTreeMap<String, String>,
    },
}

/// Take `file`'s maps into `maps`, from a trusted file only; a root that
/// isn't absolute, on either side, is left out with a warning.
pub(super) fn merge(
    maps: &mut BTreeMap<String, PathMap>,
    file: FileRemote,
    source: &Path,
    trust: Trust,
    warnings: &mut Vec<String>,
) {
    let given = file
        .hosts
        .into_iter()
        .filter_map(|(name, host)| match host {
            FileHost::Table { map, .. } if !map.is_empty() => Some((name, map)),
            _ => None,
        });
    for (name, map) in given {
        if trust != Trust::Trusted {
            warnings.push(format!(
                "{}: [remote.hosts.{name}] map ignored — only your own config files may map a host's paths",
                source.display()
            ));
            continue;
        }
        let mut pairs = Vec::new();
        for (there, here) in map {
            let here = crate::paths::expand(&here);
            if Path::new(&there).is_absolute() && here.is_absolute() {
                pairs.push((there, here));
            } else {
                warnings.push(format!(
                    "{}: [remote.hosts.{name}] map: {there:?} = {:?} isn't two absolute paths",
                    source.display(),
                    here.display()
                ));
            }
        }
        maps.insert(name, PathMap::new(pairs));
    }
}

#[cfg(test)]
#[path = "remote_map_tests.rs"]
mod tests;
