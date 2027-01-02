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
//! without them carries no build for that target. Ones built from another
//! commit than this spyc are refused ([`same_commit`]).
//!
//! An install may put another build at spyc's path while spyc runs. The file
//! there is opened once and must be the one spyc runs ([`running`]), else
//! nothing is sent, for any target: what lies beside it is the other
//! build's too. Each binary is hashed and sent from that one open file
//! ([`Source`]), so none installed meanwhile goes in its place.

use std::fs::File;
use std::io::Seek as _;
use std::path::{Path, PathBuf};

use super::{Failure, Sources, Target};
use crate::app::detach::BinaryStamp;

/// A binary to send, opened once: what is hashed is what is sent, whatever
/// is at its path since.
#[derive(Debug)]
pub struct Source {
    pub path: PathBuf,
    file: File,
}

impl Source {
    /// The file at `path` now.
    pub fn open(path: PathBuf) -> Result<Self, Failure> {
        match File::open(&path) {
            Ok(file) => Ok(Self { path, file }),
            Err(e) => Err(Failure::Other(format!("open {}: {e}", path.display()))),
        }
    }

    /// Its SHA-256, in hex.
    pub fn sha256(&self) -> Result<String, Failure> {
        let (mut file, _) = self.whole()?;
        crate::pane::jar::store::sha256(&mut file)
            .map_err(|e| Failure::Other(format!("read {}: {e:#}", self.path.display())))
    }

    /// The file at its start, for a program to read, and its size. The start
    /// is the open file's own, so one reader at a time.
    pub fn whole(&self) -> Result<(File, u64), Failure> {
        let whole = || -> std::io::Result<(File, u64)> {
            let mut file = self.file.try_clone()?;
            file.rewind()?;
            let size = file.metadata()?.len();
            Ok((file, size))
        };
        whole().map_err(|e| Failure::Other(format!("read {}: {e}", self.path.display())))
    }
}

/// The directory of another target's binaries, for the spyc at `exe`.
pub fn targets_dir(exe: &Path) -> PathBuf {
    exe.parent()
        .and_then(Path::parent)
        .map_or_else(|| PathBuf::from("/"), Path::to_path_buf)
        .join("lib/spyc/targets")
}

/// This build's binaries for `target`, for the running spyc.
pub fn for_target(target: Target) -> Result<Sources, Failure> {
    let from = |e: String| Failure::Other(format!("where spyc runs from: {e}"));
    let at = crate::paths::installed_spyc().map_err(|e| from(format!("{e:#}")))?;
    let spyc = running(at, BinaryStamp::running().as_ref())?;
    let exe = std::fs::canonicalize(&spyc.path).map_err(|e| from(e.to_string()))?;
    if Target::own() == Some(target) {
        return own(&exe, spyc);
    }
    carried(target, &targets_dir(&exe))
}

/// The file at `at`, spyc's path, when it is still the one spyc runs,
/// `started` as it was when spyc started. Refused when an install has put
/// another there or taken it away, or when that can't be told.
fn running(at: PathBuf, started: Option<&BinaryStamp>) -> Result<Source, Failure> {
    let file = match File::open(&at) {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Err(Failure::Replaced { at, gone: true });
        }
        Err(e) => return Err(Failure::Other(format!("open {}: {e}", at.display()))),
    };
    let same = file
        .metadata()
        .is_ok_and(|now| started.is_some_and(|s| s.is_of(&now)));
    if same {
        Ok(Source { path: at, file })
    } else {
        Err(Failure::Replaced { at, gone: false })
    }
}

/// `spyc`, this spyc, whose canonical path is `exe`, and its `spyc-jar`,
/// which runs as this build.
fn own(exe: &Path, spyc: Source) -> Result<Sources, Failure> {
    use crate::pane::jar::store::{Binary, OURS, ready};
    let jar = match ready() {
        Some(Binary::Entry(at) | Binary::Beside(at, _)) => at,
        Some(Binary::None(_) | Binary::Short(_)) | None => exe.with_file_name("spyc-jar"),
    };
    Ok(Sources {
        jar: Source::open(jar)?,
        spyc,
        build: (OURS.commit.to_string(), OURS.built.to_string()),
    })
}

/// Whether two commits, each as `git rev-parse --short` wrote it (`build.rs`),
/// are one. git writes more digits as a repository grows, so one may be the
/// longer. Only the commit is compared: each target is built at a time of its
/// own, and changes not committed show in neither. A spyc built outside git says
/// `unknown`, which is no commit.
fn same_commit(a: &str, b: &str) -> bool {
    let commit = |c: &str| c.len() >= 7 && c.bytes().all(|b| b.is_ascii_hexdigit());
    commit(a) && commit(b) && (a.starts_with(b) || b.starts_with(a))
}

