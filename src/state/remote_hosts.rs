//! The remote hosts added in spyc (`:remote add`, `a` in `Space h`).
//!
//! A `{name: alias}` JSON map in the XDG state dir, for every session. The
//! user's own `[remote.hosts]` is never written, and wins where both name a host
//! (`App::alias_of`). No repository's file reaches this one. Each entry is held
//! to what `[remote.hosts]` is as it is read ([`usable`]), since the alias goes
//! to `ssh` as given.

use std::collections::BTreeMap;
use std::path::PathBuf;

use anyhow::Context as _;

use crate::config::remote::usable;

/// Each added host's name, then its `ssh` alias.
pub type Added = BTreeMap<String, String>;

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
    added.retain(|name, alias| usable(name, alias).is_ok());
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

/// Keep `name`, which `ssh` is to reach as `alias`, in place of one of that name.
/// A file that can't be read is left as it is.
pub fn add(name: &str, alias: &str) -> anyhow::Result<()> {
    usable(name, alias).map_err(anyhow::Error::msg)?;
    let mut added = read()?;
    added.insert(name.to_string(), alias.to_string());
    write(&added)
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
            let kept = Added::from([("box".into(), "box2".into()), ("gpu".into(), "gpu".into())]);
            assert_eq!(load(), kept);
            assert!(forget("box").unwrap());
            assert!(!forget("box").unwrap());
            assert_eq!(load().len(), 1);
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

    /// Two spycs that add hosts at the same moment both keep theirs, and one that
    /// forgets a host meanwhile takes away that one alone.
    #[test]
    fn hosts_added_at_once_are_all_kept() {
        const EACH: usize = 40;
        let dir = tempfile::tempdir().unwrap();
        crate::state::with_state_root(dir.path(), || {
            add("old", "old").unwrap();
            let adds = |spyc: &'static str| {
                std::thread::spawn(crate::state::on_this_root(move || {
                    for n in 0..EACH {
                        add(&format!("{spyc}{n}"), "x").unwrap();
                    }
                }))
            };
            let both = [adds("a"), adds("b")];
            assert!(forget("old").unwrap());
            for spyc in both {
                spyc.join().unwrap();
            }
            let kept = load();
            assert_eq!(kept.len(), 2 * EACH, "{kept:?}");
        });
    }
}
