//! #1602: an exit is acknowledged by the connection it was sent to, its
//! connection ending as the jar writes to it. A discard closes its connection
//! right after it acknowledges the exit, and the jar's writer, finding it
//! gone, stops: the lease stays until the reader reaches the end of what the
//! owner sent, the acknowledgement among it.

// A module of its own, which the jar's source scans read as a test's.
#[cfg(test)]
mod checks {
    use super::super::*;
    use crate::fork_lock::Fork;

    /// A `spyc-jar` in `dir` that stops at the debug pause points `points`
    /// (comma-separated) once a FIFO of that name is there.
    fn paused_jar(dir: &Path, points: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let jar = dir.join("paused-jar");
        crate::fork_lock::write_file(
            &jar,
            format!(
                "#!/bin/sh\nSPYC_JAR_PAUSE={points} SPYC_JAR_PAUSE_DIR='{}' exec '{}' \"$@\"\n",
                dir.display(),
                built_jar().display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&jar, std::fs::Permissions::from_mode(0o755)).unwrap();
        jar
    }

    /// The FIFO at `dir/name` for the jar to stop at.
    fn pause_point(dir: &Path, name: &str) -> PathBuf {
        let fifo = dir.join(name);
        assert!(
            std::process::Command::new("mkfifo")
                .arg(&fifo)
                .fork_status()
                .unwrap()
                .success()
        );
        fifo
    }

    /// The jar stopped at `fifo`'s point: open for writing, which waits for the
    /// jar to open it there, under the hang guard. Dropping it lets the jar go on.
    fn stopped_at(fifo: &Path) -> std::fs::File {
        let (tx, rx) = mpsc::channel();
        let fifo = fifo.to_path_buf();
        std::thread::spawn(move || {
            let _ = tx.send(std::fs::OpenOptions::new().write(true).open(&fifo));
        });
        spyc_jar::patience::install_hang_sampler();
        rx.recv_timeout(HANG_GUARD)
            .expect("hang guard, not a verdict: the jar never reached its pause point")
            .unwrap()
    }

    /// Whether the jar at `socket` says it has no owner.
    fn ownerless(socket: &Path) -> bool {
        spyc_jar::client::describe(socket)
            .is_ok_and(|f| f.iter().any(|(k, v)| k == "owner" && v.starts_with("none")))
    }

    /// A pane's jar at `place` running `cat`, its exit lingering an hour
    /// unacknowledged, left with no owner as a crash leaves it: its socket.
    fn ownerless_jar(place: &Place, dir: &Path, name: &str) -> PathBuf {
        let host = PtyHost::spawn(crate::pane::pty_host::PtySpec {
            project_env: &[],
            shell: None,
            command: "exec cat",
            rows: 24,
            cols: 80,
            cwd: dir,
            env: &[],
            term: "dumb",
            nudge_winch: false,
            debug_dump: false,
            exec_replace: false,
            capture_launch_env: false,
            jar: Some(Spec {
                place: place.clone(),
                name: name.into(),
                adopt: None,
                adopt_process: None,
                retake: false,
                only_back: false,
                after_quit: None,
                replay_from: None,
                exit_linger: Some(Duration::from_secs(3600)),
                watch: None,
                info: Vec::new(),
            }),
            record: None,
            record_process: None,
            earlier: crate::pane::earlier::Earlier::None,
            forget: crate::pane::earlier::Forget::default(),
            keep_unfinished: false,
        })
        .unwrap();
        let socket = host.jar_socket().unwrap().to_path_buf();
        host.sever_jar();
        std::mem::forget(host);
        waited_for("the jar to hear its owner go", || ownerless(&socket));
        socket
    }

    /// A new owner of the jar at `socket`, as a discard takes it, streaming
    /// from the log's head; its program hung up.
    fn hanging_up(place: &Place, socket: &Path) -> spyc_jar::client::Client {
        let token = tokens::load(place, socket).expect("its token");
        let (owner, welcome) = place::connect(socket, Role::Owner, WAIT, &token).unwrap();
        let head = match welcome {
            Msg::Welcome { head, .. } => head,
            _ => 0,
        };
        owner.send(&Msg::Replay { from: head }).unwrap();
        owner
            .send(&Msg::Signal {
                signal: JarSignal::Hangup as i32,
            })
            .unwrap();
        owner
    }

    /// Wait for `owner` to be sent the program's exit.
    fn exited(owner: &mut spyc_jar::client::Client) {
        waited_for("the program's exit", || {
            matches!(
                owner.recv(Duration::from_millis(20)),
                Ok(Some(Msg::Exited { .. }))
            )
        });
    }

    /// A discard's acknowledgement of the exit, read after the jar's writer
    /// wrote an answer to the closed connection: the lease is still its own.
    fn acked_as_its_lease_goes() {
        let dir = short_dir();
        let place = place_in(
            dir.path(),
            paused_jar(dir.path(), "frame-waits,exit-ack-heard"),
        );
        let socket = ownerless_jar(&place, dir.path(), "acked-as-it-goes");
        let mut owner = hanging_up(&place, &socket);
        exited(&mut owner);
        // The reader stops partway through a ping...
        let ack_heard = pause_point(dir.path(), "exit-ack-heard");
        let frame_waits = pause_point(dir.path(), "frame-waits");
        let ping = proto::encode(&Msg::Ping { n: 1 });
        let (head_of, last) = ping.split_at(ping.len() - 1);
        owner.send_raw(head_of).unwrap();
        let held = stopped_at(&frame_waits);
        // ...while the rest of it and the acknowledgement go, and the connection
        // closes: the ping's answer, written after, finds it closed.
        let mut rest = last.to_vec();
        rest.extend(proto::encode(&Msg::AckExit));
        owner.send_raw(&rest).unwrap();
        owner.drop_connection();
        drop(held);
        // The reader takes the ping, then stops at the acknowledgement, which
        // it reads after its writer found the connection gone.
        let held = stopped_at(&ack_heard);
        assert!(
            !ownerless(&socket),
            "the lease went while its reader held frames the owner sent"
        );
        drop(held);
        waited_for("the acknowledged jar to end", || !socket.exists());
    }

    /// An owner of the jar at `socket`, connected by hand so the test holds
    /// its socket, as a discard takes it: its program hung up, its exit read.
    fn hand_made_owner(place: &Place, socket: &Path) -> std::os::unix::net::UnixStream {
        let token = tokens::load(place, socket).expect("its token");
        let mut sock = std::os::unix::net::UnixStream::connect(socket).unwrap();
        sock.set_read_timeout(Some(WAIT)).unwrap();
        let hello = Msg::Hello {
            version: proto::VERSION,
            role: Role::Owner,
            token,
        };
        proto::write_msg(&mut sock, &hello).unwrap();
        let head = match proto::read_msg(&mut sock).unwrap() {
            Some(Msg::Welcome { head, .. }) => head,
            other => panic!("expected a welcome, got {other:?}"),
        };
        proto::write_msg(&mut sock, &Msg::Replay { from: head }).unwrap();
        let hangup = Msg::Signal {
            signal: JarSignal::Hangup as i32,
        };
        proto::write_msg(&mut sock, &hangup).unwrap();
        waited_for("the program's exit", || {
            matches!(proto::read_msg(&mut sock), Ok(Some(Msg::Exited { .. })))
        });
        sock
    }

    /// #1602 (a): [`acked_as_its_lease_goes`], the client's socket living on
    /// past its close in a copy, as one leaked into another process does. The
    /// client ends its sending and closes, so the jar can tell it has gone, but
    /// the ping's answer, written after, lands on the copy.
    fn acked_as_its_lease_goes_its_socket_kept() {
        use std::io::Write as _;
        let dir = short_dir();
        let place = place_in(
            dir.path(),
            paused_jar(dir.path(), "frame-waits,exit-ack-heard"),
        );
        let socket = ownerless_jar(&place, dir.path(), "acked-socket-kept");
        let mut owner = hand_made_owner(&place, &socket);
        let kept = owner.try_clone().unwrap();
        let ack_heard = pause_point(dir.path(), "exit-ack-heard");
        let frame_waits = pause_point(dir.path(), "frame-waits");
        let ping = proto::encode(&Msg::Ping { n: 1 });
        let (head_of, last) = ping.split_at(ping.len() - 1);
        owner.write_all(head_of).unwrap();
        let held = stopped_at(&frame_waits);
        let mut rest = last.to_vec();
        rest.extend(proto::encode(&Msg::AckExit));
        owner.write_all(&rest).unwrap();
        owner.shutdown(std::net::Shutdown::Write).unwrap();
        drop(owner);
        drop(held);
        let held = stopped_at(&ack_heard);
        assert!(
            !ownerless(&socket),
            "the lease went while its reader held frames the owner sent"
        );
        drop(held);
        drop(kept);
        waited_for("the acknowledged jar to end", || !socket.exists());
    }

    /// The owner shuts its side while the jar's writer is stopped once it has
    /// written the exit, its acknowledgement sent first and its reader
    /// stopped before it decides on it. The lease
    /// stays while the reader holds the acknowledgement, which still counts.
    fn acked_as_it_shuts_its_side() {
        use std::io::Write as _;
        let dir = short_dir();
        let place = place_in(
            dir.path(),
            paused_jar(dir.path(), "exit-written,ack-decides"),
        );
        let socket = ownerless_jar(&place, dir.path(), "acked-shut-its-side");
        let exit_written = pause_point(dir.path(), "exit-written");
        let ack_decides = pause_point(dir.path(), "ack-decides");
        let mut owner = hand_made_owner(&place, &socket);
        let writer = stopped_at(&exit_written);
        owner.write_all(&proto::encode(&Msg::AckExit)).unwrap();
        owner.shutdown(std::net::Shutdown::Write).unwrap();
        let reader = stopped_at(&ack_decides);
        drop(writer);
        assert!(
            !ownerless(&socket),
            "the lease went while its reader held frames the owner sent"
        );
        drop(reader);
        waited_for("the acknowledged jar to end", || !socket.exists());
        drop(owner);
    }

    /// The exit acknowledged while the jar's writer is stopped just after
    /// writing it (`exit-written`), the reader stopped just before it decides
    /// on the ack, that writer writing to the closed connection meanwhile.
    fn acked_before_its_record() {
        let dir = short_dir();
        let place = place_in(
            dir.path(),
            paused_jar(dir.path(), "exit-written,ack-decides"),
        );
        let socket = ownerless_jar(&place, dir.path(), "acked-unrecorded");
        let exit_written = pause_point(dir.path(), "exit-written");
        let ack_decides = pause_point(dir.path(), "ack-decides");
        let mut owner = hanging_up(&place, &socket);
        let writer = stopped_at(&exit_written);
        exited(&mut owner);
        // A ping answered after the connection closes.
        owner.send(&Msg::Ping { n: 1 }).unwrap();
        owner.send(&Msg::AckExit).unwrap();
        owner.drop_connection();
        let reader = stopped_at(&ack_decides);
        drop(writer);
        assert!(
            !ownerless(&socket),
            "the lease went while its reader held frames the owner sent"
        );
        drop(reader);
        waited_for("the acknowledged jar to end", || !socket.exists());
    }

    /// The ack goes to the jar before anyone here has the exit: a quit closes
    /// the connection as soon as it does, and a jar that keeps its exit until
    /// it is read would stay for good, an ack sent later refused.
    #[test]
    fn an_exit_is_acknowledged_before_it_is_told() {
        let (mut jar, host) = host_in_fake_jar(4242);
        let signals = host.jar_signals().expect("premise: a jar's connection");
        // Whoever waits for the exit takes this lock to be told it.
        let told = signals.0.exit.lock().unwrap();
        jar.send(&Msg::Exited {
            code: 9,
            signaled: true,
        });
        while jar.next() != Msg::AckExit {}
        assert!(told.is_none(), "premise: the exit isn't told yet");
        drop(told);
    }

    /// A host being ended gets its program's exit though nothing takes the
    /// output before it, more of it than every channel on the way holds, as
    /// at a quit, whose loop took a task's: the jar hears it acknowledged.
    #[test]
    fn a_host_ended_with_its_output_untaken_is_told_the_exit() {
        let (mut jar, mut host) = host_in_fake_jar(4242);
        let printing = std::thread::spawn(move || {
            for offset in 0..4096 {
                jar.send(&Msg::Output {
                    offset,
                    bytes: vec![b'x'],
                });
            }
            jar.send(&Msg::Exited {
                code: 15,
                signaled: true,
            });
            while jar.next() != Msg::AckExit {}
        });
        host.shutdown(HANG_GUARD);
        assert_eq!(
            host.exit_status.as_ref().and_then(|s| s.signal()),
            Some("signal 15"),
            "the exit behind the output was never told"
        );
        printing.join().expect("the exit is acknowledged");
    }

    /// Run in a process of its own by the tests below: the case
    /// `JAR_TEST_EXIT_ACK` names. Each needs its client's connection to end
    /// when the test closes it, and on macOS a process another test spawns
    /// between `socket()` and its close-on-exec takes a copy that keeps it
    /// open (`std` sets close-on-exec there after `socket()`).
    #[test]
    #[ignore = "run in a process of its own: a process another test spawns can keep its connection open"]
    fn an_exit_ack_alone() {
        match std::env::var("JAR_TEST_EXIT_ACK").as_deref() {
            Ok("as-its-lease-goes") => acked_as_its_lease_goes(),
            Ok("before-its-record") => acked_before_its_record(),
            Ok("as-its-lease-goes-socket-kept") => acked_as_its_lease_goes_its_socket_kept(),
            Ok("as-it-shuts-its-side") => acked_as_it_shuts_its_side(),
            Ok(other) => panic!("no case {other:?} here"),
            Err(_) => {}
        }
    }

    /// Run [`an_exit_ack_alone`] for `case`: whether it passed, and what it
    /// printed.
    fn alone(case: &str) -> (bool, String) {
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "pane::jar::tests::exit_ack::checks::an_exit_ack_alone",
                "--ignored",
                "--nocapture",
                "--test-threads=1",
            ])
            .env("JAR_TEST_EXIT_ACK", case)
            .fork_output()
            .unwrap();
        let said = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        (said.contains("1 passed"), said)
    }

    /// #1602: a discard's acknowledgement of the exit ends the jar though the
    /// jar's writer wrote an answer to the closed connection first. The jar's
    /// exit lingers an hour unacknowledged, so only the acknowledgement ends
    /// it.
    #[test]
    fn an_exit_acknowledged_as_its_lease_goes_ends_the_jar() {
        let (passed, said) = alone("as-its-lease-goes");
        assert!(passed, "{said}");
    }

    /// #1602, the refuter's second round: an ack read before the jar's writer
    /// recorded the exit's sending, that writer writing to the closed
    /// connection before the reader decides, still ends the jar.
    #[test]
    fn an_exit_acknowledged_before_its_sending_is_recorded_ends_the_jar() {
        let (passed, said) = alone("before-its-record");
        assert!(passed, "{said}");
    }

    /// #1602 (a): an owner that ended its connection while a copy of its
    /// socket lives on elsewhere (on macOS, one a process spawned between
    /// `socket()` and its close-on-exec took) keeps its lease until its reader
    /// reaches the end of what it sent, and its acknowledgement of the exit
    /// ends the jar.
    #[test]
    fn an_exit_acknowledged_as_its_lease_goes_ends_the_jar_though_its_socket_lives_on() {
        let (passed, said) = alone("as-its-lease-goes-socket-kept");
        assert!(passed, "{said}");
    }

    /// #1602 (a), the refuter's round: an owner that shuts its side as the
    /// jar writes it the exit keeps its lease while its reader holds the
    /// acknowledgement, which ends the jar.
    #[test]
    fn an_exit_acknowledged_by_an_owner_that_shuts_its_side_as_it_is_sent_ends_the_jar() {
        let (passed, said) = alone("as-it-shuts-its-side");
        assert!(passed, "{said}");
    }
}
