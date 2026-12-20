use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use super::super::load::Trust;
use super::{FileRemote, PathMap, merge};

fn map() -> PathMap {
    PathMap::new(vec![
        ("/home/me/src".into(), PathBuf::from("/Users/me/src")),
        (
            "/home/me/src/app".into(),
            PathBuf::from("/Users/me/work/app"),
        ),
    ])
}

/// A path there goes to the same file here through the deepest root that
/// holds it, and back again; a path outside every root, or one that climbs
/// out of one, has no file here.
#[test]
fn the_map_translates_both_ways_through_the_deepest_root() {
    let map = map();
    assert_eq!(
        map.to_local("/home/me/src/app/src/main.rs"),
        Some(PathBuf::from("/Users/me/work/app/src/main.rs"))
    );
    assert_eq!(
        map.to_local("/home/me/src/lib"),
        Some(PathBuf::from("/Users/me/src/lib"))
    );
    assert_eq!(
        map.to_local("/home/me/src"),
        Some(PathBuf::from("/Users/me/src"))
    );
    assert_eq!(
        map.to_remote(Path::new("/Users/me/work/app/src/main.rs"))
            .as_deref(),
        Some("/home/me/src/app/src/main.rs")
    );
    assert_eq!(
        map.to_remote(Path::new("/Users/me/src/lib")).as_deref(),
        Some("/home/me/src/lib")
    );
    assert_eq!(
        map.to_local("/home/me/srcx/a"),
        None,
        "a root is matched whole"
    );
    assert_eq!(map.to_local("/home/me/src/../../../etc/passwd"), None);
    assert_eq!(map.to_local("src/app"), None, "a relative path");
    assert_eq!(map.to_remote(Path::new("/Users/me/other")), None);
}

fn merged(trust: Trust, toml_text: &str) -> (BTreeMap<String, PathMap>, Vec<String>) {
    let file: FileRemote = toml::from_str::<toml::Table>(toml_text)
        .unwrap()
        .get("remote")
        .cloned()
        .map_or_else(FileRemote::default, |v| v.try_into().unwrap());
    let mut maps = BTreeMap::new();
    let mut warnings = Vec::new();
    merge(&mut maps, file, Path::new("rc.toml"), trust, &mut warnings);
    (maps, warnings)
}

/// A host given as a table takes its map; one given as a plain alias has
/// none, and both shapes read in one file.
#[test]
fn a_hosts_table_gives_its_map_beside_a_plain_alias() {
    let (maps, warnings) = merged(
        Trust::Trusted,
        r#"
[remote.hosts]
plain = "plainbox"
[remote.hosts.buildbox]
alias = "buildbox"
map = { "/home/me/src" = "/Users/me/src", "here" = "/x" }
"#,
    );
    assert_eq!(maps.len(), 1, "{maps:?}");
    assert_eq!(
        maps["buildbox"].to_local("/home/me/src/a"),
        Some(PathBuf::from("/Users/me/src/a"))
    );
    assert_eq!(warnings.len(), 1, "a relative root is named: {warnings:?}");
}

/// A project's file maps no host's paths.
#[test]
fn a_projects_file_maps_nothing() {
    let (maps, warnings) = merged(
        Trust::Project,
        "[remote.hosts.buildbox]\nmap = { \"/srv\" = \"/Users/me\" }\n",
    );
    assert!(maps.is_empty());
    assert!(warnings[0].contains("map ignored"), "{warnings:?}");
}
