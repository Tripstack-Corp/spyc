//! The growth rules of version 1 ("How the protocol grows" and "The rest of
//! version 1" in `docs/JAR_PROTOCOL.md`) held against spyc's own clients of a
//! jar: the owner link, which reads its jar's frames in `link::read_frames`,
//! and the lookup an agent's MCP proxy asks its jar for its owner's socket
//! (`owner_mcp`). A jar from later is faked: it sends ancillary kinds version 1
//! doesn't know, payloads grown at their end, a critical kind version 1
//! doesn't know, a refusal reason and a describe key from later.
//! `tests/jar_growth.rs` holds the jar and the attach client to the same rules.

// A module of its own, which the jar's source scans read as a test's.
#[cfg(test)]
mod checks {
    use std::io::Write;
    use std::os::unix::fs::PermissionsExt;
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::path::{Path, PathBuf};
    use std::sync::mpsc;
    use std::time::Duration;

    use spyc_jar::client::Client;
    use spyc_jar::proto::{self, CRITICAL, Msg, Role};

    use super::super::{ReplayGate, Resume, connect, offsets, test_dir};
    use crate::pane::pty_host::{ExitOutcome, PtyHost};
    use crate::patience::Patience;

    /// A jar's kind version 1 doesn't know, in the range
    /// `docs/drafts/JAR_V1_EXTENSIBILITY.md` proposes to keep for tests.
    const LATER_JAR_KIND: u8 = 251;
    /// What a later version appends to a fixed payload.
    const LATER: &[u8] = b"\x00\x03\x01later-field";
    const WAIT: Duration = Duration::from_secs(5);
    const POLL: Duration = Duration::from_millis(200);

    fn frame(kind: u8, flags: u8, payload: &[u8]) -> Vec<u8> {
        let len = u32::try_from(payload.len() + 2).expect("a small frame");
        let mut f = len.to_be_bytes().to_vec();
        f.extend([kind, flags]);
        f.extend(payload);
        f
    }

    /// `msg` with what a later version might add after its last field.
    fn grown(msg: &Msg) -> Vec<u8> {
        let mut f = proto::encode(msg);
        f.extend(LATER);
        let len = u32::try_from(f.len() - 4).expect("a small frame");
        f[..4].copy_from_slice(&len.to_be_bytes());
        f
    }

    /// A later jar's `welcome`: an ancillary frame of a kind version 1 doesn't
    /// know before it and after it, and its payload grown at its end.
    fn later_welcome(conn: &mut UnixStream, pid: u32) {
        conn.write_all(&frame(LATER_JAR_KIND, 0, b"before the welcome"))
            .expect("an ancillary frame");
        conn.write_all(&grown(&Msg::Welcome {
            version: 1,
            child_pid: pid,
            head: 0,
            base: 0,
            rows: 24,
            cols: 80,
        }))
        .expect("the welcome");
        conn.write_all(&frame(LATER_JAR_KIND, 0, b"after the welcome"))
            .expect("an ancillary frame");
    }

    enum Heard {
        Frame(Msg),
        Ended,
    }

    /// The jar's side of the owner's connection.
    struct LaterJar {
        to_owner: UnixStream,
        heard: mpsc::Receiver<Heard>,
        _listener: UnixListener,
        _dir: test_dir::TestDir,
    }

    impl LaterJar {
        fn send(&mut self, bytes: &[u8]) {
            self.to_owner
                .write_all(bytes)
                .expect("the owner is connected");
        }

        fn send_msg(&mut self, msg: &Msg) {
            self.send(&proto::encode(msg));
        }

        fn until(&self, what: &str, want: impl Fn(&Msg) -> bool) {
            let mut patience = Patience::new(what);
            loop {
                patience.tick(String::new);
                match self.heard.recv_timeout(POLL) {
                    Ok(Heard::Frame(m)) if want(&m) => return,
                    Ok(Heard::Frame(_)) | Err(_) => {}
                    Ok(Heard::Ended) => panic!("the owner's connection ended waiting for {what}"),
                }
            }
        }

