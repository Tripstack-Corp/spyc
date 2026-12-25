//! Where this build's binaries for a far side's target are.
//!
//! A far side of this build's own target takes this spyc and its
//! `spyc-jar`: the local store's entry when the store has one
//! (`pane::jar::store`), else the `spyc-jar` beside spyc. Another target's
//! come from `<prefix>/lib/spyc/targets/<triple>/` beside
//! `<prefix>/bin/spyc` (the running spyc's canonical path, so a link to it
//! from elsewhere still finds them): `spyc`, `spyc-jar`, and `build-info`,
//! the two lines that target's `spyc-jar build-info` printed where it was
//! built, since nothing here can run another target's binary. A build
//! without them carries no build for that target.

use std::path::{Path, PathBuf};

use super::{Failure, Sources, Target};

/// The directory of another target's binaries, for the spyc at `exe`.
pub fn targets_dir(exe: &Path) -> PathBuf {
    exe.parent()
        .and_then(Path::parent)
        .map_or_else(|| PathBuf::from("/"), Path::to_path_buf)
        .join("lib/spyc/targets")
}

/// This build's binaries for `target`, for the running spyc.
pub fn for_target(target: Target) -> Result<Sources, Failure> {
    let exe = std::env::current_exe()
        .and_then(std::fs::canonicalize)
        .map_err(|e| Failure::Other(format!("where spyc runs from: {e}")))?;
    if Target::own() == Some(target) {
        return Ok(own(&exe));
    }
    carried(target, &targets_dir(&exe))
}

/// This spyc and its `spyc-jar`, which runs as this build.
fn own(exe: &Path) -> Sources {
    use crate::pane::jar::store::{Binary, OURS, ready};
    let jar = match ready() {
        Some(Binary::Entry(at) | Binary::Beside(at, _)) => at,
        Some(Binary::None(_)) | None => exe.with_file_name("spyc-jar"),
    };
    Sources {
        jar,
        spyc: exe.to_path_buf(),
        build: (OURS.commit.to_string(), OURS.built.to_string()),
    }
}

/// `target`'s binaries in `dir`'s `<triple>`, or that there are none.
pub fn carried(target: Target, dir: &Path) -> Result<Sources, Failure> {
    let at = dir.join(target.triple());
    let not_carried = || Failure::NotCarried {
        target,
        looked: at.clone(),
    };
    let (jar, spyc) = (at.join("spyc-jar"), at.join("spyc"));
    if !jar.is_file() || !spyc.is_file() {
        return Err(not_carried());
    }
    let said = std::fs::read_to_string(at.join("build-info")).map_err(|_| not_carried())?;
    let mut lines = said.lines().map(str::trim);
    match (lines.next(), lines.next()) {
        (Some(commit), Some(built)) if !commit.is_empty() && !built.is_empty() => Ok(Sources {
            jar,
            spyc,
            build: (commit.to_string(), built.to_string()),
        }),
        _ => Err(not_carried()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Another target's binaries sit under `lib/spyc/targets` beside
    /// `bin/spyc`.
    #[test]
    fn other_targets_sit_beside_the_bin_directory() {
        assert_eq!(
            targets_dir(Path::new("/opt/homebrew/Cellar/spyc/3.0.0/bin/spyc")),
            Path::new("/opt/homebrew/Cellar/spyc/3.0.0/lib/spyc/targets")
        );
    }

    /// A target whose two binaries and `build-info` are there is carried,
    /// with the build `build-info` names; one missing any of them isn't,
    /// and says where spyc looked.
    #[test]
    fn a_target_is_carried_only_whole() {
        let dir = tempfile::tempdir().expect("a directory");
        let target = Target::LinuxAarch64;
        let at = dir.path().join(target.triple());
        let missing = carried(target, dir.path());
        assert_eq!(
            missing.as_ref().err(),
            Some(&Failure::NotCarried {
                target,
                looked: at.clone()
            })
        );
        std::fs::create_dir_all(&at).expect("its directory");
        crate::fork_lock::write_file(at.join("spyc-jar"), b"jar").expect("write");
        crate::fork_lock::write_file(at.join("spyc"), b"spyc").expect("write");
        assert!(carried(target, dir.path()).is_err(), "no build-info");
        crate::fork_lock::write_file(at.join("build-info"), b"abc\n2026-12-19\n").expect("write");
        let sources = carried(target, dir.path()).expect("carried");
        assert_eq!(sources.build, ("abc".to_string(), "2026-12-19".to_string()));
        assert_eq!(sources.jar, at.join("spyc-jar"));
    }
}
