#![cfg(unix)]
// Helpers outside `#[test]` fns, where `clippy.toml`'s test allowance stops.
#![allow(clippy::unwrap_used)]

//! The growth rules of version 1 ("How the protocol grows" and "The rest of
//! version 1" in `docs/JAR_PROTOCOL.md`), held against this build's jar and
//! against the clients in `spyc-jar`: the attach client and the lookup an
//! agent's MCP proxy asks through. spyc's own owner link is held to them in
//! `src/pane/jar/growth_tests.rs`.
//!
//! A later client or jar sends what version 1 doesn't know: capabilities
//! after a `hello`'s token, bytes after a fixed payload's last field, kinds
//! version 1 never named, a refusal reason and a describe key from later.
//! Each test sends one of them and checks that the other side reads what it
//! knows and goes on as the rules say. The unknown kinds are 250 (a client's)
//! and 251 (a jar's), in the range `docs/drafts/JAR_V1_EXTENSIBILITY.md`
//! proposes to keep for tests.

use std::io::{Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

use spyc_jar::cli::Start;
use spyc_jar::client::{Client, Refusal};
use spyc_jar::proto::{self, CRITICAL, JarSignal, Msg, Role, SNAPSHOT_VT, Snapshot};

#[path = "../src/patience.rs"]
mod patience;
use patience::Patience;

const TOKEN: &[u8] = b"jar-growth-token-0123456789";
/// How long a connect waits for a jar still starting.
const WAIT: Duration = Duration::from_secs(10);
/// How long one look for a frame waits before the wait's bound is checked.
const POLL: Duration = Duration::from_millis(200);
/// A client's kind version 1 doesn't know, and a jar's.
const LATER_CLIENT_KIND: u8 = 250;
const LATER_JAR_KIND: u8 = 251;
/// What a later version appends to a payload, or lists as capabilities.
const LATER: &[u8] = b"\x00\x03\x01later-field";
/// A program that answers each line it reads.
const ECHO: &str = "stty -echo; while read l; do echo got=$l; done";
/// The variable that makes [`program_role_helper`] act, when this binary runs
/// as a jar's program.
const HELPER: &str = "SPYC_JAR_GROWTH_PROGRAM";

/// One frame as a later side would build it.
fn frame(kind: u8, flags: u8, payload: &[u8]) -> Vec<u8> {
    let len = u32::try_from(payload.len() + 2).expect("a small frame");
    let mut f = len.to_be_bytes().to_vec();
    f.extend([kind, flags]);
    f.extend(payload);
    f
}

/// `msg` with `more` after its last field, its length grown to match.
fn grown_by(msg: &Msg, more: &[u8]) -> Vec<u8> {
    let mut f = proto::encode(msg);
    f.extend(more);
    let len = u32::try_from(f.len() - 4).expect("a small frame");
    f[..4].copy_from_slice(&len.to_be_bytes());
    f
}

/// `msg` grown at its end by what a later version might add there.
fn grown(msg: &Msg) -> Vec<u8> {
    grown_by(msg, LATER)
}

/// A `hello` as `role`, with capabilities after its token.
fn hello_with_capabilities(role: Role, token: &[u8]) -> Vec<u8> {
    grown(&Msg::Hello {
        version: proto::VERSION,
        role,
        token: token.to_vec(),
    })
}

fn plain_hello(role: Role, token: &[u8]) -> Vec<u8> {
    proto::encode(&Msg::Hello {
        version: proto::VERSION,
        role,
        token: token.to_vec(),
    })
}

/// A jar of this build, started as spyc starts one.
struct Jar {
    dir: tempfile::TempDir,
    socket: PathBuf,
    process: Child,
    stderr: tempfile::NamedTempFile,
}

impl Jar {
    fn start(argv: &[&str]) -> Self {
        Self::start_env(argv, &[])
    }

    fn start_env(argv: &[&str], env: &[(&str, &str)]) -> Self {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::Builder::new()
            .prefix("jg")
            .permissions(std::fs::Permissions::from_mode(0o700))
            .tempdir_in("/tmp")
            .expect("a directory under /tmp");
        let socket = dir.path().join("j.sock");
        let start = Start {
            token: TOKEN.to_vec(),
            socket: socket.clone(),
            cwd: None,
            rows: 24,
            cols: 80,
            hold: None,
            exit_linger: None,
            argv: argv.iter().map(|a| (*a).to_string()).collect(),
        };
        // A file, not a pipe, as `tests/jar_compat.rs` explains.
        let start_at = dir.path().join("start");
        std::fs::write(&start_at, start.encode()).expect("write the start");
        let stdin = std::fs::File::open(&start_at).expect("open the start");
        let stderr = tempfile::Builder::new()
            .prefix("jar-growth-stderr")
            .tempfile()
            .expect("the jar's stderr file");
        let mut command = Command::new(env!("CARGO_BIN_EXE_spyc-jar"));
        command
            .args(["--wire", "1"])
            .stdin(stdin)
            .stdout(Stdio::null())
            .stderr(stderr.reopen().expect("the jar's stderr file"));
        for (k, v) in env {
            command.env(k, v);
        }
        let process = command.spawn().expect("start the jar");
        std::fs::remove_file(&start_at).expect("remove the start");
        Self {
            dir,
            socket,
            process,
            stderr,
        }
    }

    /// A connection that says `hello` as given, raw.
    fn raw(&self, hello: &[u8]) -> Raw {
        Raw::open(&self.socket, hello)
    }

    fn owner(&self) -> Raw {
        self.raw(&plain_hello(Role::Owner, TOKEN))
    }

    fn ends(&mut self) {
        let mut patience = Patience::new("the jar to end once its exit was collected");
        while self.process.try_wait().expect("try_wait").is_none() {
            patience.tick(String::new);
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

impl Drop for Jar {
    fn drop(&mut self) {
        if std::thread::panicking() {
            eprintln!(
                "the jar wrote to its stderr:\n{}",
                std::fs::read_to_string(self.stderr.path()).unwrap_or_default()
            );
        }
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

/// Connect to `socket`, waiting for a jar still starting to listen.
fn connect_when_ready(socket: &Path) -> UnixStream {
    let mut patience = Patience::new(format!("{} to listen", socket.display()));
    loop {
        if let Ok(s) = UnixStream::connect(socket) {
            return s;
        }
        patience.tick(String::new);
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// What a raw connection's reader heard.
enum Heard {
    Frame(Msg),
    /// An ancillary frame of a kind version 1 doesn't know, skipped.
    Skipped,
    Ended(String),
}

/// A connection read on a thread of its own, so a wait never cuts a frame.
struct Raw {
    w: UnixStream,
    rx: mpsc::Receiver<Heard>,
    heard: Vec<String>,
    output: Vec<u8>,
    end: u64,
}

impl Raw {
    fn open(socket: &Path, hello: &[u8]) -> Self {
        let mut w = connect_when_ready(socket);
        w.write_all(hello).expect("the hello");
        Self::over(w)
    }

    fn over(w: UnixStream) -> Self {
        let mut r = w.try_clone().expect("clone the connection");
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            loop {
                let heard = match proto::read_msg(&mut r) {
                    Ok(Some(m)) => Heard::Frame(m),
                    Ok(None) => Heard::Skipped,
                    Err(e) => {
                        let _ = tx.send(Heard::Ended(e.to_string()));
                        return;
                    }
                };
                if tx.send(heard).is_err() {
                    return;
                }
            }
        });
        Self {
            w,
            rx,
            heard: Vec::new(),
            output: Vec::new(),
            end: 0,
        }
    }

    fn send(&mut self, bytes: &[u8]) {
        self.w.write_all(bytes).expect("send a frame");
    }

    fn send_msg(&mut self, msg: &Msg) {
        self.send(&proto::encode(msg));
    }

    fn text(&self) -> String {
        String::from_utf8_lossy(&self.output).into_owned()
    }

    /// Read until `want` takes a frame. A refusal or an `unsupported` that
    /// `want` doesn't take fails the test, as does the connection's end.
    fn until(&mut self, what: &str, mut want: impl FnMut(&Msg, &Self) -> bool) -> Msg {
        let mut patience = Patience::new(what);
        loop {
            patience.tick(|| format!("heard {:?}, output {:?}", self.heard, self.text()));
            match self.rx.recv_timeout(POLL) {
                Ok(Heard::Frame(m)) => {
                    if let Msg::Output { offset, bytes } = &m {
                        self.output.extend(bytes);
                        self.end = self.end.max(offset + bytes.len() as u64);
                    }
                    self.heard
                        .push(format!("{m:?}").chars().take(100).collect());
                    if want(&m, self) {
                        return m;
                    }
                    assert!(
                        !matches!(m, Msg::Refused { .. } | Msg::Unsupported { .. }),
                        "waiting for {what}, the other side said {m:?}; heard {:?}",
                        self.heard
                    );
                }
                Ok(Heard::Skipped) => self.heard.push("(skipped)".into()),
                Ok(Heard::Ended(e)) => panic!(
                    "the connection ended waiting for {what}: {e}; heard {:?}",
                    self.heard
                ),
                Err(_) => {}
            }
        }
    }

    /// Whether the connection has ended, without waiting.
    fn has_ended(&mut self) -> bool {
        while let Ok(h) = self.rx.try_recv() {
            if let Heard::Ended(_) = h {
                return true;
            }
        }
        false
    }

    fn pong(&mut self, n: u64) {
        self.send_msg(&Msg::Ping { n });
        self.until(
            &format!("pong {n}"),
            |m, _| matches!(m, Msg::Pong { n: got } if *got == n),
        );
    }
}

fn welcomed(raw: &mut Raw, role: &str) {
    raw.until(&format!("the {role}'s welcome"), |m, _| {
        matches!(m, Msg::Welcome { .. })
    });
}

/// The roles a raw connection can take without being the jar's program.
fn every_client_role() -> [(Role, &'static [u8], &'static str); 3] {
    [
        (Role::Owner, TOKEN, "owner"),
        (Role::Reader, TOKEN, "reader"),
        (Role::Lookup, b"", "lookup"),
    ]
}

/// "The `hello`": capabilities follow the token, and version 1 ignores them.
/// Mutation that turns it red: the `hello` decoder refusing bytes after the
/// token (`Cursor::hello` in `proto.rs`). The program's role is in
/// [`a_program_meets_the_growth_rules`].
#[test]
fn a_hello_with_capabilities_is_welcomed_in_every_role() {
    let jar = Jar::start(&["/bin/sh", "-c", ECHO]);
    for (role, token, name) in every_client_role() {
        let mut raw = jar.raw(&hello_with_capabilities(role, token));
        welcomed(&mut raw, name);
        raw.pong(1);
    }
}

/// "A payload grows only at its end": every fixed payload a client sends is
/// read field by field, and what follows its last field is ignored. Mutation
/// that turns it red: `proto::decode` refusing a fixed payload with bytes left
/// after its last field.
#[test]
fn every_fixed_payload_a_client_sends_is_read_as_before_when_grown() {
    let mut jar = Jar::start(&["/bin/sh", "-c", ECHO]);
    let mut owner = jar.owner();
    welcomed(&mut owner, "owner");
    owner.send(&grown(&Msg::Replay { from: 0 }));
    owner.send_msg(&Msg::Input {
        bytes: b"one\n".to_vec(),
    });
    owner.until("the program's answer", |_, s| s.text().contains("got=one"));
    owner.send(&grown(&Msg::Resize {
        rows: 30,
        cols: 100,
        px_w: 0,
        px_h: 0,
    }));
    owner.until("the grown resize", |m, _| {
        matches!(
            m,
            Msg::Resized {
                rows: 30,
                cols: 100,
                ..
            }
        )
    });
    owner.send(&grown(&Msg::Ping { n: 7 }));
    owner.until("the grown ping's pong", |m, _| {
        matches!(m, Msg::Pong { n: 7 })
    });
    let end = owner.end;
    owner.send(&grown(&Msg::Ack { offset: end }));
    // An ack has no answer: the connection carries on, nothing refused.
    owner.pong(8);
    owner.send(&grown(&Msg::Describe));
    owner.until("the grown describe's description", |m, _| {
        matches!(m, Msg::Description { fields } if fields.iter().any(|(k, _)| k == "program"))
    });
    // A reader's replay comes before the snapshot, which lets the jar drop
    // what precedes it (`conn.rs`, `StoreSnapshot`).
    let mut lookup = jar.raw(&plain_hello(Role::Lookup, b""));
    welcomed(&mut lookup, "lookup");
    lookup.send(&grown(&Msg::Describe));
    lookup.until("a lookup's grown describe answered", |m, _| {
        matches!(m, Msg::Description { .. })
    });
    let mut reader = jar.raw(&plain_hello(Role::Reader, TOKEN));
    welcomed(&mut reader, "reader");
    reader.send(&grown(&Msg::Replay { from: 0 }));
    reader.until("a reader's grown replay", |_, s| {
        s.text().contains("got=one")
    });
    let snap = Snapshot {
        format: SNAPSHOT_VT,
        offset: end,
        rows: 30,
        cols: 100,
        blob: b"\x1b[2Jgrown".to_vec(),
    };
    owner.send_msg(&Msg::StoreSnapshot(snap.clone()));
    owner.send(&grown(&Msg::FetchSnapshot));
    owner.until(
        "the stored snapshot",
        |m, _| matches!(m, Msg::Snapshot(Some(s)) if *s == snap),
    );
    owner.until("the end of the snapshots", |m, _| {
        matches!(m, Msg::Snapshot(None))
    });

    owner.send(&grown(&Msg::Signal {
        signal: JarSignal::Terminate as i32,
    }));
    owner.until("the program's exit", |m, _| {
        matches!(m, Msg::Exited { signaled: true, .. })
    });
    owner.send(&grown(&Msg::AckExit));
    jar.ends();
}

/// "Critical and ancillary messages": an ancillary kind the jar doesn't
/// know is skipped, from every role, and the connection goes on. Mutation
/// that turns it red: `proto::decode` reading every unknown kind as critical,
/// or `run_conn` ending the connection on a skipped frame.
#[test]
fn an_unknown_ancillary_kind_is_skipped_in_every_role() {
    let jar = Jar::start(&["/bin/sh", "-c", ECHO]);
    for (role, token, name) in every_client_role() {
        let mut raw = jar.raw(&plain_hello(role, token));
        welcomed(&mut raw, name);
        raw.send(&frame(LATER_CLIENT_KIND, 0, b"a later notice"));
        // `until` fails on an `unsupported` or a refusal before the pong.
        raw.pong(2);
    }
}

/// "Critical and ancillary messages": a critical kind the jar doesn't know
/// is answered `unsupported`, from every role, and the connection is kept: the
/// next request is answered on it. Mutation that turns it red: `run_conn`
/// ending the connection on `ReadError::UnknownCritical`.
#[test]
fn an_unknown_critical_kind_is_answered_unsupported_and_the_connection_kept() {
    let jar = Jar::start(&["/bin/sh", "-c", ECHO]);
    for (role, token, name) in every_client_role() {
        let mut raw = jar.raw(&plain_hello(role, token));
        welcomed(&mut raw, name);
        raw.send(&frame(LATER_CLIENT_KIND, CRITICAL, b"a later request"));
        raw.until(
            &format!("the {name}'s unsupported"),
            |m, _| matches!(m, Msg::Unsupported { kind } if *kind == LATER_CLIENT_KIND),
        );
        raw.pong(3);
    }
}

/// The program's own role meets the same rules: a `hello` with capabilities, an
/// ancillary kind skipped, a critical one answered `unsupported` on a kept
/// connection, and fixed payloads grown at their end. The program is this
/// test binary, run by the jar as [`program_role_helper`], which prints what
/// it heard. Mutation that turns it red: any of the three above.
#[test]
fn a_program_meets_the_growth_rules() {
    let me = std::env::current_exe().expect("this test binary");
    let me = me.to_str().expect("a UTF-8 path");
    let mut jar = Jar::start_env(
        &[
            me,
            "program_role_helper",
            "--exact",
            "--nocapture",
            "--test-threads=1",
        ],
        &[(HELPER, "1")],
    );
    let mut owner = jar.owner();
    welcomed(&mut owner, "owner");
    owner.send_msg(&Msg::Replay { from: 0 });
    owner.until("the program's report", |_, s| {
        let t = s.text();
        t.contains("GROWTH done") || t.contains("GROWTH failed")
    });
    let text = owner.text();
    for line in [
        "GROWTH welcome",
        "GROWTH unsupported 250",
        "GROWTH pong 7",
        "GROWTH described",
        "GROWTH done",
    ] {
        assert!(
            text.contains(line),
            "the program didn't say {line:?}: {text:?}"
        );
    }
    owner.until("the program's exit", |m, _| matches!(m, Msg::Exited { .. }));
    owner.send_msg(&Msg::AckExit);
    jar.ends();
}

/// Not a test of its own: the program [`a_program_meets_the_growth_rules`]
/// starts, when the jar runs this binary with [`HELPER`] set. Anywhere else it
/// does nothing.
#[test]
fn program_role_helper() {
    if std::env::var_os(HELPER).is_none() {
        return;
    }
    let say = |w: &str| {
        let mut out = std::io::stdout();
        let _ = writeln!(out, "GROWTH {w}");
        let _ = out.flush();
    };
    let Some(socket) = std::env::var_os("SPYC_JAR_SOCKET") else {
        say("failed: no SPYC_JAR_SOCKET");
        return;
    };
    let mut s = UnixStream::connect(&socket).expect("the jar's socket");
    s.set_read_timeout(Some(Duration::from_secs(60)))
        .expect("a read timeout");
    let mut r = s.try_clone().expect("clone");
    let mut next = |what: &str, want: &dyn Fn(&Msg) -> bool| -> bool {
        loop {
            match proto::read_msg(&mut r) {
                Ok(Some(m)) if want(&m) => return true,
                Ok(Some(Msg::Refused { reason, why })) => {
                    say(&format!(
                        "failed: refused ({reason}) waiting for {what}: {why}"
                    ));
                    return false;
                }
                Ok(Some(Msg::Unsupported { kind })) => {
                    say(&format!("failed: unsupported {kind} waiting for {what}"));
                    return false;
                }
                Ok(_) => {}
                Err(e) => {
                    say(&format!("failed: {e} waiting for {what}"));
                    return false;
                }
            }
        }
    };
    s.write_all(&hello_with_capabilities(Role::Program, b""))
        .expect("the hello");
    if !next("the welcome", &|m| matches!(m, Msg::Welcome { .. })) {
        return;
    }
    say("welcome");
    s.write_all(&frame(LATER_CLIENT_KIND, 0, b"a later notice"))
        .expect("an ancillary frame");
    s.write_all(&frame(LATER_CLIENT_KIND, CRITICAL, b"a later request"))
        .expect("a critical frame");
    if !next(
        "unsupported",
        &|m| matches!(m, Msg::Unsupported { kind } if *kind == LATER_CLIENT_KIND),
    ) {
        return;
    }
    say("unsupported 250");
    s.write_all(&grown(&Msg::Ping { n: 7 }))
        .expect("a grown ping");
    if !next("the pong", &|m| matches!(m, Msg::Pong { n: 7 })) {
        return;
    }
    say("pong 7");
    s.write_all(&grown(&Msg::Describe))
        .expect("a grown describe");
    if !next("the description", &|m| matches!(m, Msg::Description { .. })) {
        return;
    }
    say("described");
    say("done");
}

/// "The `hello`": the roles are owner 1, reader 2, lookup 3 and program 4. A
/// role the jar doesn't know is refused, never taken for one it knows, so a
/// later role that holds less than a reader can't be given a reader's rights
/// by a version-1 jar. Mutation that turns it red: `Role::from_wire` reading
/// 5 as a reader.
#[test]
fn a_role_the_jar_does_not_know_is_refused() {
    let jar = Jar::start(&["/bin/sh", "-c", ECHO]);
    let mut hello = plain_hello(Role::Reader, TOKEN);
    // The role byte: after the length (4), the kind and flags (2), and the
    // version (2).
    hello[8] = 5;
    let mut raw = jar.raw(&hello);
    let got = raw.until("the answer to a later role", |m, _| {
        matches!(m, Msg::Refused { .. } | Msg::Welcome { .. })
    });
    assert!(
        matches!(
            got,
            Msg::Refused {
                reason: proto::reason::INVALID,
                ..
            }
        ),
        "a role version 1 doesn't know is refused with reason 8: {got:?}"
    );
}

/// A seeded generator, so a failing relay run can be run again.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, n: u64) -> u64 {
        self.next() % n.max(1)
    }
}

/// Copy `from` to `to` in chunks of random size, a random pause before
/// each, as a forwarded socket over a slow link delivers them; end `to`'s
/// writing half when `from` ends.
fn pump(mut from: UnixStream, mut to: UnixStream, mut rng: Rng) {
    let mut buf = vec![0u8; 1 << 16];
    loop {
        let n = match from.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => n,
        };
        let mut sent = 0;
        while sent < n {
            // Mostly small chunks, a byte at a time among them.
            let most = if rng.below(4) == 0 { 4096 } else { 16 };
            let chunk = usize::try_from(1 + rng.below(most))
                .unwrap_or(1)
                .min(n - sent);
            std::thread::sleep(Duration::from_micros(rng.below(2000)));
            if to.write_all(&buf[sent..sent + chunk]).is_err() {
                return;
            }
            sent += chunk;
        }
    }
    let _ = to.shutdown(std::net::Shutdown::Write);
}

/// A relay at `listen` to the jar at `jar`: every connection made to it is
/// carried both ways by [`pump`].
fn relay(listen: &Path, jar: PathBuf, seed: u64) {
    let listener = UnixListener::bind(listen).expect("bind the relay");
    std::thread::spawn(move || {
        for (n, conn) in (0u64..).zip(listener.incoming()) {
            let Ok(client) = conn else {
                return;
            };
            let up = connect_when_ready(&jar);
            let (c2, u2) = (
                client.try_clone().expect("clone"),
                up.try_clone().expect("clone"),
            );
            let (one, two) = ((seed ^ (n << 1)) | 1, (seed ^ (n << 1) ^ 0x5555) | 1);
            std::thread::spawn(move || pump(client, up, Rng(one)));
            std::thread::spawn(move || pump(u2, c2, Rng(two)));
        }
    });
}

/// Read `client` until `want` takes a frame, acknowledging output.
fn client_until(
    client: &mut Client,
    seen: &mut Vec<u8>,
    what: &str,
    want: impl Fn(&Msg, &[u8]) -> bool,
) -> Msg {
    let mut patience = Patience::new(what);
    loop {
        patience.tick(|| format!("output so far {:?}", String::from_utf8_lossy(seen)));
        let Some(m) = client
            .recv(POLL)
            .unwrap_or_else(|e| panic!("the connection ended waiting for {what}: {e:#}"))
        else {
            continue;
        };
        if let Msg::Output { offset, bytes } = &m {
            seen.extend(bytes);
            let _ = client.send(&Msg::Ack {
                offset: offset + bytes.len() as u64,
            });
        }
        if want(&m, seen) {
            return m;
        }
        if let Msg::Refused { reason, why } = &m {
            panic!("waiting for {what}, refused ({reason}): {why}");
        }
    }
}

/// "Messages are length-prefixed": a frame is read whole however its bytes
/// arrive. An owner's whole life with its jar, through a relay that cuts
/// every write into pieces of random size and delays each: the welcome,
/// replay, input and output, a resize, a snapshot stored and fetched back,
/// a lookup's description, an upgrade, a signal, the exit and its
/// collection. The seed is printed, and `SPYC_RELAY_SEED` runs one again.
/// Mutation that turns it red: `proto::read_msg_max` reading a frame's body
/// with one `read` rather than `read_exact`.
#[test]
fn the_owner_flow_survives_a_relay_that_rechunks_and_delays() {
    let seed = std::env::var("SPYC_RELAY_SEED")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or_else(|| {
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(1, |d| d.subsec_nanos().into())
                | 1
        });
    eprintln!("relay seed {seed} (SPYC_RELAY_SEED={seed} runs it again)");
    let mut jar = Jar::start(&["/bin/sh", "-c", ECHO]);
    let relayed = jar.dir.path().join("r.sock");
    relay(&relayed, jar.socket.clone(), seed);

    let (mut owner, welcome) =
        Client::connect(&relayed, Role::Owner, WAIT, TOKEN).expect("an owner through the relay");
    assert!(matches!(welcome, Msg::Welcome { .. }), "{welcome:?}");
    let mut seen = Vec::new();
    owner.send(&Msg::Replay { from: 0 }).unwrap();
    owner
        .send(&Msg::Input {
            bytes: b"one\n".to_vec(),
        })
        .unwrap();
    client_until(&mut owner, &mut seen, "the first answer", |_, s| {
        String::from_utf8_lossy(s).contains("got=one")
    });
    owner
        .send(&Msg::SetInfo {
            key: "label".into(),
            value: "relayed".into(),
        })
        .unwrap();
    owner
        .send(&Msg::Resize {
            rows: 33,
            cols: 101,
            px_w: 0,
            px_h: 0,
        })
        .unwrap();
    client_until(&mut owner, &mut seen, "the resize", |m, _| {
        matches!(
            m,
            Msg::Resized {
                rows: 33,
                cols: 101,
                ..
            }
        )
    });
    let blob: Vec<u8> = (0..32_768u32).map(|i| (i % 251) as u8).collect();
    let snap = Snapshot {
        format: SNAPSHOT_VT,
        offset: 0,
        rows: 33,
        cols: 101,
        blob,
    };
    owner.send(&Msg::StoreSnapshot(snap.clone())).unwrap();
    owner.send(&Msg::FetchSnapshot).unwrap();
    client_until(
        &mut owner,
        &mut seen,
        "the snapshot back whole",
        |m, _| matches!(m, Msg::Snapshot(Some(s)) if *s == snap),
    );
    owner.send(&Msg::Ping { n: 41 }).unwrap();
    client_until(&mut owner, &mut seen, "the pong", |m, _| {
        matches!(m, Msg::Pong { n: 41 })
    });
    let fields = spyc_jar::client::describe(&relayed).expect("a lookup through the relay");
    assert!(
        fields.iter().any(|(k, v)| k == "label" && v == "relayed"),
        "{fields:?}"
    );

    let next = jar.dir.path().join("jar-next");
    std::fs::copy(env!("CARGO_BIN_EXE_spyc-jar"), &next).expect("copy the jar");
    owner
        .send(&Msg::Upgrade {
            binary: next.display().to_string(),
        })
        .unwrap();
    client_until(&mut owner, &mut seen, "the upgrade's answer", |m, _| {
        matches!(m, Msg::Upgraded { .. })
    });
    owner
        .send(&Msg::Input {
            bytes: b"two\n".to_vec(),
        })
        .unwrap();
    client_until(
        &mut owner,
        &mut seen,
        "an answer after the upgrade",
        |_, s| String::from_utf8_lossy(s).contains("got=two"),
    );
    owner
        .send(&Msg::Signal {
            signal: JarSignal::Terminate as i32,
        })
        .unwrap();
    client_until(&mut owner, &mut seen, "the exit", |m, _| {
        matches!(m, Msg::Exited { .. })
    });
    owner.send(&Msg::AckExit).unwrap();
    jar.ends();
}

// The other direction: a jar from later, faked, and this build's clients.

/// A jar that speaks for a test: it listens, and each connection is handed
/// to the test with its `hello` read.
struct FakeJar {
    dir: tempfile::TempDir,
    socket: PathBuf,
    conns: mpsc::Receiver<(UnixStream, Msg)>,
}

impl FakeJar {
    fn new() -> Self {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::Builder::new()
            .prefix("jf")
            .permissions(std::fs::Permissions::from_mode(0o700))
            .tempdir_in("/tmp")
            .expect("a directory under /tmp");
        let socket = dir.path().join("f.sock");
        let listener = UnixListener::bind(&socket).expect("bind the fake jar");
        let (tx, conns) = mpsc::channel();
        std::thread::spawn(move || {
            for conn in listener.incoming() {
                let Ok(mut conn) = conn else {
                    return;
                };
                let Ok(Some(hello)) = proto::read_msg(&mut conn) else {
                    continue;
                };
                if tx.send((conn, hello)).is_err() {
                    return;
                }
            }
        });
        Self { dir, socket, conns }
    }

    /// The next connection, and its `hello`.
    fn next(&self) -> (UnixStream, Msg) {
        let mut patience = Patience::new("a connection to the fake jar");
        loop {
            patience.tick(String::new);
            if let Ok(c) = self.conns.recv_timeout(POLL) {
                return c;
            }
        }
    }

    fn token_file(&self) -> PathBuf {
        let path = self.dir.path().join("token");
        std::fs::write(&path, TOKEN).expect("write the token");
        path
    }
}

/// A later jar's `welcome`: an ancillary frame of a kind version 1 doesn't
/// know before it and after it, and its payload grown at its end.
fn later_welcome(conn: &mut UnixStream) {
    conn.write_all(&frame(LATER_JAR_KIND, 0, b"before the welcome"))
        .expect("an ancillary frame");
    conn.write_all(&grown(&Msg::Welcome {
        version: 1,
        child_pid: 4242,
        head: 0,
        base: 0,
        rows: 24,
        cols: 80,
    }))
    .expect("the welcome");
    conn.write_all(&frame(LATER_JAR_KIND, 0, b"after the welcome"))
        .expect("an ancillary frame");
}

/// What the fake jar hears from its client, read on a thread of its own.
fn heard_from(conn: &UnixStream) -> Raw {
    Raw::over(conn.try_clone().expect("clone"))
}

/// Answer every lookup that comes to `jar` with `fields`, on a thread.
fn answer_lookups(jar: FakeJar, fields: Vec<(String, String)>) {
    std::thread::spawn(move || {
        while let Ok((mut conn, _)) = jar.conns.recv() {
            later_welcome(&mut conn);
            let mut r = conn.try_clone().expect("clone");
            if matches!(proto::read_msg(&mut r), Ok(Some(Msg::Describe))) {
                let _ = proto::write_msg(
                    &mut conn,
                    &Msg::Description {
                        fields: fields.clone(),
                    },
                );
            }
        }
        drop(jar.dir);
    });
}

/// The attach client in a terminal of its own.
struct Attached {
    child: Box<dyn portable_pty::Child + Send + Sync>,
    shown: std::sync::Arc<std::sync::Mutex<Vec<u8>>>,
    _master: Box<dyn portable_pty::MasterPty + Send>,
}

impl Attached {
    fn start(socket: &Path, token_file: &Path) -> Self {
        use portable_pty::{CommandBuilder, PtySize, native_pty_system};
        let pair = native_pty_system()
            .openpty(PtySize {
                rows: 24,
                cols: 80,
                pixel_width: 0,
                pixel_height: 0,
            })
            .expect("a pty");
        let mut cmd = CommandBuilder::new(env!("CARGO_BIN_EXE_spyc-jar"));
        cmd.arg("attach");
        cmd.arg(socket);
        cmd.arg(token_file);
        let child = pair
            .slave
            .spawn_command(cmd)
            .expect("start the attach client");
        drop(pair.slave);
        let mut reader = pair.master.try_clone_reader().expect("the pty's reader");
        let shown = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let into = std::sync::Arc::clone(&shown);
        std::thread::spawn(move || {
            let mut buf = [0u8; 4096];
            while let Ok(n) = reader.read(&mut buf) {
                if n == 0 {
                    break;
                }
                into.lock().unwrap().extend_from_slice(&buf[..n]);
            }
        });
        Self {
            child,
            shown,
            _master: pair.master,
        }
    }

    fn shown(&self) -> String {
        String::from_utf8_lossy(&self.shown.lock().unwrap()).into_owned()
    }

    fn wait_shown(&self, needle: &str) {
        let mut patience = Patience::new(format!("the attach client to show {needle:?}"));
        while !self.shown().contains(needle) {
            patience.tick(|| format!("it showed {:?}", self.shown()));
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn wait_ended(&mut self) {
        let mut patience = Patience::new("the attach client to end");
        while self.child.try_wait().ok().flatten().is_none() {
            patience.tick(|| format!("it showed {:?}", self.shown()));
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

impl Drop for Attached {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// The attach client meets a later jar: ancillary kinds it doesn't know
/// around a grown `welcome`, and every fixed payload it reads grown at its
/// end. It shows the program's output, and collects the grown `exited`.
/// Mutation that turns it red: `Client::recv` taking a skipped frame for the
/// connection's end, or `proto::decode` refusing bytes after a fixed payload.
#[test]
fn the_attach_client_reads_a_later_jars_grown_and_unknown_frames() {
    let jar = FakeJar::new();
    let token = jar.token_file();
    let mut client = Attached::start(&jar.socket, &token);
    let (mut conn, hello) = jar.next();
    assert!(
        matches!(
            hello,
            Msg::Hello {
                role: Role::Owner,
                ..
            }
        ),
        "{hello:?}"
    );
    later_welcome(&mut conn);
    let mut heard = heard_from(&conn);
    heard.until("the attach client's replay", |m, _| {
        matches!(m, Msg::Replay { .. })
    });
    let first = b"first-line\r\n";
    proto::write_msg(
        &mut conn,
        &Msg::Output {
            offset: 0,
            bytes: first.to_vec(),
        },
    )
    .unwrap();
    let at = first.len() as u64;
    for msg in [
        Msg::Resized {
            offset: at,
            rows: 24,
            cols: 80,
        },
        Msg::Foreground { pgid: 4242 },
        Msg::Pong { n: 1 },
        Msg::Gap { from: at, to: at },
        Msg::Snapshot(None),
    ] {
        conn.write_all(&grown(&msg)).unwrap();
    }
    conn.write_all(&frame(LATER_JAR_KIND, 0, b"a later notice"))
        .unwrap();
    proto::write_msg(
        &mut conn,
        &Msg::Output {
            offset: at,
            bytes: b"second-line\r\n".to_vec(),
        },
    )
    .unwrap();
    client.wait_shown("second-line");
    conn.write_all(&grown(&Msg::Exited {
        code: 0,
        signaled: false,
    }))
    .unwrap();
    heard.until("the attach client's ack of the exit", |m, _| {
        matches!(m, Msg::AckExit)
    });
    client.wait_shown("the program exited");
    client.wait_ended();
}

/// A critical kind the attach client doesn't know, from a later jar. Version
/// 1 says only what a jar does with one; the rule
/// `docs/drafts/JAR_V1_EXTENSIBILITY.md` proposes for a client is that it
/// carries on or ends its connection, and never keeps a connection it has
/// stopped reading, which holds the jar's lease with nothing behind it. This
/// holds the attach client to that rule and says which it did.
#[test]
fn the_attach_client_meeting_an_unknown_critical_kind_carries_on_or_lets_go() {
    let jar = FakeJar::new();
    let token = jar.token_file();
    let client = Attached::start(&jar.socket, &token);
    let (mut conn, _) = jar.next();
    later_welcome(&mut conn);
    let mut heard = heard_from(&conn);
    heard.until("the attach client's replay", |m, _| {
        matches!(m, Msg::Replay { .. })
    });
    // A lookup asking why the connection went is answered, naming no reason.
    answer_lookups(jar, vec![("pid".into(), "4242".into())]);
    let before = b"before-line\r\n";
    proto::write_msg(
        &mut conn,
        &Msg::Output {
            offset: 0,
            bytes: before.to_vec(),
        },
    )
    .unwrap();
    client.wait_shown("before-line");
    conn.write_all(&frame(LATER_JAR_KIND, CRITICAL, b"a later order"))
        .unwrap();
    let _ = proto::write_msg(
        &mut conn,
        &Msg::Output {
            offset: before.len() as u64,
            bytes: b"after-line\r\n".to_vec(),
        },
    );
    let mut patience = Patience::new("the attach client to carry on or let its connection go");
    loop {
        if client.shown().contains("after-line") {
            eprintln!("the attach client carried on past the critical kind");
            break;
        }
        if heard.has_ended() {
            eprintln!(
                "the attach client let its connection go: {:?}",
                client.shown()
            );
            break;
        }
        patience.tick(|| client.shown());
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// "`refused`": a client reads a reason it doesn't know as 0. The attach
/// client refused with a reason from later ends, and doesn't take it for one
/// it acts on: reason 2 has it ask again.
#[test]
fn the_attach_client_refused_with_an_unknown_reason_ends() {
    let jar = FakeJar::new();
    let token = jar.token_file();
    let mut client = Attached::start(&jar.socket, &token);
    let (mut conn, _) = jar.next();
    proto::write_msg(
        &mut conn,
        &Msg::Refused {
            reason: 999,
            why: "a reason from later".into(),
        },
    )
    .unwrap();
    drop(conn);
    client.wait_ended();
    assert!(
        jar.conns.try_recv().is_err(),
        "the attach client asked again after a reason it doesn't know, as for reason 2"
    );
}

/// The lookup an agent's MCP proxy asks its jar (`client::describe`, under
/// spyc's `owner_mcp`), against a later jar: ancillary kinds around a grown
/// `welcome` and before the answer, and a description with a key version 1
/// doesn't name. Every pair comes back, the unknown key and `owner_mcp` among
/// them. Mutation that turns it red: `Client::recv` taking a skipped frame for
/// the end, or `Cursor::description` keeping only keys it knows.
#[test]
fn a_lookup_reads_a_later_jars_description_whole() {
    let jar = FakeJar::new();
    let socket = jar.socket.clone();
    let asked = std::thread::spawn(move || spyc_jar::client::describe(&socket));
    let (mut conn, hello) = jar.next();
    assert!(
        matches!(
            hello,
            Msg::Hello {
                role: Role::Lookup,
                ..
            }
        ),
        "{hello:?}"
    );
    later_welcome(&mut conn);
    let mut heard = heard_from(&conn);
    heard.until("the describe", |m, _| matches!(m, Msg::Describe));
    conn.write_all(&frame(LATER_JAR_KIND, 0, b"a later notice"))
        .unwrap();
    proto::write_msg(
        &mut conn,
        &Msg::Description {
            fields: vec![
                ("pid".into(), "4242".into()),
                ("listening".into(), "tcp 127.0.0.1:8080".into()),
                ("owner_mcp".into(), "/tmp/spyc-later/mcp.sock".into()),
            ],
        },
    )
    .unwrap();
    let fields = asked.join().expect("the lookup").expect("a description");
    for key in ["pid", "listening", "owner_mcp"] {
        assert!(fields.iter().any(|(k, _)| k == key), "no {key}: {fields:?}");
    }
}

/// The same lookup refused with a reason from later: an error carrying the
/// reason as sent, which no caller takes for one it acts on.
#[test]
fn a_lookup_refused_with_an_unknown_reason_is_an_error() {
    let jar = FakeJar::new();
    let socket = jar.socket.clone();
    let asked = std::thread::spawn(move || spyc_jar::client::describe(&socket));
    let (mut conn, _) = jar.next();
    proto::write_msg(
        &mut conn,
        &Msg::Refused {
            reason: 999,
            why: "a reason from later".into(),
        },
    )
    .unwrap();
    let e = asked
        .join()
        .expect("the lookup")
        .expect_err("a refusal is no description");
    assert_eq!(
        e.downcast_ref::<Refusal>().map(|r| r.reason),
        Some(999),
        "{e:#}"
    );
}

/// The same lookup meets a critical kind it doesn't know before its answer:
/// under the rule proposed for a client it ends or carries on, and doesn't
/// hang. Says which it did.
#[test]
fn a_lookup_meeting_an_unknown_critical_kind_ends_or_carries_on() {
    let jar = FakeJar::new();
    let socket = jar.socket.clone();
    let asked = std::thread::spawn(move || spyc_jar::client::describe(&socket));
    let (mut conn, _) = jar.next();
    later_welcome(&mut conn);
    let mut heard = heard_from(&conn);
    heard.until("the describe", |m, _| matches!(m, Msg::Describe));
    conn.write_all(&frame(LATER_JAR_KIND, CRITICAL, b"a later order"))
        .unwrap();
    let _ = proto::write_msg(
        &mut conn,
        &Msg::Description {
            fields: vec![("pid".into(), "4242".into())],
        },
    );
    let mut patience = Patience::new("the lookup to end");
    while !asked.is_finished() {
        patience.tick(String::new);
        std::thread::sleep(Duration::from_millis(20));
    }
    match asked.join().expect("the lookup") {
        Ok(fields) => eprintln!("the lookup carried on: {fields:?}"),
        Err(e) => eprintln!("the lookup ended: {e:#}"),
    }
}

// The jar-side sentence of the frame rule, for every client that asked for
// nothing.

/// The kinds version 1 names from a jar to a client (`JAR_PROTOCOL.md`, the
/// kind table): `welcome` 64 to `detached` 77.
const VERSION_1_JAR_KINDS: std::ops::RangeInclusive<u8> = 64..=77;

/// Listen at `listen` and carry every connection to the jar at `jar`
/// unchanged, noting the kind and the flags of each frame the jar sends.
fn tap(listen: &Path, jar: PathBuf) -> std::sync::Arc<std::sync::Mutex<Vec<(u8, u8)>>> {
    let listener = UnixListener::bind(listen).expect("bind the tap");
    let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let noted = std::sync::Arc::clone(&seen);
    std::thread::spawn(move || {
        for client in listener.incoming() {
            let Ok(client) = client else { return };
            // The jar may not listen yet: [`Jar::start`] doesn't wait for it.
            let upstream = connect_when_ready(&jar);
            let (Ok(mut from_client), Ok(mut to_jar)) = (client.try_clone(), upstream.try_clone())
            else {
                return;
            };
            std::thread::spawn(move || {
                let _ = std::io::copy(&mut from_client, &mut to_jar);
                let _ = to_jar.shutdown(std::net::Shutdown::Write);
            });
            let noted = std::sync::Arc::clone(&noted);
            std::thread::spawn(move || {
                let (mut from_jar, mut to_client) = (upstream, client);
                loop {
                    let mut len = [0u8; 4];
                    if from_jar.read_exact(&mut len).is_err() {
                        break;
                    }
                    let mut body = vec![0; u32::from_be_bytes(len) as usize];
                    if from_jar.read_exact(&mut body).is_err() {
                        break;
                    }
                    if let [kind, flags, ..] = body[..] {
                        noted.lock().unwrap().push((kind, flags));
                    }
                    if to_client.write_all(&len).is_err() || to_client.write_all(&body).is_err() {
                        break;
                    }
                }
                let _ = to_client.shutdown(std::net::Shutdown::Write);
            });
        }
    });
    seen
}

/// The frame rule's jar-side sentence: a jar sends a critical kind version 1
/// doesn't name only to a connection whose `hello` listed the capability that
/// brings it. An owner, a reader and lookups that list none, through a tap
/// that notes every frame the jar sends them, over the owner's whole flow:
/// replay, input, a resize, a snapshot, a ping, descriptions, an upgrade, a
/// signal, the exit. Every frame is of a kind version 1 names, or ancillary.
/// Mutation that turns it red: the jar's greeting (`accept.rs`, `greeting`)
/// adding a critical frame of kind 251 after each `welcome`.
#[test]
fn a_jar_sends_no_unnamed_critical_kind_to_a_connection_that_asked_for_none() {
    let mut jar = Jar::start(&["/bin/sh", "-c", ECHO]);
    let tapped = jar.dir.path().join("t.sock");
    let seen = tap(&tapped, jar.socket.clone());

    let (mut owner, _) = Client::connect(&tapped, Role::Owner, WAIT, TOKEN).expect("an owner");
    let (reader, _) = Client::connect(&tapped, Role::Reader, WAIT, TOKEN).expect("a reader");
    reader.send(&Msg::Replay { from: 0 }).unwrap();
    let mut reader = reader;
    std::thread::spawn(move || while reader.recv(POLL).is_ok() {});
    let mut output = Vec::new();
    owner.send(&Msg::Replay { from: 0 }).unwrap();
    owner
        .send(&Msg::Input {
            bytes: b"one\n".to_vec(),
        })
        .unwrap();
    client_until(&mut owner, &mut output, "the first answer", |_, s| {
        String::from_utf8_lossy(s).contains("got=one")
    });
    owner
        .send(&Msg::Resize {
            rows: 30,
            cols: 90,
            px_w: 0,
            px_h: 0,
        })
        .unwrap();
    client_until(&mut owner, &mut output, "the resize", |m, _| {
        matches!(
            m,
            Msg::Resized {
                rows: 30,
                cols: 90,
                ..
            }
        )
    });
    let snap = Snapshot {
        format: SNAPSHOT_VT,
        offset: 0,
        rows: 30,
        cols: 90,
        blob: b"\x1b[H".to_vec(),
    };
    owner.send(&Msg::StoreSnapshot(snap.clone())).unwrap();
    owner.send(&Msg::FetchSnapshot).unwrap();
    client_until(
        &mut owner,
        &mut output,
        "the snapshot",
        |m, _| matches!(m, Msg::Snapshot(Some(s)) if *s == snap),
    );
    owner.send(&Msg::Ping { n: 3 }).unwrap();
    client_until(&mut owner, &mut output, "the pong", |m, _| {
        matches!(m, Msg::Pong { n: 3 })
    });
    owner.send(&Msg::Describe).unwrap();
    client_until(
        &mut owner,
        &mut output,
        "the owner's description",
        |m, _| matches!(m, Msg::Description { .. }),
    );
    spyc_jar::client::describe(&tapped).expect("a lookup's description");
    let next = jar.dir.path().join("jar-next");
    std::fs::copy(env!("CARGO_BIN_EXE_spyc-jar"), &next).expect("copy the jar");
    owner
        .send(&Msg::Upgrade {
            binary: next.display().to_string(),
        })
        .unwrap();
    client_until(&mut owner, &mut output, "the upgrade", |m, _| {
        matches!(m, Msg::Upgraded { .. })
    });
    spyc_jar::client::describe(&tapped).expect("a lookup after the upgrade");
    owner
        .send(&Msg::Signal {
            signal: JarSignal::Terminate as i32,
        })
        .unwrap();
    client_until(&mut owner, &mut output, "the exit", |m, _| {
        matches!(m, Msg::Exited { .. })
    });
    owner.send(&Msg::AckExit).unwrap();
    jar.ends();

    let seen = seen.lock().unwrap().clone();
    assert!(
        seen.iter().any(|(kind, _)| *kind == 74),
        "premise: the tap saw the upgrade's `upgraded`: {seen:?}"
    );
    let unnamed: Vec<_> = seen
        .iter()
        .filter(|(kind, flags)| !VERSION_1_JAR_KINDS.contains(kind) && flags & CRITICAL != 0)
        .collect();
    assert!(
        unnamed.is_empty(),
        "critical kinds version 1 doesn't name, sent unasked: {unnamed:?}"
    );
}
