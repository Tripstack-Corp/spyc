//! A tab whose program is slow to start (#1473): its jar held at the
//! program's spawn, a debug build's pause point, past a welcome's wait. And a
//! take-back's start once it is done (#2134).

// A module of its own, which the jar's source scans read as a test's.
#[cfg(test)]
mod checks {
    use super::super::*;
    use crate::fork_lock::Fork;

    /// A `spyc-jar` in `dir` that stops at its program's spawn (a debug
    /// build's `program-spawn` pause point) until a `Gate` opens
    /// `dir/program-spawn`, then drops.
    fn jar_held_at_program_spawn(dir: &Path) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let fifo = dir.join("program-spawn");
        assert!(
            std::process::Command::new("mkfifo")
                .arg(&fifo)
                .fork_status()
                .unwrap()
                .success()
        );
        let held = dir.join("held-jar");
        crate::fork_lock::write_file(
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
        let opening = fifo.clone();
        std::thread::spawn(move || {
            let _ = tx.send(spyc_jar::pause::Gate::open(&opening));
        });
        spyc_jar::patience::install_hang_sampler();
        let held = rx
            .recv_timeout(crate::patience::HANG_GUARD)
            .expect("hang guard, not a verdict: the jar never stopped at its program's spawn");
        // Held past a welcome's wait (`WELCOME_WAIT`, 5 s), the start waits on.
        // A hold, not a verdict: a sleep lasts at least this long, so the start
        // has outlasted a welcome's wait however loaded the machine.
        std::thread::sleep(Duration::from_secs(7));
        assert!(
            !started.is_finished(),
            "the tab's start ended while its jar was held: {:?}",
            started.join().unwrap().err()
        );
        let _copy = super::super::test_dir::HeldElsewhere::hold(&fifo);
        drop(held);
        crate::patience::until("the start to end", Duration::from_millis(50), || {
            started.is_finished()
        });
        let host = started.join().unwrap();
        assert!(host.is_ok(), "the tab failed: {:?}", host.as_ref().err());
        crate::patience::until("its program to run", Duration::from_millis(50), || {
            mark.exists()
        });
        if let Ok(mut host) = host {
            host.shutdown(END);
        }
    }

    /// #1473: a jar killed after spyc's hello reached it (held at its
    /// program's spawn, which it may have started) fails its tab as a jar that
    /// ended unwelcomed, so the tab reads `[jar lost]`, never `[not started]`:
    /// its connection closes before its exit is collected, and the close
    /// counts. Twelve times, as the race between the two isn't one a single
    /// run shows.
    #[test]
    fn a_jar_killed_after_the_hello_is_unwelcomed_every_time() {
        use std::os::unix::fs::PermissionsExt;
        let mut said = Vec::new();
        for _ in 0..12 {
            let dir = short_dir();
            let held_jar = jar_held_at_program_spawn(dir.path());
            let wrapper = dir.path().join("pid-jar");
            crate::fork_lock::write_file(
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
            let started = std::thread::spawn(move || spawn_marking(&place, &mark));
            let fifo = dir.path().join("program-spawn");
            let (tx, rx) = mpsc::channel();
            std::thread::spawn(move || {
                let _ = tx.send(std::fs::OpenOptions::new().write(true).open(&fifo));
            });
            spyc_jar::patience::install_hang_sampler();
            let held = rx
                .recv_timeout(HANG_GUARD)
                .expect("hang guard, not a verdict: the jar never stopped at its program's spawn");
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
            let got = started.join().unwrap();
            drop(held);
            said.push(match got {
                Ok(mut host) => {
                    host.shutdown(END);
                    "landed".to_string()
                }
                Err(e) if e.downcast_ref::<Unwelcomed>().is_some() => "unwelcomed".to_string(),
                Err(e) => format!("other: {e:#}"),
            });
        }
        assert!(said.iter().all(|s| s == "unwelcomed"), "{said:#?}");
    }

    /// Only a read that met the connection's end counts as a jar ending after
    /// its hello: a connect that never reached it, and a refusal, are what
    /// they were.
    #[test]
    fn only_a_close_after_the_hello_is_the_jar_ending() {
        let closed = anyhow::Error::from(std::io::Error::from(std::io::ErrorKind::UnexpectedEof));
        assert!(super::super::super::closed_after_hello(&closed));
        let reset = anyhow::Error::from(std::io::Error::from(std::io::ErrorKind::ConnectionReset))
            .context("start a jar");
        assert!(super::super::super::closed_after_hello(&reset));
        let no_hello = anyhow::anyhow!("connect /x.sock: Connection refused (os error 61)");
        assert!(!super::super::super::closed_after_hello(&no_hello));
        let refused = anyhow::Error::from(spyc_jar::client::Refusal {
            reason: spyc_jar::proto::reason::OWNER_PRESENT,
            why: "the jar already has an owner".into(),
        });
        assert!(!super::super::super::closed_after_hello(&refused));
    }

    /// A `spyc-jar` in `dir` slow to start, as a loaded machine or macOS's
    /// first-run check of a new binary makes it: it runs, but starts the jar,
    /// and binds its socket, only once `dir/go` is there.
    fn jar_slow_to_start(dir: &Path) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let slow = dir.join("slow-jar");
        crate::fork_lock::write_file(
            &slow,
            crate::test_programs::gated_jar(None, &dir.join("go"), &built_jar()),
        )
        .unwrap();
        std::fs::set_permissions(&slow, std::fs::Permissions::from_mode(0o755)).unwrap();
        slow
    }