        /// Whether the owner has ended its connection, without waiting.
        fn ended(&self) -> bool {
            while let Ok(h) = self.heard.try_recv() {
                if matches!(h, Heard::Ended) {
                    return true;
                }
            }
            false
        }
    }

    /// A host whose program runs in a later jar, faked, taken as spyc takes a
    /// jar it starts.
    fn host_in_later_jar() -> (LaterJar, PtyHost) {
        let dir = test_dir::TestDir::new("jg");
        let socket = dir.path().join("later.sock");
        let listener = UnixListener::bind(&socket).expect("bind the fake jar's socket");
        let accepting = listener.try_clone().expect("clone the listener");
        let (tx, heard) = mpsc::channel();
        let (conn_tx, conn_rx) = mpsc::channel();
        let pid = std::process::id();
        std::thread::spawn(move || {
            let Ok((mut conn, _)) = accepting.accept() else {
                return;
            };
            drop(accepting);
            let Ok(Some(Msg::Hello { .. })) = proto::read_msg(&mut conn) else {
                return;
            };
            later_welcome(&mut conn, pid);
            if conn_tx
                .send(conn.try_clone().expect("clone the connection"))
                .is_err()
            {
                return;
            }
            loop {
                match proto::read_msg(&mut conn) {
                    Ok(Some(m)) => {
                        if tx.send(Heard::Frame(m)).is_err() {
                            return;
                        }
                    }
                    Ok(None) => {}
                    Err(_) => {
                        let _ = tx.send(Heard::Ended);
                        return;
                    }
                }
            }
        });
        let (client, welcome) =
            Client::connect(&socket, Role::Owner, WAIT, b"token").expect("the fake jar answers");
        let Msg::Welcome { child_pid, .. } = welcome else {
            panic!("no welcome: {welcome:?}");
        };
        let fresh = Resume {
            pid: child_pid,
            replay: 0,
            offsets: offsets::Offsets::new(0),
            gate: ReplayGate::open(),
        };
        let jarred = connect(
            client,
            fresh,
            &socket,
            (24, 80),
            super::super::repaint::REPAINT_HOLD,
        )
        .expect("take the fake jar");
        let host = PtyHost::around_jar(jarred, (24, 80)).expect("a host around the fake jar");
        let to_owner = conn_rx
            .recv_timeout(WAIT)
            .expect("the fake jar's connection");
        let jar = LaterJar {
            to_owner,
            heard,
            _listener: listener,
            _dir: dir,
        };
        jar.until("the owner's replay", |m| matches!(m, Msg::Replay { .. }));
        (jar, host)
    }

