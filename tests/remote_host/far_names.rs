//! Far names spyc puts in its commands: a far `HOME` of non-ASCII
//! letters is readied like any other, and a far variable spyc can't use is
//! named readably.

use std::path::{Path, PathBuf};

use super::{Far, build_info, holds_this_build, this_builds_info};

/// A directory of the test's, `0700`, by its real path.
fn scratch() -> (tempfile::TempDir, PathBuf) {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::Builder::new()
        .prefix("rw")
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir()
        .expect("a directory of the test's");
    let root = std::fs::canonicalize(dir.path()).expect("its real path");
    (dir, root)
}

/// A far `HOME` whose name ends in a non-ASCII letter, two bytes in UTF-8
/// (`é`) or three (`中`): spyc readies it, puts this build in its store
/// there whole, the entry runs as this build, and the next connect finds it
/// there and trusts it.
#[test]
fn a_far_home_of_non_ascii_letters_is_readied_and_runs_this_build_whole() {
    for name in ["home-é", "home-中"] {
        let (_dir, root) = scratch();
        let home = root.join(name);
        std::os::unix::fs::DirBuilderExt::mode(&mut std::fs::DirBuilder::new(), 0o700)
            .create(&home)
            .expect("the far HOME");
        let home = home.to_str().expect("premise: a UTF-8 path").to_string();
        let Some(far) = Far::start_far_env(&[("HOME", &home)]) else {
            return;
        };
        let ready = far
            .connect()
            .unwrap_or_else(|f| panic!("{name}: connect: {f}\n{}", far.host.said()));
        assert!(
            ready.pushed,
            "{name}: an empty far side gets the build: {ready:?}"
        );
        assert_eq!(ready.state, format!("{home}/.local/state/spyc"), "{name}");
        assert!(
            holds_this_build(Path::new(&ready.entry)),
            "{name}: this build whole in {}",
            ready.entry
        );
        assert_eq!(
            build_info(&PathBuf::from(&ready.jar)),
            Ok(this_builds_info()),
            "{name}: the far entry runs as this build"
        );
        let again = far
            .connect()
            .unwrap_or_else(|f| panic!("{name}: again: {f}\n{}", far.host.said()));
        assert!(!again.pushed, "{name}: the build was there: {again:?}");
    }
}
