//! A git configuration may name a path under a user's home, `~name/…`
//! (#1456). gix looks that home up in the password database, on whichever
//! thread reads the path: the one that opens a repository (`include.path`,
//! `includeIf`, `safe.directory`, `core.worktree`), the one that asks an open
//! one what it ignores (`core.excludesFile`, `core.attributesFile`), and
//! gix's own threads, which open each submodule during a status walk. gix gives
//! every one of them to one function of gix-config-value's, which called
//! `getpwnam`: its answer lies in a buffer every caller shares, so two lookups
//! at once crashed spyc on musl, the release build's libc. The lookups run in a
//! copy of the test binary, so a crash fails a test here and nothing else.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Barrier;

use uzers::os::unix::UserExt;

use crate::fork_lock::Fork;

/// Set in the copy of the test binary that runs a case: the repository to
/// open, or the user to look up.
const CASE: &str = "SPYC_TEST_USER_LOOKUPS";
/// How many threads look users up together, how often each does, and how many
/// copies of the test binary do it.
const THREADS: usize = 16;
const OPENS: usize = 200;
const LOOKUPS: usize = 2000;
const ROUNDS: usize = 6;

/// This user's name and home, as the password database has them.
fn this_user() -> (String, PathBuf) {
    let user = uzers::get_user_by_uid(uzers::get_current_uid()).expect("this user is listed");
    let name = user.name().to_str().expect("a name in UTF-8");
    (name.to_string(), user.home_dir().to_path_buf())
}

/// `path` written as one under this user's home, by name: up from the home to
/// `/`, then down. Nothing is written to the home.
fn by_user_name(path: &Path) -> String {
    let (name, home) = this_user();
    let home = home.canonicalize().expect("this user's home is there");
    let up = "../".repeat(home.components().count() - 1);
    let path = path.canonicalize().expect("the path is there");
    format!(
        "~{name}/{up}{}",
        path.display().to_string().trim_start_matches('/')
    )
}

/// A repository whose configuration includes a file named by
/// [`by_user_name`], which sets `probe.seen`.
fn repository_with_a_users_include() -> tempfile::TempDir {
    let tmp = tempfile::tempdir().expect("a directory");
    let root = tmp.path();
    crate::git::test_support::run_git(root, &["init", "-q"]);
    let included = root.join("included");
    std::fs::write(&included, "[probe]\n\tseen = yes\n").expect("write the included file");
    let config = root.join(".git/config");
    let start = std::fs::read_to_string(&config).expect("read the configuration");
    let text = format!("{start}[include]\n\tpath = {}\n", by_user_name(&included));
    std::fs::write(&config, text).expect("write the configuration");
    tmp
}

/// Whether an open of the repository at `root` reads its included file.
fn reads_the_include(root: &Path) -> bool {
    let repo = gix::open(root).expect("open the repository");
    repo.config_snapshot().boolean("probe.seen") == Some(true)
}

/// Run `case`, an ignored test of this module, over `with` in [`ROUNDS`]
/// copies of the test binary, one after another.
fn in_processes_of_their_own(case: &str, with: &std::ffi::OsStr) {
    for round in 1..=ROUNDS {
        let out = Command::new(std::env::current_exe().expect("the test binary"))
            .args([
                "--exact",
                &format!("git::lookup_tests::{case}"),
                "--ignored",
                "--nocapture",
                "--test-threads=1",
            ])
            .env(CASE, with)
            .fork_output()
            .expect("run the case in a process of its own");
        let said = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(
            out.status.success() && said.contains("1 passed"),
            "{case}, round {round}, {THREADS} threads: {}\n{said}",
            out.status
        );
    }
}

/// Run `look` `times` times in each of [`THREADS`] threads, all let go
/// together.
fn together(times: usize, look: impl Fn() + Sync) {
    let start = Barrier::new(THREADS);
    std::thread::scope(|s| {
        for _ in 0..THREADS {
            s.spawn(|| {
                start.wait();
                for _ in 0..times {
                    look();
                }
            });
        }
    });
}

/// An include under a user's home, by name, is read.
#[test]
fn an_include_under_a_users_home_is_read() {
    let repo = repository_with_a_users_include();
    assert!(reads_the_include(repo.path()));
}

