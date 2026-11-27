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
    #[ignore = "red until #1456 (fix/gix-user-1456)"]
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
}
