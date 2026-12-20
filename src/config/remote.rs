//! `[remote]`: the remote hosts spyc may connect to (#2182). Each is a name
//! spyc shows and an ssh alias it hands to `ssh` as given; spyc reads no ssh
//! configuration or key of its own. A host is its alias alone
//! (`buildbox = "buildbox"`) or a table (`[remote.hosts.buildbox]`) with an
//! `alias`, the name when left out, and a `map` of its roots to the same
//! checkouts here ([`super::remote_map`]). Only the user's own config files
//! may name one: a project's `.spycrc.toml` would otherwise send spyc's build
//! to a host the repository chose, or choose which of the user's files an
//! agent there reads.

use std::collections::BTreeMap;
use std::path::Path;

use serde::Deserialize;

use super::load::Trust;
use super::remote_map::PathMap;

/// The `[remote]` section, merged.
#[derive(Debug, Clone, Default)]
pub struct RemoteConfig {
    /// `[remote.hosts]`: a host's name, then its ssh alias.
    pub hosts: BTreeMap<String, String>,
    /// `[remote.hosts.<name>] map`: a host's name, then its path map.
    pub maps: BTreeMap<String, PathMap>,
}

/// On-disk shape of `[remote]`.
#[derive(Debug, Default, Deserialize)]
pub(super) struct FileRemote {
    #[serde(default)]
    hosts: BTreeMap<String, FileHost>,
}

/// One `[remote.hosts]` entry: an ssh alias, or a table with an `alias`
/// (the host's name when left out) and a `map`.
#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(untagged)]
pub(super) enum FileHost {
    Alias(String),
    Table {
        #[serde(default)]
        alias: Option<String>,
        #[serde(default)]
        map: BTreeMap<String, String>,
    },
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
        for (name, host) in file.hosts {
            let (alias, map) = match host {
                FileHost::Alias(alias) => (alias, BTreeMap::new()),
                FileHost::Table { alias, map } => (alias.unwrap_or_else(|| name.clone()), map),
            };
            if let Err(why) = usable(&name, &alias) {
                warnings.push(format!(
                    "{}: [remote.hosts] {name}: {why}",
                    source.display()
                ));
                continue;
            }
            if !map.is_empty() {
                let map = super::remote_map::path_map(&name, map, source, warnings);
                self.maps.insert(name.clone(), map);
            }
            self.hosts.insert(name, alias);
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
                .map(|(n, a)| ((*n).to_string(), FileHost::Alias((*a).to_string())))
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

    fn parsed(trust: Trust, toml_text: &str) -> (RemoteConfig, Vec<String>) {
        let file: FileRemote = toml::from_str::<toml::Table>(toml_text)
            .unwrap()
            .get("remote")
            .cloned()
            .map_or_else(FileRemote::default, |v| v.try_into().unwrap());
        let mut cfg = RemoteConfig::default();
        let mut warnings = Vec::new();
        cfg.merge(file, Path::new("rc.toml"), trust, &mut warnings);
        (cfg, warnings)
    }

    /// A host given as a table takes its alias, the host's name when it
    /// gives none, and its map; one given as a plain alias has no map, and
    /// both shapes read in one file. A root that isn't absolute is named.
    #[test]
    fn a_hosts_table_gives_its_alias_and_map_beside_a_plain_alias() {
        let (cfg, warnings) = parsed(
            Trust::Trusted,
            r#"
[remote.hosts]
plain = "plainbox"
[remote.hosts.buildbox]
alias = "bb"
map = { "/home/me/src" = "/Users/me/src", "here" = "/x" }
[remote.hosts.named]
map = { "/srv" = "/Users/me/srv" }
"#,
        );
        assert_eq!(cfg.hosts.get("plain").map(String::as_str), Some("plainbox"));
        assert_eq!(cfg.hosts.get("buildbox").map(String::as_str), Some("bb"));
        assert_eq!(cfg.hosts.get("named").map(String::as_str), Some("named"));
        assert_eq!(cfg.maps.len(), 2, "{:?}", cfg.maps);
        assert_eq!(
            cfg.maps["buildbox"].to_local("/home/me/src/a"),
            Some(std::path::PathBuf::from("/Users/me/src/a"))
        );
        assert_eq!(warnings.len(), 1, "a relative root is named: {warnings:?}");
    }

    /// A project's file maps no host's paths.
    #[test]
    fn a_projects_file_maps_nothing() {
        let (cfg, warnings) = parsed(
            Trust::Project,
            "[remote.hosts.buildbox]\nmap = { \"/srv\" = \"/Users/me\" }\n",
        );
        assert!(cfg.maps.is_empty() && cfg.hosts.is_empty());
        assert!(warnings[0].contains("ignored"), "{warnings:?}");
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
