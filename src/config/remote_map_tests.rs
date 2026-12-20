use std::path::{Path, PathBuf};

use super::PathMap;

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
