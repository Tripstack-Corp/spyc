//! The remote hosts added in spyc (`:remote add`, `a` in `Space h`).
//!
//! A JSON map in the XDG state dir, for every session: each name with its alias, or
//! with both the alias and `production`, for a host the user marked as one
//! (`app::remote_hosts::production`). The
//! user's own `[remote.hosts]` is never written, and wins where both name a host
//! (`App::alias_of`). No repository's file reaches this one. Each entry is held
//! to what `[remote.hosts]` is as it is read ([`usable`]), since the alias goes
//! to `ssh` as given.

use std::collections::BTreeMap;
use std::path::PathBuf;

use anyhow::Context as _;
use serde::{Deserialize, Serialize};

use crate::config::remote::usable;

/// Each added host, by its name.
pub type Added = BTreeMap<String, Host>;

/// A host as it was added.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(from = "Written", into = "Written")]
pub struct Host {
    /// What `ssh` is given for it.
    pub alias: String,
    /// The user marked it as a production host.
    pub production: bool,
}

/// [`Host`] in the file.
#[derive(Deserialize, Serialize)]
#[serde(untagged)]
enum Written {
    Alias(String),
    Marked { alias: String, production: bool },
}

impl From<Written> for Host {
    fn from(written: Written) -> Self {
        let (alias, production) = match written {
            Written::Alias(alias) => (alias, false),
            Written::Marked { alias, production } => (alias, production),
        };
        Self { alias, production }
    }
}

impl From<Host> for Written {
    fn from(Host { alias, production }: Host) -> Self {
        if production {
            Self::Marked { alias, production }
        } else {
            Self::Alias(alias)
        }
    }
}

fn disk_path() -> Option<PathBuf> {
    crate::state::state_root().map(|d| d.join("remote_hosts.json"))
}

/// What the file has, `Err` when it is there and can't be read.
fn read() -> anyhow::Result<Added> {
    let path = disk_path().context("spyc has no state directory")?;
    let text = match crate::state::private::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Added::new()),
        Err(e) => return Err(e).with_context(|| format!("read {}", path.display())),
    };
    let mut added: Added =
        serde_json::from_str(&text).with_context(|| format!("read {}", path.display()))?;
    added.retain(|name, host| usable(name, &host.alias).is_ok());
    Ok(added)
}

fn write(added: &Added) -> anyhow::Result<()> {
    let path = disk_path().context("spyc has no state directory")?;
    let text = serde_json::to_string(added)?;
    crate::state::private::write(&path, text.as_bytes())
        .with_context(|| format!("write {}", path.display()))
}

/// The hosts added; none when their file can't be read.
#[must_use]
pub fn load() -> Added {
    read().unwrap_or_default()
}

/// Bring `added` up to date; a file that can't be read leaves it as it is.
pub fn reload(added: &mut Added) {
    if let Ok(now) = read() {
        *added = now;
    }
}

/// Keep `name`, which `ssh` is to reach as `alias`, in place of one of that name,
/// whose production mark stays.
/// A file that can't be read is left as it is.
pub fn add(name: &str, alias: &str) -> anyhow::Result<()> {
    usable(name, alias).map_err(anyhow::Error::msg)?;
    let mut added = read()?;
    let production = added.get(name).is_some_and(|host| host.production);
    let alias = alias.to_string();
    added.insert(name.to_string(), Host { alias, production });
    write(&added)
}

/// Mark `name` as a production host, or clear the mark. Whether it is there.
pub fn mark(name: &str, production: bool) -> anyhow::Result<bool> {
    let mut added = read()?;
    let Some(host) = added.get_mut(name) else {
        return Ok(false);
    };
    host.production = production;
    write(&added)?;
    Ok(true)
}

/// Forget `name`. Whether it was there.
pub fn forget(name: &str) -> anyhow::Result<bool> {
    let mut added = read()?;
    let had = added.remove(name).is_some();
    if had {
        write(&added)?;
    }
    Ok(had)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two spycs share the file: each adds to what is there now.
    #[test]
    fn a_host_is_kept_until_it_is_forgotten() {
        let dir = tempfile::tempdir().unwrap();
        crate::state::with_state_root(dir.path(), || {
            assert!(load().is_empty());
            add("box", "me@box.example").unwrap();
            add("gpu", "gpu").unwrap();
            add("box", "box2").unwrap();
            let aliases = || Vec::from_iter(load().into_iter().map(|(name, h)| (name, h.alias)));
            let kept =
                [("box", "box2"), ("gpu", "gpu")].map(|(n, a)| (n.to_string(), a.to_string()));
            assert_eq!(aliases(), kept);
            assert!(forget("box").unwrap());
            assert!(!forget("box").unwrap());
            assert_eq!(load().len(), 1);
        });
    }

    /// The mark is kept with its host alone, and clearing it leaves the file as one
    /// that never had it. A file that can't be read clears none that is known.
    #[test]
    fn a_mark_is_kept_until_it_is_cleared() {
        let dir = tempfile::tempdir().unwrap();
        crate::state::with_state_root(dir.path(), || {
            add("box", "box").unwrap();
            add("gpu", "gpu").unwrap();
            let path = disk_path().unwrap();
            let plain = std::fs::read(&path).unwrap();
            assert!(mark("box", true).unwrap());
            assert!(!mark("nowhere", true).unwrap());
            add("box", "box2").unwrap();
            let mut known = load();
            assert!(known["box"].production && !known["gpu"].production);
            add("box", "box").unwrap();
            mark("box", false).unwrap();
            assert_eq!(std::fs::read(&path).unwrap(), plain);
            crate::state::private::write(&path, b"not json").unwrap();
            reload(&mut known);
            assert!(known["box"].production);
        });
    }

    /// An alias `ssh` would read as an option is refused, and left out when it is
    /// in the file already. A file that isn't one of these is never replaced.
    #[test]
    fn an_alias_ssh_cant_be_given_is_never_read_or_kept() {
        let dir = tempfile::tempdir().unwrap();
        crate::state::with_state_root(dir.path(), || {
            assert!(add("box", "-oProxyCommand=x").is_err());
            assert!(add("a b", "x").is_err());
            let path = disk_path().unwrap();
            let odd = br#"{"bad":"-oProxyCommand=x","ok":"fine"}"#;
            crate::state::private::write(&path, odd).unwrap();
            assert_eq!(load().into_keys().collect::<Vec<_>>(), ["ok"]);
            crate::state::private::write(&path, b"not json").unwrap();
            assert!(load().is_empty());
            assert!(add("box", "box").is_err());
            assert_eq!(std::fs::read(&path).unwrap(), b"not json");
        });
    }
}
