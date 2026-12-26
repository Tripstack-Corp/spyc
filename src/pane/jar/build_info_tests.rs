//! The store's check of a `spyc-jar` copy, under load: a copy whose
//! `build-info` is slow to answer isn't broken, and is waited for while it
//! runs (#1926).

// A module of its own, which the jar's source scans read as a test's.
#[cfg(test)]
mod checks {
    use super::super::store;
    use super::super::test_dir::TestDir;

    /// #1926: no clock says a `spyc-jar` is broken. A store copy whose
    /// `build-info` runs past the minute it was once given is waited for while
    /// it runs, asked once, and is this session's jar when it answers. Each
    /// run of the copy leaves a line in `runs`.
    #[test]
    fn a_binary_slow_to_answer_is_waited_for_while_it_runs() {
        use std::os::unix::fs::PermissionsExt;
        let dir = TestDir::new("jbi");
        let source = dir.path().join("spyc-jar");
        let runs = dir.path().join("runs");
        crate::fork_lock::write_file(
            &source,
            format!(
                "#!/bin/sh\ncase \"$0\" in */jar-bin/*) echo run >> '{}'; sleep 62;; esac\nprintf '%s\\n%s\\n' '{}' '{}'\n",
                runs.display(),
                store::OURS.commit,
                store::OURS.built
            ),
        )
        .unwrap();
        std::fs::set_permissions(&source, std::fs::Permissions::from_mode(0o755)).unwrap();
        let outcome = store::install(&dir.path().join("jar-bin"), &source, store::OURS);
        assert!(matches!(outcome, store::Binary::Entry(_)), "{outcome:?}");
        assert_eq!(std::fs::read_to_string(&runs).unwrap(), "run\n");
    }

    /// A store copy that fails says so itself: the `spyc-jar` beside spyc is
    /// used, with no wait.
    #[test]
    fn a_store_copy_that_fails_falls_back_to_the_one_beside_spyc() {
        use std::os::unix::fs::PermissionsExt;
        let dir = TestDir::new("jbf");
        let source = dir.path().join("spyc-jar");
        crate::fork_lock::write_file(
            &source,
            format!(
                "#!/bin/sh\ncase \"$0\" in */jar-bin/*) exit 3;; esac\nprintf '%s\\n%s\\n' '{}' '{}'\n",
                store::OURS.commit,
                store::OURS.built
            ),
        )
        .unwrap();
        std::fs::set_permissions(&source, std::fs::Permissions::from_mode(0o755)).unwrap();
        let outcome = store::install(&dir.path().join("jar-bin"), &source, store::OURS);
        let store::Binary::Beside(at, why) = outcome else {
            panic!("the copy failed and the source runs: {outcome:?}");
        };
        assert_eq!(at, source);
        assert!(why.contains("build-info failed"), "{why}");
    }

    /// #1926: a quit ends the wait for a `spyc-jar` that never answers: it is
    /// killed, the one beside spyc isn't tried, and no jar is usable.
    #[test]
    fn a_wait_no_longer_wanted_ends_the_binary_it_waited_for() {
        use rustix::process::{Pid, Signal, WaitOptions, waitpid};
        use std::os::unix::fs::PermissionsExt;
        let dir = TestDir::new("jbq");
        let source = dir.path().join("spyc-jar");
        let runs = dir.path().join("runs");
        crate::fork_lock::write_file(
            &source,
            format!(
                "#!/bin/sh\necho $$ >> '{}'\nexec sleep 3600\n",
                runs.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&source, std::fs::Permissions::from_mode(0o755)).unwrap();
        let ran = || std::fs::read_to_string(&runs).unwrap_or_default();
        let outcome =
            store::install_while(&dir.path().join("jar-bin"), &source, store::OURS, &|| {
                !ran().ends_with('\n')
            });
        assert!(matches!(outcome, store::Binary::None(_)), "{outcome:?}");
        let pids: Vec<i32> = ran().lines().map(|l| l.parse().unwrap()).collect();
        let [pid] = pids[..] else {
            panic!("run once: {pids:?}");
        };
        let mut ended = None;
        crate::patience::until(
            "the binary ends",
            std::time::Duration::from_millis(5),
            || {
                ended = waitpid(Pid::from_raw(pid), WaitOptions::NOHANG).unwrap();
                ended.is_some()
            },
        );
        let (_, status) = ended.unwrap();
        assert_eq!(status.terminating_signal(), Some(Signal::KILL.as_raw()));
    }

    /// One start of `true` on a PTY of its own, reaped, as other tests start
    /// their programs.
    fn start_on_a_pty() {
        use portable_pty::{PtySize, native_pty_system};
        let pair = native_pty_system()
            .openpty(PtySize::default())
            .expect("open a PTY");
        let mut child =
            crate::fork_lock::spawn_on(&*pair.slave, crate::fork_lock::pty_command("true"))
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

    /// #1891: a stand-in jar written while another thread warms a copy of the
    /// jar is written, and the copy warmed. Warming takes a lock of its own and
    /// starts the copy while it holds it; writing a stand-in names this build's
    /// jar, which warms it. Neither may wait on the other for ever, whichever
    /// takes its lock first.
    #[test]
    fn a_stand_in_written_while_another_thread_warms_a_copy_never_waits_for_ever() {
        use std::sync::mpsc;
        const ROUNDS: usize = 40;
        let dir = TestDir::new("jsw");
        let (copies, stand_ins) = (dir.path().join("copies"), dir.path().join("stand-ins"));
        std::fs::create_dir(&copies).expect("a directory for copies");
        std::fs::create_dir(&stand_ins).expect("a directory for stand-ins");
        let source = super::super::test_dir::built_jar();
        let (done, rounds) = mpsc::channel();
        let also_done = done.clone();
        let warmer = std::thread::spawn(move || {
            for round in 0..ROUNDS {
                let copy = copies.join(format!("jar-{round}"));
                crate::fork_lock::copy_program(&source, &copy).expect("copy the jar");
                super::super::warmed(copy);
                let _ = done.send(());
            }
        });
        let writer = std::thread::spawn(move || {
            for round in 0..ROUNDS {
                super::super::test_dir::jar_stand_in(
                    &stand_ins.join(format!("stand-in-{round}")),
                    "SPYC_JAR_SOCKET_CHECK_MS=100",
                );
                let _ = also_done.send(());
            }
        });
        // Each round done is told, so the guard is on one round and not on how
        // long this machine takes to start eighty new programs.
        loop {
            let mut told = None;
            crate::patience::until(
                "one more stand-in written or copy warmed: a wait this long is two locks \
                 taken in opposite orders",
                std::time::Duration::from_millis(5),
                || {
                    told = match rounds.try_recv() {
                        Ok(()) => Some(true),
                        Err(mpsc::TryRecvError::Disconnected) => Some(false),
                        Err(mpsc::TryRecvError::Empty) => None,
                    };
                    told.is_some()
                },
            );
            if told == Some(false) {
                break;
            }
        }
        warmer.join().expect("every copy warmed");
        writer.join().expect("every stand-in written");
    }
}
