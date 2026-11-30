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
    #[ignore = "red until #1473 (spyc's answer): fix/jar-answer-1473"]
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
}