/// `target`'s binaries in `dir`'s `<triple>`, or that there are none, or none
/// of this build.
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
        (Some(commit), Some(built)) if !commit.is_empty() && !built.is_empty() => {
            if !same_commit(commit, crate::pane::jar::store::OURS.commit) {
                return Err(Failure::OtherBuild { target });
            }
            Ok(Sources {
                jar: Source::open(jar)?,
                spyc: Source::open(spyc)?,
                build: (commit.to_string(), built.to_string()),
            })
        }
        _ => Err(not_carried()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pane::jar::store::OURS;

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
        // Built from this commit at another time, as `make install-targets` does.
        let said = format!("{}\n2026-12-19\n", OURS.commit);
        crate::fork_lock::write_file(at.join("build-info"), said).expect("write");
        let sources = carried(target, dir.path()).expect("carried");
        let build = (OURS.commit.to_string(), "2026-12-19".to_string());
        assert_eq!(sources.build, build);
        assert_eq!(sources.jar.path, at.join("spyc-jar"));
    }

    /// A commit is the same however many digits git wrote, from seven on.
    #[test]
    fn a_commit_is_told_by_its_digits() {
        assert!(same_commit("0123456", "0123456"));
        assert!(same_commit("0123456", "01234567"));
        assert!(same_commit("01234567", "0123456"));
        for (a, b) in [
            ("0123456", "0123457"),
            ("0123456", "012345"),
            ("0123456", ""),
            ("unknown", "unknown"),
        ] {
            assert!(!same_commit(a, b), "{a:?} {b:?}");
        }
    }

    /// Another build's programs beside this spyc, as an install of `spyc` and
    /// `spyc-jar` alone leaves them, aren't sent: the user is told to install
    /// spyc again. So are ones whose commit can't be told.
    #[test]
    fn another_builds_programs_are_refused() {
        let dir = tempfile::tempdir().expect("a directory");
        let target = Target::LinuxX86_64;
        let at = dir.path().join(target.triple());
        std::fs::create_dir_all(&at).expect("its directory");
        for program in ["spyc", "spyc-jar"] {
            crate::fork_lock::write_file(at.join(program), program).expect("write");
        }
        // This commit with its first digit changed.
        let first = if OURS.commit.starts_with('0') {
            "1"
        } else {
            "0"
        };
        let other = format!("{first}{}", &OURS.commit[1..]);
        for commit in [other.as_str(), "unknown", &OURS.commit[..1]] {
            let said = format!("{commit}\n{}\n", OURS.built);
            crate::fork_lock::write_file(at.join("build-info"), said).expect("write");
            let refused = carried(target, dir.path()).err().map(|e| e.to_string());
            assert_eq!(
                refused.as_deref(),
                Some(
                    "the programs for linux-x86_64 beside this spyc are of another build: \
                     install spyc again (INSTALL.md)"
                ),
                "{commit}"
            );
        }
    }

    /// The targets a release packs, by `scripts/release-targets.toml`, are the
    /// ones spyc knows, by the same names.
    #[test]
    fn a_release_packs_the_targets_spyc_knows() {
        use std::collections::BTreeMap;
        let at = Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts/release-targets.toml");
        let said = std::fs::read_to_string(at).expect("the release's targets");
        let released: BTreeMap<String, String> = toml::from_str(&said).expect("names and triples");
        let known: BTreeMap<_, _> = Target::ALL
            .iter()
            .map(|t| (t.to_string(), t.triple().to_string()))
            .collect();
        assert_eq!(released, known);
    }

    /// Each release archive, unpacked and installed as `INSTALL.md` says,
    /// holds what spyc looks for: every other target's own two programs, and
    /// the build its `spyc-jar` says it is. The archives are
    /// `scripts/release_archives.py`'s, of stand-in programs.
    #[test]
    fn spyc_finds_every_other_target_in_an_unpacked_release_archive() {
        use crate::fork_lock::Fork as _;
        let dir = tempfile::tempdir().expect("a directory");
        let d = dir.path();
        let run = |program: &str, first: &[&str], args: &str| {
            let out = std::process::Command::new(program)
                .args(first)
                .args(args.split_whitespace())
                .current_dir(d)
                .fork_output()
                .expect("it starts");
            let said = String::from_utf8_lossy(&out.stderr);
            assert!(out.status.success(), "{program} {args}: {said}");
        };
        let script = concat!(env!("CARGO_MANIFEST_DIR"), "/scripts/release_archives.py");
        let commit = format!("--commit {}", OURS.commit);
        for target in Target::ALL {
            for which in ["spyc", "spyc-jar"] {
                let said = format!("'{}' '{target} time'", OURS.commit);
                let text = format!("#!/bin/sh\n# {which}\nprintf '%s\\n' {said}\n");
                crate::fork_lock::write_program(d.join(format!("{target}-{which}")), text)
                    .expect("a stand-in");
            }
            let programs = format!("--spyc {target}-spyc --jar {target}-spyc-jar");
            let args = format!("stage {target} {programs} {commit} --out staged");
            run("python3", &[script], &args);
        }
        // Stand-ins for these too: the repository's own README is a doc. The
        // notices name each target they are for, and the Cargo.lock.
        let lock = Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.lock");
        let lock = Source::open(lock).expect("Cargo.lock").sha256();
        let lock = lock.expect("its SHA-256");
        let triples = Target::ALL.map(Target::triple).join(", ");
        let notices = format!("{triples}\nCargo.lock {lock}\n\nPARTS\n\nTEXTS\nEND\n");
        for beside in ["LICENSE", "README.md", "THIRD-PARTY-LICENSES"] {
            crate::fork_lock::write_file(d.join(beside), &notices).expect("write");
        }
        let args = format!("pack --tag v9.9.9 {commit} --staged staged --out dist --beside .");
        run("python3", &[script], &args);
        for own in Target::ALL {
            let prefix = d.join(format!("prefix-{own}"));
            std::fs::create_dir_all(prefix.join("bin")).expect("a prefix");
            let args = format!("xzf dist/spyc-v9.9.9-{own}.tar.gz -C prefix-{own}");
            run("tar", &[], &args);
            for program in ["spyc", "spyc-jar"] {
                std::fs::rename(prefix.join(program), prefix.join("bin").join(program))
                    .expect("install it");
            }
            let targets = targets_dir(&prefix.join("bin/spyc"));
            for other in Target::ALL.into_iter().filter(|t| *t != own) {
                let found = carried(other, &targets).expect("carried");
                assert_eq!(
                    found.build,
                    (OURS.commit.to_string(), format!("{other} time"))
                );
                for (source, which) in [(&found.spyc, "spyc"), (&found.jar, "spyc-jar")] {
                    let built = Source::open(d.join(format!("{other}-{which}"))).expect("built");
                    assert_eq!(source.sha256(), built.sha256(), "{own}'s {other} {which}");
                }
            }
            assert!(carried(own, &targets).is_err(), "its own is beside spyc");
        }
    }

    /// spyc's file is taken while it is the one spyc started from. One an
    /// install renamed into its place or wrote over it, one taken away, and
    /// one spyc can't tell are refused, each saying to restart spyc.
    #[test]
    fn a_spyc_replaced_since_it_started_is_refused() {
        let dir = tempfile::tempdir().expect("a directory");
        let at = dir.path().join("spyc");
        let write = |to: &Path, bytes: &str| {
            crate::fork_lock::write_file(to, bytes).expect("write a spyc");
        };
        let refused = |started: Option<&BinaryStamp>, gone| {
            let failure = running(at.clone(), started).expect_err("another spyc");
            let at = at.clone();
            assert_eq!(failure, Failure::Replaced { at, gone });
            assert!(failure.to_string().contains("restart spyc"), "{failure}");
        };
        write(&at, "this build");
        let started = BinaryStamp::of(&at);
        let source = running(at.clone(), started.as_ref()).expect("this spyc");
        let sha256 = source.sha256().expect("its hash");
        refused(None, false);

        let newer = dir.path().join("spyc.new");
        write(&newer, "that build");
        std::fs::rename(&newer, &at).expect("install it");
        refused(started.as_ref(), false);
        assert_eq!(
            source.sha256(),
            Ok(sha256),
            "the file opened before is sent as it was"
        );

        let started = BinaryStamp::of(&at);
        write(&at, "written over it");
        let old = std::time::SystemTime::UNIX_EPOCH;
        File::options()
            .write(true)
            .open(&at)
            .and_then(|f| f.set_modified(old))
            .expect("another time, however coarse the clock");
        refused(started.as_ref(), false);

        std::fs::remove_file(&at).expect("take it away");
        refused(started.as_ref(), true);
    }
}
