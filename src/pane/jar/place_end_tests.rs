//! A tab whose jar ends is `[jar lost]` however the jar's process ends. An
//! ending process's descriptors close in the kernel's order, macOS's from the
//! highest down, so a jar's connections can close while its lock, taken
//! first, is still held (#1366).

// A module of its own, which the jar's source scans read as a test's.
#[cfg(test)]
mod checks {
    use std::os::unix::fs::DirBuilderExt;
    use std::os::unix::net::UnixListener;
    use std::time::Duration;

    use spyc_jar::client::Client;
    use spyc_jar::proto::{self, Msg, Role};

    use super::super::{Lost, ReplayGate, Resume, connect, offsets, test_dir};
    use crate::pane::pty_host::PtyHost;

    /// How often a wait looks again.
    const POLL: Duration = Duration::from_millis(10);

    /// A jar whose connection closes while its lock is still held, as a jar's
    /// process ending on macOS closes them, leaves its tab `[jar lost]`, not
    /// `[detached]`, once the lock goes.
    #[test]
    fn a_jar_whose_connection_closes_before_its_lock_is_lost() {
        let dir = test_dir::TestDir::new("je");
        // A directory spyc trusts, so it asks the jar whether it still runs.
        let jars = dir.path().join("spyc").join("jars");
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&jars)
            .unwrap();
        let socket = jars.join("j.sock");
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
        accepting.set_nonblocking(true).unwrap();
        let jar = std::thread::spawn(move || {
            let mut accepted = None;
            crate::patience::until("the host to connect to the jar", POLL, || {
                accepted = accepting.accept().ok();
                accepted.is_some()
            });
            let (mut conn, _) = accepted.unwrap();
            conn.set_nonblocking(false).unwrap();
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
        let (client, _) =
            Client::connect(&socket, Role::Owner, crate::patience::HANG_GUARD, b"token").unwrap();
        let conn = jar.join().unwrap();
        let fresh = Resume {
            pid: std::process::id(),
            replay: 0,
            offsets: offsets::Offsets::new(0),
            gate: ReplayGate::open(),
            far: None,
            ended_away: false,
        };
        let jarred = connect(client, fresh, &socket, (24, 80), Duration::from_secs(2)).unwrap();
        let mut host = PtyHost::around_jar(jarred, (24, 80)).unwrap();

        // The jar's process ends: its connection closes first, its listener
        // and lock still held. The lock goes once the host has judged the
        // end with it held: it has recorded an end, or it is asking the jar
        // whether it still runs, which the jar, ending, doesn't answer.
        drop(conn);
        listener.set_nonblocking(true).unwrap();
        let mut asked = None;
        crate::patience::until("the host to judge the jar's end", POLL, || {
            asked = listener.accept().ok();
            asked.is_some() || host.child.try_wait().unwrap().is_some()
        });
        drop(asked);
        drop(listener);
        drop(lock);

        let mut status = None;
        crate::patience::until("the host to record the jar's end", POLL, || {
            status = host.child.try_wait().unwrap();
            status.is_some()
        });
        assert_eq!(
            status.unwrap().signal(),
            Some(Lost::Gone.label()),
            "a jar whose lock went just after its connection is gone"
        );
    }

    /// A dying jar can free its lock between the look that read it held
    /// and the read after it: that end is looked at again, and the tab is
    /// `[jar lost]`, never `[detached]` on the earlier look's `Live`.
    #[test]
    fn a_lock_freed_between_two_reads_is_looked_at_again() {
        use super::super::place::{SocketState, judge_end};
        use spyc_jar::lock::LockState;
        let mut states = vec![SocketState::Stale, SocketState::Live];
        let judged = judge_end(
            || states.pop().expect("looked at no more than twice"),
            || LockState::Free,
            || panic!("asked the jar, its lock free"),
            || panic!("paused, its lock free"),
        );
        assert_eq!(judged, SocketState::Stale);
    }
}
