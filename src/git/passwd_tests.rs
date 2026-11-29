//! Several threads open a repository at once whose configuration names a
//! path under another user's home, `~name/` (#1456). gix looks that home up
//! with `getpwnam`, and musl's `getpwnam` shares one buffer between its
//! callers, so two lookups at once can crash spyc. The opens run in a copy of
//! the test binary, so a crash fails this test and nothing else.

/// Built only for musl, the one target whose `getpwnam` crashes this way.
#[cfg(target_env = "musl")]
mod musl {
    use std::path::Path;
    use std::sync::{Arc, Barrier};

    /// Set in the copy of the test binary that runs the opens, naming the
    /// repository.
    const CHILD: &str = "SPYC_TEST_GIX_USER_LOOKUPS";

    /// How many threads open the repository together, how many times each
    /// does, and how many copies of the test binary run them.
    const THREADS: usize = 16;
    const OPENS: usize = 200;
    const ROUNDS: usize = 6;

    /// Run by [`repositories_opened_together_whose_config_names_a_users_home`]
    /// in a copy of the test binary: every thread waits at one barrier, then
    /// opens the repository.
    #[test]
    #[ignore = "run in a process of its own"]
    fn opens_together_of_a_repository_naming_a_users_home() {
        let Some(root) = std::env::var_os(CHILD) else {
            return;
        };
        let together = Arc::new(Barrier::new(THREADS));
        let threads: Vec<_> = (0..THREADS)
            .map(|_| {
                let together = Arc::clone(&together);
                let root = std::path::PathBuf::from(&root);
                std::thread::spawn(move || {
                    together.wait();
                    for _ in 0..OPENS {
                        assert!(crate::git::discovery::gitdir(&root).is_some());
                    }
                })
            })
            .collect();
        for thread in threads {
            thread.join().expect("a thread of opens");
        }
    }

    /// #1456: a repository whose configuration includes a file under a
    /// user's home by name, opened from several threads at once, opens each
    /// time, and spyc lives.
    ///
    /// The evidence, not the protection: a pass is probabilistic, since the
    /// lookups only sometimes overlap. A green run proves nothing about a
    /// broken tree.
    #[test]
    #[ignore = "red until #1456 (fix/gix-user-paths-1456)"]
    fn repositories_opened_together_whose_config_names_a_users_home() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        crate::git::test_support::run_git(root, &["init", "-q"]);
        let user = uzers::get_current_username().expect("this user has a name");
        let config = root.join(".git/config");
        let mut text = std::fs::read_to_string(&config).unwrap();
        text.push_str(&format!(
            "[include]\n\tpath = ~{}/spyc-test-no-such-include\n",
            user.to_string_lossy()
        ));
        std::fs::write(&config, text).unwrap();
        assert!(
            crate::git::discovery::gitdir(Path::new(root)).is_some(),
            "premise: the repository opens"
        );
        for round in 1..=ROUNDS {
            let out = std::process::Command::new(std::env::current_exe().expect("the test binary"))
                .args([
                    "--exact",
                    "git::passwd_tests::musl::opens_together_of_a_repository_naming_a_users_home",
                    "--ignored",
                    "--nocapture",
                    "--test-threads=1",
                ])
                .env(CHILD, root)
                .output()
                .expect("run the copy of the test binary");
            let said = format!(
                "{}{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            );
            assert!(
                out.status.success() && said.contains("1 passed"),
                "round {round}: {THREADS} threads opening it {OPENS} times each: {:?}\n{said}",
                out.status
            );
        }
    }

    /// Run by [`gix_looks_users_up_from_several_threads_at_once`] in a copy
    /// of the test binary: every thread waits at one barrier, then looks this
    /// user's home up through the function gix gives every `~name/` path.
    #[test]
    #[ignore = "run in a process of its own"]
    fn user_lookups_together() {
        let Some(user) = std::env::var_os(CHILD) else {
            return;
        };
        let user = user.to_string_lossy().into_owned();
        let together = Arc::new(Barrier::new(THREADS));
        let threads: Vec<_> = (0..THREADS)
            .map(|_| {
                let together = Arc::clone(&together);
                let user = user.clone();
                std::thread::spawn(move || {
                    together.wait();
                    for _ in 0..LOOKUPS {
                        assert!(gix::config::path::interpolate::home_for_user(&user).is_some());
                    }
                })
            })
            .collect();
        for thread in threads {
            thread.join().expect("a thread of lookups");
        }
    }