    /// Drain `host` into `shown` until `done` holds of it.
    fn drain_until(
        host: &mut PtyHost,
        shown: &mut Vec<u8>,
        what: &str,
        done: impl Fn(&[u8]) -> bool,
    ) {
        let mut patience = Patience::new(what);
        loop {
            host.drain(|b| shown.extend_from_slice(b));
            if done(shown) {
                return;
            }
            patience.tick(|| format!("shown {:?}", String::from_utf8_lossy(shown)));
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn contains(hay: &[u8], needle: &[u8]) -> bool {
        hay.windows(needle.len()).any(|w| w == needle)
    }

    /// The owner link meets a later jar: ancillary kinds it doesn't know
    /// around a grown `welcome` and among the output, and every fixed payload
    /// it reads grown at its end. The output reaches the pane whole, the grown
    /// `foreground` is read, and the grown `exited` is collected and reported.
    /// Mutation that turns it red: `Client::recv` taking a skipped frame for
    /// the connection's end, or `proto::decode` refusing bytes after a fixed
    /// payload.
    #[test]
    fn the_owner_link_reads_a_later_jars_grown_and_unknown_frames() {
        let (mut jar, mut host) = host_in_later_jar();
        jar.send_msg(&Msg::Output {
            offset: 0,
            bytes: b"one|".to_vec(),
        });
        jar.send(&frame(LATER_JAR_KIND, 0, b"a later notice"));
        for msg in [
            Msg::Resized {
                offset: 4,
                rows: 24,
                cols: 80,
            },
            Msg::Foreground { pgid: 4242 },
            Msg::Pong { n: 1 },
            Msg::Snapshot(None),
        ] {
            jar.send(&grown(&msg));
        }
        jar.send_msg(&Msg::Output {
            offset: 4,
            bytes: b"two|".to_vec(),
        });
        let mut shown = Vec::new();
        drain_until(&mut host, &mut shown, "both outputs shown", |s| {
            contains(s, b"one|") && contains(s, b"two|")
        });
        let mut patience = Patience::new("the grown foreground read");
        while host.foreground_pgrp() != Some(4242) {
            patience.tick(|| format!("{:?}", host.foreground_pgrp()));
            std::thread::sleep(Duration::from_millis(20));
        }
        jar.send(&grown(&Msg::Exited {
            code: 3,
            signaled: false,
        }));
        jar.until("the exit acknowledged", |m| matches!(m, Msg::AckExit));
        let mut patience = Patience::new("the pane to close");
        while !host.drain(|_| {}).newly_closed {
            patience.tick(String::new);
            std::thread::sleep(Duration::from_millis(20));
        }
        match host.reap_exit() {
            ExitOutcome::Exited { code, .. } => assert_eq!(code, 3, "the grown exit's code"),
            ExitOutcome::Errored(e) => panic!("the exit wasn't reaped: {e}"),
        }
    }

    /// A critical kind the owner link doesn't know, from a later jar. Version
    /// 1 says only what a jar does with one; the rule
    /// `docs/drafts/JAR_V1_EXTENSIBILITY.md` proposes for a client is that it
    /// carries on or ends its connection, and never keeps a connection it has
    /// stopped reading: the jar would keep the lease for an owner that takes
    /// nothing, its writer waiting on it, while the tab says it is detached
    /// and a take-back is refused for the owner the jar still has.
    #[test]
    fn the_owner_link_meeting_an_unknown_critical_kind_carries_on_or_lets_go() {
        let (mut jar, mut host) = host_in_later_jar();
        jar.send_msg(&Msg::Output {
            offset: 0,
            bytes: b"before|".to_vec(),
        });
        let mut shown = Vec::new();
        drain_until(&mut host, &mut shown, "the output before", |s| {
            contains(s, b"before|")
        });
        jar.send(&frame(LATER_JAR_KIND, CRITICAL, b"a later order"));
        jar.send_msg(&Msg::Output {
            offset: 7,
            bytes: b"after|".to_vec(),
        });
        let mut patience = Patience::new("the owner link to carry on or let its connection go");
        loop {
            host.drain(|b| shown.extend_from_slice(b));
            if contains(&shown, b"after|") {
                eprintln!("the owner link carried on past the critical kind");
                return;
            }
            if jar.ended() {
                eprintln!("the owner link let its connection go");
                return;
            }
            patience.tick(|| {
                format!(
                    "the link kept its connection, reading nothing; shown {:?}",
                    String::from_utf8_lossy(&shown)
                )
            });
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// "`refused`": a client reads a reason it doesn't know as 0, and acts on
    /// the reason, never the text. A refusal with a reason from later is said
    /// on the tab, its text shown, and the link carries on.
    #[test]
    fn the_owner_link_says_a_refusal_with_an_unknown_reason_and_carries_on() {
        let (mut jar, mut host) = host_in_later_jar();
        jar.send_msg(&Msg::Refused {
            reason: 999,
            why: "a reason from later".into(),
        });
        let mut said = Vec::new();
        let mut patience = Patience::new("the refusal said");
        while !said
            .iter()
            .any(|n: &String| n.contains("a reason from later"))
        {
            patience.tick(|| format!("notes {said:?}"));
            said.extend(host.take_jar_notes());
            std::thread::sleep(Duration::from_millis(20));
        }
        jar.send_msg(&Msg::Output {
            offset: 0,
            bytes: b"still|".to_vec(),
        });
        let mut shown = Vec::new();
        drain_until(&mut host, &mut shown, "output after the refusal", |s| {
            contains(s, b"still|")
        });
    }

    /// A later jar that answers a lookup: its welcome as [`later_welcome`], an
    /// ancillary frame, then `before` (raw), then `fields`. Returns its socket.
    fn later_lookup(
        dir: &test_dir::TestDir,
        before: Vec<u8>,
        fields: Vec<(String, String)>,
    ) -> PathBuf {
        // A directory of this user's alone, in another (`dir`), as `owner_mcp`
        // asks of a jar's socket (`place::trusted`).
        let jars = dir.path().join("jars");
        std::fs::create_dir(&jars).expect("the fake jar's directory");
        for private in [dir.path(), &jars] {
            std::fs::set_permissions(private, std::fs::Permissions::from_mode(0o700))
                .expect("the fake jar's directories, private");
        }
        let socket = jars.join("later.sock");
        let listener = UnixListener::bind(&socket).expect("bind the fake jar's socket");
        std::thread::spawn(move || {
            for conn in listener.incoming() {
                let Ok(mut conn) = conn else {
                    return;
                };
                if !matches!(proto::read_msg(&mut conn), Ok(Some(Msg::Hello { .. }))) {
                    continue;
                }
                later_welcome(&mut conn, 0);
                if !matches!(proto::read_msg(&mut conn), Ok(Some(Msg::Describe))) {
                    continue;
                }
                let _ = conn.write_all(&frame(LATER_JAR_KIND, 0, b"a later notice"));
                let _ = conn.write_all(&before);
                let _ = proto::write_msg(
                    &mut conn,
                    &Msg::Description {
                        fields: fields.clone(),
                    },
                );
            }
        });
        socket
    }

    fn later_fields(mcp: &Path) -> Vec<(String, String)> {
        vec![
            ("pid".into(), "4242".into()),
            ("listening".into(), "tcp 127.0.0.1:8080".into()),
            ("owner_mcp".into(), mcp.display().to_string()),
        ]
    }

    /// An agent's MCP proxy finds its spyc through its jar (`owner_mcp`). A
    /// later jar's answer, with ancillary kinds version 1 doesn't know around
    /// a grown welcome and a key it doesn't name, still names the socket.
    /// Mutation that turns it red: `Client::recv` taking a skipped frame for
    /// the end, or `owner_mcp` refusing a description with a key it doesn't
    /// know.
    #[test]
    fn the_mcp_proxy_finds_its_spyc_through_a_later_jar() {
        let dir = test_dir::TestDir::new("jg");
        let mcp = PathBuf::from("/tmp/spyc-later/mcp.sock");
        let socket = later_lookup(&dir, Vec::new(), later_fields(&mcp));
        assert_eq!(super::super::owner_mcp(&socket), Some(mcp));
    }

    /// The same, with a critical kind version 1 doesn't know before the
    /// answer: the proxy's lookup ends or carries on under the rule proposed
    /// for a client, and never hangs. Says which it did.
    #[test]
    fn the_mcp_proxys_lookup_meeting_an_unknown_critical_kind_ends_or_carries_on() {
        let dir = test_dir::TestDir::new("jg");
        let mcp = PathBuf::from("/tmp/spyc-later/mcp.sock");
        let critical = frame(LATER_JAR_KIND, CRITICAL, b"a later order");
        let socket = later_lookup(&dir, critical, later_fields(&mcp));
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(super::super::owner_mcp(&socket));
        });
        let mut patience = Patience::new("the proxy's lookup to end");
        let found = loop {
            if let Ok(found) = rx.recv_timeout(POLL) {
                break found;
            }
            patience.tick(String::new);
        };
        eprintln!("the proxy's lookup gave {found:?}");
    }
}
