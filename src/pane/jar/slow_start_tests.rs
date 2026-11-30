//! A tab whose program is slow to start (#1473): its jar held at the
//! program's spawn, a debug build's pause point, past a welcome's wait.

// A module of its own, which the jar's source scans read as a test's.
#[cfg(test)]
mod checks {
    use super::super::*;

    /// A `spyc-jar` in `dir` that stops at its program's spawn (a debug
    /// build's `program-spawn` pause point) until a writer opens, then closes,
    /// `dir/program-spawn`.
    fn jar_held_at_program_spawn(dir: &Path) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let fifo = dir.join("program-spawn");
        assert!(
            Command::new("mkfifo")
                .arg(&fifo)
                .status()
                .unwrap()
                .success()
        );
        let held = dir.join("held-jar");
        std::fs::write(
            &held,
            format!(
                "#!/bin/sh\nSPYC_JAR_PAUSE=program-spawn SPYC_JAR_PAUSE_DIR='{}' exec '{}' \"$@\"\n",
                dir.display(),
                built_jar().display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&held, std::fs::Permissions::from_mode(0o755)).unwrap();
        held
    }

    /// #1473: a program slow to start (its jar held at the program's spawn past
    /// a welcome's wait, as macOS's first-run check of a new executable or a
    /// loaded machine holds it) runs in its jar, and its tab waits for it on the
    /// one connection spyc made: the tab isn't failed, nor its jar ended.
    #[test]
    fn a_program_slow_to_start_runs_and_its_tab_waits_for_it() {
        let dir = short_dir();
        let place = place_in(dir.path(), jar_held_at_program_spawn(dir.path()));
        let mark = dir.path().join("ran");
        let started = {
            let mark = mark.clone();
            std::thread::spawn(move || spawn_marking(&place, &mark).map_err(|e| format!("{e:#}")))
        };
        let fifo = dir.path().join("program-spawn");
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(std::fs::OpenOptions::new().write(true).open(&fifo));
        });
        let held = rx
            .recv_timeout(Duration::from_secs(20))
            .expect("premise: the jar stopped at its program's spawn");
        // Held past a welcome's wait (`WELCOME_WAIT`, 5 s), the start waits on.
        let held_until = Instant::now() + Duration::from_secs(7);
        while Instant::now() < held_until && !started.is_finished() {
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(
            !started.is_finished(),
            "the tab's start ended while its jar was held: {:?}",
            started.join().unwrap().err()
        );
        drop(held);
        let host = started.join().unwrap();
        assert!(host.is_ok(), "the tab failed: {:?}", host.as_ref().err());
        let until = Instant::now() + Duration::from_secs(20);
        while !mark.exists() {
            assert!(Instant::now() < until, "its program never ran");
            std::thread::sleep(Duration::from_millis(50));
        }
        if let Ok(mut host) = host {
            host.shutdown(END);
        }
    }

    /// A `spyc-jar` in `dir` slow to start, as a loaded machine or macOS's
    /// first-run check of a new binary makes it: it runs, but starts the jar,
    /// and binds its socket, only once `dir/go` is there.
    fn jar_slow_to_start(dir: &Path) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let slow = dir.join("slow-jar");
        std::fs::write(
            &slow,
            format!(
                "#!/bin/sh\nwhile [ ! -e '{go}' ]; do [ -d '{dir}' ] || exit 1; sleep 0.05; done\nexec '{jar}' \"$@\"\n",
                go = dir.join("go").display(),
                dir = dir.display(),
                jar = built_jar().display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&slow, std::fs::Permissions::from_mode(0o755)).unwrap();
        slow
    }

    /// #1473, refuter round 4 (D4): a jar slower to start than its own hold for
    /// spyc (3 s here; its socket not bound for 9 s) is waited for while it
    /// runs, never failed on time alone, and its program then runs.
    #[test]
    #[ignore = "red until #1473 D4 (no time bound before the hello): fix/jar-answer-1473"]
    fn a_jar_slower_to_start_than_its_hold_is_waited_for() {
        let dir = short_dir();
        let mut place = place_in(dir.path(), jar_slow_to_start(dir.path()));
        place.hold = Duration::from_secs(3);
        let mark = dir.path().join("ran");
        let started = {
            let mark = mark.clone();
            std::thread::spawn(move || spawn_marking(&place, &mark).map_err(|e| format!("{e:#}")))
        };
        // Three times the hold before the jar binds its socket, the start waits on.
        let held_until = Instant::now() + Duration::from_secs(9);
        while Instant::now() < held_until && !started.is_finished() {
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(
            !started.is_finished(),
            "the tab's start ended while its jar was starting: {:?}",
            started.join().unwrap().err()
        );
        std::fs::write(dir.path().join("go"), "").unwrap();
        let host = started.join().unwrap();
        assert!(host.is_ok(), "the tab failed: {:?}", host.as_ref().err());
        let until = Instant::now() + Duration::from_secs(20);
        while !mark.exists() {
            assert!(Instant::now() < until, "its program never ran");
            std::thread::sleep(Duration::from_millis(50));
        }
        if let Ok(mut host) = host {
            host.shutdown(END);
        }
    }

    /// #1473, refuter round 4: a jar that dies while its program is slow to
    /// start ends the tab's wait: the start fails, and nothing ran.
    #[test]
    fn a_jar_that_dies_while_its_program_starts_fails_the_tab() {
        use std::os::unix::fs::PermissionsExt;
        let dir = short_dir();
        let held_jar = jar_held_at_program_spawn(dir.path());
        let wrapper = dir.path().join("pid-jar");
        std::fs::write(
            &wrapper,
            format!(
                "#!/bin/sh\necho $$ > '{}'\nexec '{}' \"$@\"\n",
                dir.path().join("jarpid").display(),
                held_jar.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o755)).unwrap();
        let place = place_in(dir.path(), wrapper);
        let mark = dir.path().join("ran");
        let (tx, rx) = mpsc::channel();
        {
            let mark = mark.clone();
            std::thread::spawn(move || {
                let r = spawn_marking(&place, &mark)
                    .map(|mut h| h.shutdown(END))
                    .map_err(|e| format!("{e:#}"));
                let _ = tx.send(r);
            });
        }
        let fifo = dir.path().join("program-spawn");
        let (htx, hrx) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = htx.send(std::fs::OpenOptions::new().write(true).open(&fifo));
        });
        let held = hrx
            .recv_timeout(Duration::from_secs(20))
            .expect("premise: the jar stopped at its program's spawn");
        let pid: i32 = std::fs::read_to_string(dir.path().join("jarpid"))
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        rustix::process::kill_process(
            rustix::process::Pid::from_raw(pid).unwrap(),
            rustix::process::Signal::KILL,
        )
        .unwrap();
        let got = rx
            .recv_timeout(Duration::from_secs(30))
            .expect("the tab still waits on a jar that died");
        drop(held);
        assert!(got.is_err(), "a tab whose jar died landed: {got:?}");
        assert!(!mark.exists(), "its program ran");
    }
}
