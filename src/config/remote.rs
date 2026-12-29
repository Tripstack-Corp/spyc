//! `[remote]`: the remote hosts spyc may connect to (#2182). Each is a name
//! spyc shows and an ssh alias it hands to `ssh` as given; spyc goes by no ssh
//! configuration or key of its own. Only the user's own config files may name
//! one: a project's `.spycrc.toml` would otherwise send spyc's build to a
//! host the repository chose, or choose which files here an agent there reads
//! (its `map`, [`super::remote_map`]).

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use serde::Deserialize;

use super::load::Trust;
use super::remote_map::PathMap;

/// The `[remote]` section, merged.
#[derive(Debug, Clone, Default)]
pub struct RemoteConfig {
    /// `[remote.hosts]`: a host's name, then its ssh alias.
    pub hosts: BTreeMap<String, String>,
    /// `[remote.hosts.<name>] map`: which directories there are which here.
    pub maps: BTreeMap<String, PathMap>,
    /// `[remote.hosts.<name>] production = true`: the hosts marked so
    /// (`app::remote_hosts::production`).
    pub production: BTreeSet<String>,
    /// The hosts with `compression = false`.
    pub uncompressed: BTreeSet<String>,
}

/// On-disk shape of `[remote]`.
#[derive(Debug, Default, Deserialize)]
pub(super) struct FileRemote {
    #[serde(default)]
    hosts: BTreeMap<String, FileHost>,
}

/// One entry of `[remote.hosts]`: an ssh alias, or a table with the alias (the
/// host's name when it gives none), the path map, the production mark and
/// whether the connection is compressed.
#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum FileHost {
    Alias(String),
    Table {
        alias: Option<String>,
        #[serde(default)]
        map: BTreeMap<String, String>,
        #[serde(default)]
        production: bool,
        compression: Option<bool>,
    },
}

impl RemoteConfig {
    /// Whether spyc asks for compression on its connection to host `name`;
    /// if not, the user's ssh configuration decides.
    pub fn compresses(&self, name: &str) -> bool {
        !self.uncompressed.contains(name)
    }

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
            let (alias, map, production, compression) = match host {
                FileHost::Alias(alias) => (alias, BTreeMap::new(), false, None),
                FileHost::Table {
                    alias,
                    map,
                    production,
                    compression,
                } => {
                    let alias = alias.unwrap_or_else(|| name.clone());
                    (alias, map, production, compression)
                }
            };
            match usable(&name, &alias) {
                Ok(()) => {
                    let (map, unusable) = PathMap::read(map);
                    warnings.extend(unusable.into_iter().map(|why| {
                        format!("{}: [remote.hosts.{name}] map: {why}", source.display())
                    }));
                    // The file that names a host last says all of it.
                    self.maps.insert(name.clone(), map);
                    if production {
                        self.production.insert(name.clone());
                    } else {
                        self.production.remove(&name);
                    }
                    if compression == Some(false) {
                        self.uncompressed.insert(name.clone());
                    } else {
                        self.uncompressed.remove(&name);
                    }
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

    fn read(trust: Trust, text: &str) -> (RemoteConfig, Vec<String>) {
        let mut cfg = RemoteConfig::default();
        let mut warnings = Vec::new();
        let file: FileRemote = toml::from_str(text).unwrap();
        cfg.merge(file, Path::new("rc.toml"), trust, &mut warnings);
        (cfg, warnings)
    }

    /// A host given as a table has its map, beside one given as an alias; a
    /// pair that isn't two absolute directories is left out by name.
    #[test]
    fn a_hosts_table_gives_its_alias_and_its_map() {
        let (cfg, warnings) = read(
            Trust::Trusted,
            r#"
            [hosts]
            plain = "plainbox"
            [hosts.build]
            alias = "buildbox"
            map = { "/home/me/src" = "/Users/me/src", "here" = "/x" }
            [hosts.gpu]
            "#,
        );
        let alias = |name: &str| cfg.hosts.get(name).map(String::as_str);
        assert_eq!(alias("plain"), Some("plainbox"));
        assert_eq!(alias("build"), Some("buildbox"));
        assert_eq!(alias("gpu"), Some("gpu"), "its name is its alias");
        assert_eq!(
            cfg.maps["build"].to_local("/home/me/src/a"),
            Some("/Users/me/src/a".into())
        );
        assert!(cfg.maps["plain"].is_empty());
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(warnings[0].contains("\"here\""), "{warnings:?}");
    }

    /// A host is marked by the file that names it last, which says all of it, and by
    /// no file of a project's.
    #[test]
    fn a_production_host_is_marked_by_the_users_last_word_on_it() {
        let mut cfg = RemoteConfig::default();
        let mut take = |trust, text: &str| {
            let file: FileRemote = toml::from_str(text).unwrap();
            cfg.merge(file, Path::new("rc.toml"), trust, &mut Vec::new());
            Vec::from_iter(cfg.production.iter().cloned())
        };
        let marked = "[hosts.shop]\nproduction = true\n[hosts.lab]\n";
        assert_eq!(take(Trust::Trusted, marked), ["shop"]);
        let turned = "[hosts.shop]\nproduction = false\n[hosts.lab]\nproduction = true\n";
        assert_eq!(take(Trust::Project, turned), ["shop"]);
        let last = take(Trust::Trusted, "[hosts]\nshop = \"other\"\n");
        assert!(last.is_empty(), "{last:?}");
    }

    /// A host's connection is compressed unless its table says otherwise. The
    /// file that names the host last says so, and a project's file can't.
    #[test]
    fn a_hosts_table_turns_compression_off() {
        let (mut cfg, warnings) = read(
            Trust::Trusted,
            r"
            [hosts.build]
            compression = false
            [hosts.gpu]
            [hosts.on]
            compression = true
            ",
        );
        assert!(warnings.is_empty(), "{warnings:?}");
        let compresses = |cfg: &RemoteConfig| ["build", "gpu", "on"].map(|h| cfg.compresses(h));
        assert_eq!(compresses(&cfg), [false, true, true]);
        let mut merge = |text: &str, trust| {
            let file: FileRemote = toml::from_str(text).unwrap();
            let mut warnings = Vec::new();
            cfg.merge(file, Path::new("rc.toml"), trust, &mut warnings);
            (compresses(&cfg), warnings)
        };
        let (kept, warnings) = merge("[hosts.gpu]\ncompression = false\n", Trust::Project);
        assert_eq!(kept, [false, true, true], "a project's file");
        assert!(warnings[0].contains("ignored"), "{warnings:?}");
        let (last, _) = merge("[hosts]\nbuild = \"b\"\n", Trust::Trusted);
        assert_eq!(last, [true; 3], "the file that names it last");
    }

    /// A project's file maps no host's paths: it would choose which of the
    /// user's files an agent elsewhere reads.
    #[test]
    fn a_projects_file_maps_no_paths() {
        let (cfg, warnings) = read(
            Trust::Project,
            "[hosts.build]\nalias = \"b\"\nmap = { \"/srv\" = \"/Users/me\" }\n",
        );
        assert!(cfg.maps.is_empty() && cfg.hosts.is_empty());
        assert!(warnings[0].contains("ignored"), "{warnings:?}");
    }
}