/// Run by [`repositories_opened_together_each_read_a_users_include`].
#[test]
#[ignore = "run in a process of its own"]
fn opens_together() {
    let Some(root) = std::env::var_os(CASE) else {
        return;
    };
    let root = PathBuf::from(root);
    together(OPENS, || {
        assert!(reads_the_include(&root), "an open missed the include");
    });
}

/// #1456: a repository whose configuration includes a file under a user's
/// home, opened from several threads at once, opens and reads that file each
/// time, and spyc lives. On musl it crashed. A pass alone proves little, since
/// lookups only sometimes meet, and on macOS each thread has a buffer of its
/// own: [`the_build_looks_users_up_with_getpwnam_r`] holds the fix.
#[test]
fn repositories_opened_together_each_read_a_users_include() {
    let repo = repository_with_a_users_include();
    in_processes_of_their_own("opens_together", repo.path().as_os_str());
}

/// Run by [`gix_looks_users_up_from_several_threads_at_once`].
#[test]
#[ignore = "run in a process of its own"]
fn lookups_together() {
    let Some(user) = std::env::var_os(CASE) else {
        return;
    };
    let user = user.to_str().expect("a name in UTF-8");
    let (_, home) = this_user();
    together(LOOKUPS, || {
        let found = gix::config::path::interpolate::home_for_user(user);
        assert_eq!(found.as_deref(), Some(home.as_path()));
    });
}

/// #1456 at its source: the one function gix gives every `~name/` path to
/// answers right each time when several threads call it at once.
#[test]
fn gix_looks_users_up_from_several_threads_at_once() {
    in_processes_of_their_own("lookups_together", this_user().0.as_ref());
}

/// The fix, held on every platform: the gix-config-value this build uses is
/// the copy in `vendor/`, and it looks a user up with `getpwnam_r`. Cargo.lock
/// names the copy with no registry source, at the version the copy carries, so
/// this fails when the `[patch]` is gone or goes unused, as it does once gix
/// moves to another version.
#[test]
fn the_build_looks_users_up_with_getpwnam_r() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let lock = std::fs::read_to_string(root.join("Cargo.lock")).expect("read Cargo.lock");
    // Once gix has moved on, Cargo.lock lists the copy again, as unused.
    let (used, _) = lock.split_once("[[patch.unused]]").unwrap_or((&lock, ""));
    let entries: Vec<&str> = used
        .split("[[package]]")
        .filter(|p| p.contains("\nname = \"gix-config-value\"\n"))
        .collect();
    let [entry] = entries[..] else {
        panic!("one gix-config-value in Cargo.lock, not {entries:?}");
    };
    assert!(
        !entry.contains("\nsource ="),
        "gix-config-value comes from the registry, not from vendor/. If that version has \
         GitoxideLabs/gitoxide#3259 (0.21.2 doesn't), drop the copy, its [patch] and this \
         test; if not, move the copy to it: {entry}"
    );
    let version = entry
        .lines()
        .find(|l| l.starts_with("version = "))
        .expect("a version in Cargo.lock");
    let copy = root.join("vendor/gix-config-value");
    let read = |file: &str| std::fs::read_to_string(copy.join(file)).expect("read the copy");
    assert!(
        read("Cargo.toml").lines().any(|l| l == version),
        "the copy isn't the version Cargo.lock pins: {version}"
    );
    let path = read("src/path.rs");
    assert!(
        path.contains("libc::getpwnam_r(") && !path.contains("libc::getpwnam("),
        "the copy looks a user up with getpwnam_r alone"
    );
}

/// The copy's `path.rs` is upstream's as merged in GitoxideLabs/gitoxide#3259
/// (f9afa54ef7), byte for byte: the lookup its maintainers reviewed.
#[test]
fn the_copys_lookup_is_upstreams_as_merged() {
    use sha2::{Digest, Sha256};
    use std::fmt::Write;
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("vendor/gix-config-value/src/path.rs");
    let bytes = std::fs::read(path).expect("read the copy");
    let digest = Sha256::digest(&bytes);
    let hex = digest.iter().fold(String::new(), |mut s, b| {
        let _ = write!(s, "{b:02x}");
        s
    });
    assert_eq!(
        hex,
        "cb44a413c0f52f1d31905d4d629c13d9aa45ec257287f2285cc96fb2a1bed304"
    );
}