    /// How many lookups each thread makes.
    const LOOKUPS: usize = 2000;

    /// #1456, at its source: gix looks every `~name/` path up through one
    /// function, as it opens a repository (`include.path`, `includeIf`,
    /// `safe.directory`) and as it reads one later (`core.excludesFile`,
    /// `core.attributesFile`). That function, called from several threads at
    /// once, answers every time, and spyc lives.
    ///
    /// The evidence, not the protection: a pass is probabilistic.
    /// [`super::the_build_uses_gix_config_value_patched_to_getpwnam_r`] is
    /// what holds the fix in place.
    #[test]
    #[ignore = "red until #1456 (fix/gix-user-paths-1456)"]
    fn gix_looks_users_up_from_several_threads_at_once() {
        let user = uzers::get_current_username().expect("this user has a name");
        for round in 1..=ROUNDS {
            let out = std::process::Command::new(std::env::current_exe().expect("the test binary"))
                .args([
                    "--exact",
                    "git::passwd_tests::musl::user_lookups_together",
                    "--ignored",
                    "--nocapture",
                    "--test-threads=1",
                ])
                .env(CHILD, &user)
                .output()
                .expect("run the copy of the test binary");
            let said = format!(
                "{}{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            );
            assert!(
                out.status.success() && said.contains("1 passed"),
                "round {round}: {THREADS} threads looking a user up {LOOKUPS} times each: {:?}\n{said}",
                out.status
            );
        }
    }
}

/// #1456's other half: gix-config-value, patched in the tree to look a user
/// up with `getpwnam_r`, is the one the build uses. Cargo.lock names it with
/// no registry source (a `[patch]` path), at the version the patched copy
/// carries, and the copy's lookup is `getpwnam_r`. Fails when the patch is
/// gone, unused (gix moved to another version), or reverted.
#[test]
#[ignore = "red until #1456 (fix/gix-user-paths-1456)"]
fn the_build_uses_gix_config_value_patched_to_getpwnam_r() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let lock = std::fs::read_to_string(root.join("Cargo.lock")).unwrap();
    let entry = lock
        .split("[[package]]")
        .find(|p| p.contains("name = \"gix-config-value\""))
        .expect("premise: Cargo.lock has gix-config-value");
    assert!(
        !entry.contains("source ="),
        "gix-config-value comes from the registry, not the patched copy: {entry}"
    );
    let copy = root.join("vendor/gix-config-value");
    let manifest = std::fs::read_to_string(copy.join("Cargo.toml"))
        .expect("the patched copy of gix-config-value is in the tree");
    let version = entry
        .lines()
        .find_map(|l| l.strip_prefix("version = "))
        .expect("a version in Cargo.lock");
    assert!(
        manifest.contains(&format!("version = {version}")),
        "the patched copy is the version Cargo.lock pins ({version})"
    );
    let path = std::fs::read_to_string(copy.join("src/path.rs")).unwrap();
    assert!(
        path.contains("libc::getpwnam_r(") && !path.contains("libc::getpwnam("),
        "the patched copy looks a user up with getpwnam_r only"
    );
}

/// The patched copy's `path.rs` is upstream's as merged in
/// GitoxideLabs/gitoxide#3259 (f9afa54e), byte for byte: the lookup its
/// maintainers reviewed, which gives up at a 1 MiB buffer where a backend
/// answers `ERANGE` whatever the size. Goes with `vendor/gix-config-value`.
#[test]
#[ignore = "red until fix/gix-user-paths-1456"]
fn the_patched_path_rs_is_upstreams_as_merged() {
    use sha2::{Digest, Sha256};
    use std::fmt::Write;
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("vendor/gix-config-value/src/path.rs");
    let bytes = std::fs::read(&path).expect("the patched copy of gix-config-value is in the tree");
    let digest = Sha256::digest(&bytes)
        .iter()
        .fold(String::new(), |mut s, b| {
            let _ = write!(s, "{b:02x}");
            s
        });
    assert_eq!(
        digest,
        "cb44a413c0f52f1d31905d4d629c13d9aa45ec257287f2285cc96fb2a1bed304",
        "{} isn't gix-config-value/src/path.rs as GitoxideLabs/gitoxide f9afa54e has it",
        path.display()
    );
}