    /// #1473: a jar slower to start than its own hold for spyc (3 s here; its
    /// socket not bound for 9 s) is waited for while it runs, never failed on
    /// time alone, and its program then runs.
    #[test]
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
        // A hold, not a verdict: a sleep lasts at least this long, so the start
        // has outlasted its hold however loaded the machine.
        std::thread::sleep(Duration::from_secs(9));
        assert!(
            !started.is_finished(),
            "the tab's start ended while its jar was starting: {:?}",
            started.join().unwrap().err()
        );
        std::fs::write(dir.path().join("go"), "").unwrap();
        let host = started.join().unwrap();
        assert!(host.is_ok(), "the tab failed: {:?}", host.as_ref().err());
        crate::patience::until("its program to run", Duration::from_millis(50), || {
            mark.exists()
        });
        if let Ok(mut host) = host {
            host.shutdown(END);
        }
    }

    /// A datagram socket at the socket `place` gives the tab these tests
    /// start, put there while its jar, slow to start, runs without a socket
    /// of its own: every connection to it fails, as one to a jar whose backlog
    /// is full does on macOS, though the jar's process is alive.
    fn unreachable_at(place: &Place, began: &Path) -> (std::os::unix::net::UnixDatagram, PathBuf) {
        crate::patience::until("the jar's process", Duration::from_millis(20), || {
            began.exists()
        });
        let socket = place.socket(TAB);
        let refusing = std::os::unix::net::UnixDatagram::bind(&socket).unwrap();
        assert!(
            UnixStream::connect(&socket).is_err(),
            "premise: no connection reaches the jar"
        );
        (refusing, socket)
    }

    /// The tab `spawn_marking` starts.
    const TAB: &str = "0123456789abcdef";

    /// A `spyc-jar` in `dir` that notes in `dir/began` that its process runs,
    /// and starts the jar only once `dir/go` is there.
    fn jar_whose_process_waits(dir: &Path) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let waits = dir.join("waiting-jar");
        crate::fork_lock::write_file(
            &waits,
            crate::test_programs::gated_jar(
                Some(&dir.join("began")),
                &dir.join("go"),
                &built_jar(),
            ),
        )
        .unwrap();
        std::fs::set_permissions(&waits, std::fs::Permissions::from_mode(0o755)).unwrap();
        waits
    }

    /// #1924: a jar spyc can't reach for longer than its hold (3 s here), its
    /// socket there and its process alive, is tried again until it answers:
    /// never ended by the spyc that started it on time alone.
    #[test]
    fn a_jar_not_reached_within_its_hold_is_tried_again_not_ended() {
        let dir = short_dir();
        let mut place = place_in(dir.path(), jar_whose_process_waits(dir.path()));
        place.hold = Duration::from_secs(3);
        let mark = dir.path().join("ran");
        let started = {
            let (place, mark) = (place.clone(), mark.clone());
            std::thread::spawn(move || spawn_marking(&place, &mark).map_err(|e| format!("{e:#}")))
        };
        let (refusing, socket) = unreachable_at(&place, &dir.path().join("began"));
        // Three times the hold with no connection made, the start tries on. A
        // hold, not a verdict: a sleep lasts at least this long, so the start
        // has outlasted its hold however loaded the machine.
        std::thread::sleep(Duration::from_secs(9));
        assert!(
            !started.is_finished(),
            "the tab's start ended while its jar's process ran: {:?}",
            started.join().unwrap().err()
        );
        drop(refusing);
        std::fs::remove_file(&socket).unwrap();
        std::fs::write(dir.path().join("go"), "").unwrap();
        let host = started.join().unwrap();
        assert!(host.is_ok(), "the tab failed: {:?}", host.as_ref().err());
        crate::patience::until("its program to run", Duration::from_millis(50), || {
            mark.exists()
        });
        if let Ok(mut host) = host {
            host.shutdown(END);
        }
    }

    /// The other end of #1924's wait: a tab closed while its jar can't be
    /// reached wants it no longer, and its start ends, long before its hold (an
    /// hour here).
    #[test]
    fn a_tab_closed_while_its_jar_cant_be_reached_ends_its_start() {
        let dir = short_dir();
        let mut place = place_in(dir.path(), jar_whose_process_waits(dir.path()));
        place.hold = Duration::from_secs(3600);
        let (stand_in, watch) = super::super::super::starting_watched("", None, (24, 80));
        let spec = Spec {
            place: place.clone(),
            name: TAB.into(),
            adopt: None,
            adopt_process: None,
            retake: false,
            only_back: false,
            after_quit: None,
            replay_from: None,
            exit_linger: None,
            watch: Some(watch),
            info: Vec::new(),
        };
        let cwd = dir.path().to_path_buf();
        let started = std::thread::spawn(move || {
            let earlier = crate::pane::earlier::Earlier::None;
            let forget = crate::pane::earlier::Forget::default();
            let argv = ["/bin/cat".to_string()];
            super::super::super::spawn(&spec, "cat", &argv, &cwd, (24, 80), &[], (earlier, &forget))
                .map(|_| ())
                .map_err(|e| format!("{e:#}"))
        });
        let _refusing = unreachable_at(&place, &dir.path().join("began"));
        assert!(!started.is_finished(), "premise: the start waits on");
        drop(stand_in);
        crate::patience::until(
            "a closed tab's start to end",
            Duration::from_millis(50),
            || started.is_finished(),
        );
        let ended = started.join().unwrap();
        assert!(ended.is_err(), "a closed tab's jar landed: {ended:?}");
    }

    /// #2563: a start says that it has begun nothing no longer once it goes to
    /// its jar, even one that gets no further than its place.
    #[test]
    fn a_start_that_goes_to_its_jar_has_begun() {
        let dir = short_dir();
        let mut place = place_in(dir.path(), built_jar());
        let in_the_way = dir.path().join("in-the-way");
        std::fs::write(&in_the_way, "").unwrap();
        place.dirs = vec![in_the_way];
        let spec = Spec {
            place,
            name: TAB.into(),
            adopt: None,
            adopt_process: None,
            retake: false,
            only_back: false,
            after_quit: None,
            replay_from: None,
            exit_linger: None,
            watch: None,
            info: Vec::new(),
        };
        let earlier = crate::pane::earlier::Earlier::None;
        let forget = crate::pane::earlier::Forget::default();
        forget.asks(dir.path().join("j.sock"));
        forget.goes_by(earlier);
        assert!(forget.begun_nothing(), "premise");
        let argv = ["/bin/cat".to_string()];
        let started = super::super::super::spawn(
            &spec,
            "cat",
            &argv,
            dir.path(),
            (24, 80),
            &[],
            (earlier, &forget),
        );
        let e = started.map(|_| ()).expect_err("no place for a jar");
        assert!(format!("{e:#}").contains("no place"), "premise: {e:#}");
        assert!(!forget.begun_nothing());
    }

    /// #1473: a jar that dies while its program is slow to start ends the
    /// tab's wait: the start fails, and nothing ran.
    #[test]
    fn a_jar_that_dies_while_its_program_starts_fails_the_tab() {
        use std::os::unix::fs::PermissionsExt;
        let dir = short_dir();
        let held_jar = jar_held_at_program_spawn(dir.path());
        let wrapper = dir.path().join("pid-jar");
        crate::fork_lock::write_file(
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
        spyc_jar::patience::install_hang_sampler();
        let held = hrx
            .recv_timeout(HANG_GUARD)
            .expect("hang guard, not a verdict: the jar never stopped at its program's spawn");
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
        spyc_jar::patience::install_hang_sampler();
        let got = rx
            .recv_timeout(HANG_GUARD)
            .expect("hang guard, not a verdict: the tab still waits on a jar that died");
        drop(held);
        assert!(got.is_err(), "a tab whose jar died landed: {got:?}");
        assert!(!mark.exists(), "its program ran");
    }

    /// #2134: a take-back leaves its program running only while it is under
    /// way. The pane made, the program is the tab's: one dropped later in a
    /// panic spyc outlives, as by a worker closing the tab, ends it.
    #[test]
    fn a_tab_taken_back_is_ended_by_a_later_panic_as_any_other() {
        let dir = short_dir();
        let place = place_in(dir.path(), built_jar());
        let first = pane_in(&place, "cat", dir.path(), None);
        first.host.sever_jar();
        drop(first);
        // The tab `pane_in` names, not this module's `TAB`.
        let socket = place.socket(super::super::TAB);
        let second = pane_in(&place, "cat", dir.path(), Some(socket));
        assert!(second.adopted(), "premise: the running jar was taken back");
        let program = second.process_id().expect("premise: its program's pid");
        let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
            let _pane = second;
            panic!("a bug in a worker, the pane held");
        }));
        assert!(caught.is_err(), "premise: the panic was caught");
        waited_for("the tab's program to end", || {
            !crate::running::runs(program)
        });
    }
}
