//! The store's check of a `spyc-jar` copy, under load (the 3.0 review,
//! C11): a copy whose `build-info` doesn't answer in time may be slow, not
//! broken, and what spyc says of it says so.

// A module of its own, which the jar's source scans read as a test's.
#[cfg(test)]
mod checks {
    use super::super::store;
    use super::super::test_dir::TestDir;

    /// C11, as the owner decided: a store copy whose `build-info` doesn't
    /// answer within the bound falls back to the `spyc-jar` beside spyc, and
    /// the reason names the bound and says the copy may be slow, not broken.
    /// The source here answers at once; its copy in the store never does.
    #[test]
    fn a_store_copy_slow_to_answer_is_said_slow_not_broken() {
        use std::os::unix::fs::PermissionsExt;
        let dir = TestDir::new("jbi");
        let source = dir.path().join("spyc-jar");
        crate::fork_lock::writing(|| std::fs::write(
            &source,
            format!(
                "#!/bin/sh\ncase \"$0\" in */jar-bin/*) exec sleep 3600;; esac\nprintf '%s\\n%s\\n' '{}' '{}'\n",
                store::OURS.commit,
                store::OURS.built
            ),
        ))
        .unwrap();
        std::fs::set_permissions(&source, std::fs::Permissions::from_mode(0o755)).unwrap();
        let outcome = store::install(&dir.path().join("jar-bin"), &source, store::OURS);
        let store::Binary::Beside(at, why) = outcome else {
            panic!("premise: the copy didn't answer and the source did: {outcome:?}");
        };
        assert_eq!(at, source);
        assert!(
            why.contains("within 60 s") && why.contains("slow"),
            "the fallback's reason: {why}"
        );
    }
    /// One start of `true` on a PTY of its own, reaped, as other tests start
    /// their programs.
    fn start_on_a_pty() {
        use portable_pty::{CommandBuilder, PtySize, native_pty_system};
        let pair = native_pty_system()
            .openpty(PtySize::default())
            .expect("open a PTY");
        let mut child =
            crate::fork_lock::forking(|| pair.slave.spawn_command(CommandBuilder::new("true")))
                .expect("start true");
        drop(pair.slave);
        let _ = child.wait();
    }

    /// #1891: the store's copy of the jar runs when `install` checks it,
    /// while other threads start programs. A process forked while the copy is
    /// open for writing holds it open too, and Linux refuses to `exec` a file
    /// open for writing (`ETXTBSY`): `install` then made no entry, and fell
    /// back to the `spyc-jar` beside spyc.
    #[test]
    fn an_entry_installed_while_other_threads_start_programs_is_made() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, Ordering};
        const ROUNDS: usize = 100;
        const STARTERS: usize = 6;
        let source = super::super::test_dir::built_jar();
        let (commit, built) = store::build_info(&source).expect("the built jar's build");
        let build = store::Build {
            commit: &commit,
            built: &built,
        };
        let stop = Arc::new(AtomicBool::new(false));
        let starters: Vec<_> = (0..STARTERS)
            .map(|_| {
                let stop = Arc::clone(&stop);
                std::thread::spawn(move || {
                    while !stop.load(Ordering::Relaxed) {
                        start_on_a_pty();
                    }
                })
            })
            .collect();
        let missed: Vec<String> = (0..ROUNDS)
            .filter_map(|round| {
                let dir = TestDir::new("jbr");
                match store::install(&dir.path().join("jar-bin"), &source, build) {
                    store::Binary::Entry(_) => None,
                    other => Some(format!("install {round}: {other:?}")),
                }
            })
            .collect();
        stop.store(true, Ordering::Relaxed);
        for starter in starters {
            starter.join().expect("a starter thread");
        }
        assert!(
            missed.is_empty(),
            "{} of {ROUNDS} installs made no entry:\n{}",
            missed.len(),
            missed.join("\n")
        );
    }
}
