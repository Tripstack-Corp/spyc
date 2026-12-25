//! `[remote]`: the remote hosts spyc may connect to (#2182). Each is a name
//! spyc shows and an ssh alias it hands to `ssh` as given; spyc reads no ssh
//! configuration or key of its own. Only the user's own config files may name
//! one: a project's `.spycrc.toml` would otherwise send spyc's build to a
//! host the repository chose.

use std::collections::BTreeMap;
use std::path::Path;

use serde::Deserialize;

use super::load::Trust;

/// The `[remote]` section, merged.
#[derive(Debug, Clone, Default)]
pub struct RemoteConfig {
    /// `[remote.hosts]`: a host's name, then its ssh alias.
    pub hosts: BTreeMap<String, String>,
}

/// On-disk shape of `[remote]`.
#[derive(Debug, Default, Deserialize)]
pub(super) struct FileRemote {
    #[serde(default)]
    hosts: BTreeMap<String, String>,
}

impl RemoteConfig {
    /// Take `file`'s hosts, from a trusted file only; a name or an alias
    /// spyc can't use is left out with a warning.
    pub(super) fn merge(
        &mut self,
        file: FileRemote,
        source: &Path,
        trust: Trust,
        warnings: &mut Vec<String>,
    ) {
        if file.hosts.is_empty() {
            return;
        }
        if trust != Trust::Trusted {
            warnings.push(format!(
                "{}: [remote.hosts] ignored — only your own config files may name a remote host",
                source.display()
            ));
            return;
        }
        for (name, alias) in file.hosts {
            match usable(&name, &alias) {
                Ok(()) => {
                    self.hosts.insert(name, alias);
                }
                Err(why) => warnings.push(format!(
                    "{}: [remote.hosts] {name}: {why}",
                    source.display()
                )),
            }
        }
    }
}

/// Whether a host's `name` and ssh `alias` can be used: neither empty nor
/// holding white space or a control character, and an alias that `ssh`
/// can't read as an option.
pub fn usable(name: &str, alias: &str) -> Result<(), String> {
    let odd = |s: &str| s.is_empty() || s.chars().any(|c| c.is_whitespace() || c.is_control());
    if odd(name) {
        return Err("a host's name is one word".into());
    }
    if odd(alias) || alias.starts_with('-') {
        return Err(format!("{alias:?} isn't an ssh alias spyc can use"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn merged(trust: Trust, hosts: &[(&str, &str)]) -> (RemoteConfig, Vec<String>) {
        let mut cfg = RemoteConfig::default();
        let mut warnings = Vec::new();
        let file = FileRemote {
            hosts: hosts
                .iter()
                .map(|(n, a)| ((*n).to_string(), (*a).to_string()))
                .collect(),
        };
        cfg.merge(file, Path::new("rc.toml"), trust, &mut warnings);
        (cfg, warnings)
    }

    /// A trusted file's hosts are taken; one spyc can't use is left out,
    /// named in a warning.
    #[test]
    fn a_trusted_files_usable_hosts_are_taken() {
        let (cfg, warnings) = merged(
            Trust::Trusted,
            &[
                ("build", "buildbox"),
                ("bad", "-oProxyCommand=x"),
                ("sp ace", "x"),
            ],
        );
        assert_eq!(cfg.hosts.get("build").map(String::as_str), Some("buildbox"));
        assert_eq!(cfg.hosts.len(), 1, "{cfg:?}");
        assert_eq!(warnings.len(), 2, "{warnings:?}");
    }

    /// A project's file names no host.
    #[test]
    fn a_projects_file_names_no_host() {
        let (cfg, warnings) = merged(Trust::Project, &[("build", "buildbox")]);
        assert!(cfg.hosts.is_empty());
        assert!(
            warnings[0].contains("[remote.hosts] ignored"),
            "{warnings:?}"
        );
    }
}
