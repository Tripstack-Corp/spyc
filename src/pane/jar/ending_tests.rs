//! A tab whose jar ends is `[jar lost]` however the jar's process ends. An
//! ending process's descriptors close in the kernel's order, macOS's from the
//! highest down, so a jar's connections can close while its lock, taken
//! first, is still held (#1366).

// A module of its own, which the jar's source scans read as a test's.
#[cfg(test)]
mod checks {
    use std::os::unix::net::UnixListener;
    use std::time::{Duration, Instant};

    use spyc_jar::client::Client;
    use spyc_jar::proto::{self, Msg, Role};

    use super::super::{Lost, ReplayGate, Resume, connect, offsets, test_dir};
    use crate::pane::pty_host::PtyHost;

    /// How long a frame may take to arrive.
    const WAIT: Duration = Duration::from_secs(5);

    /// How long the host has to record the end before the lock goes: what it
    /// records meanwhile is from one look, while the lock is held.
    const FIRST_LOOK: Duration = Duration::from_millis(500);

    /// A jar whose connection closes before its lock does, as a jar's process
    /// ending on macOS closes them, leaves its tab `[jar lost]`, not
    /// `[detached]`.
    #[test]
    #[ignore = "red until #1366 and fix/jar-ending-label-1366"]
    fn a_jar_whose_connection_closes_before_its_lock_is_lost() {
        let dir = test_dir::TestDir::new("je");
        let socket = dir.path().join("j.sock");
        let listener = UnixListener::bind(&socket).unwrap();
        // The jar's lock, held as a running jar holds it.
        let lock = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(spyc_jar::lock::path(&socket))
            .unwrap();
        // Held as the jar holds it. A look from this same process sees a
        // `flock` on macOS; on Linux it sees no lock this process takes, so
        // there the test shows only that a jar whose lock is free is gone.
        #[cfg(target_os = "linux")]
        rustix::fs::fcntl_lock(&lock, rustix::fs::FlockOperation::LockExclusive).unwrap();
        #[cfg(not(target_os = "linux"))]
        rustix::fs::flock(&lock, rustix::fs::FlockOperation::LockExclusive).unwrap();
        let accepting = listener.try_clone().unwrap();
        let jar = std::thread::spawn(move || {
            let (mut conn, _) = accepting.accept().unwrap();
            let Ok(Some(Msg::Hello { .. })) = proto::read_msg(&mut conn) else {
                panic!("no hello");
            };
            proto::write_msg(
                &mut conn,
                &Msg::Welcome {
                    version: proto::VERSION,
                    child_pid: std::process::id(),
                    head: 0,
                    base: 0,
                    rows: 24,
                    cols: 80,
                },
            )
            .unwrap();
            conn
        });
        let (client, _) = Client::connect(&socket, Role::Owner, WAIT, b"token").unwrap();
        let conn = jar.join().unwrap();
        let fresh = Resume {
            pid: std::process::id(),
            replay: 0,
            offsets: offsets::Offsets::new(0),
            gate: ReplayGate::open(),
        };
        let jarred = connect(client, fresh, &socket, (24, 80), Duration::from_secs(2)).unwrap();
        let mut host = PtyHost::around_jar(jarred, (24, 80)).unwrap();

        // The jar's process ends: its connection and listener close, then its
        // lock, once the host has recorded the end or had the chance to.
        drop(conn);
        drop(listener);
        let looked = Instant::now() + FIRST_LOOK;
        while host.child.try_wait().unwrap().is_none() && Instant::now() < looked {
            std::thread::sleep(Duration::from_millis(10));
        }
        drop(lock);

        let until = Instant::now() + Duration::from_secs(30);
        let status = loop {
            if let Some(status) = host.child.try_wait().unwrap() {
                break status;
            }
            assert!(Instant::now() < until, "the connection recorded no end");
            std::thread::sleep(Duration::from_millis(20));
        };
        assert_eq!(
            status.signal(),
            Some(Lost::Gone.label()),
            "a jar whose lock went just after its connection is gone"
        );
    }
}
