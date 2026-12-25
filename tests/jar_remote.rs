#![cfg(unix)]
// Helpers outside `#[test]` fns, where `.config/clippy.toml`'s test allowance stops.
#![allow(clippy::unwrap_used)]

//! A jar reached through OpenSSH, as a remote tab will reach one (#2182):
//! today's jar behind a Unix-socket forward of a real `ssh` connection, and
//! the harness's fault points on that connection (`common/ssh_host.rs`).
//! The spike's runs, as tests: an attach over the forward, the link killed
//! mid-output, the link stalled past the jar's deadline, and a reverse
//! forward dropped. Then the harness's harder hosts: a slow link, a link that
//! goes down and comes back, and a host that refuses forwarding. Each skips,
//! saying why, where OpenSSH can't run; on CI's Linux jobs it fails instead.

use std::ffi::OsStr;
use std::fmt::Write as _;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use portable_pty::{PtySize, native_pty_system};
use spyc_jar::client::Client;
use spyc_jar::proto::{Msg, Role};

#[path = "../src/patience.rs"]
mod patience;
#[path = "../src/running.rs"]
mod running;
#[path = "../src/test_jars.rs"]
mod test_jars;
#[path = "../src/test_programs.rs"]
mod test_programs;

#[path = "../src/fork_lock.rs"]
mod fork_lock;
use fork_lock::{Fork, pty_command, spawn_on};

#[path = "common/ssh_host.rs"]
mod ssh_host;
use ssh_host::{Missing, Setup, SshHost, must_run, when_missing};

use patience::Patience;

const TOKEN: &[u8] = b"remote-jar-test-token-0123456789";

/// The stall test's owner deadline, twice [`OWNER_QUIET`].
const STALL_DEADLINE_MS: &str = "24000";

/// How long the stall test's owner stays quiet before each ping: past the
/// jar's default owner deadline (10 s) and inside [`STALL_DEADLINE_MS`], so
/// a jar that keeps the owner through it read `--deadline-ms`.
const OWNER_QUIET: Duration = Duration::from_secs(12);

/// A jar on the far side: its socket in the far side's `HOME`, ended with
/// the test.
struct Jar {
    socket: PathBuf,
    process: Child,
}

impl Drop for Jar {
    fn drop(&mut self) {
        test_jars::end_jar(&mut self.process, None);
    }
}

impl Jar {
    /// A jar on `host`'s far side running `script` in `/bin/sh`, with
    /// `flags` after `--wire 1`, once it answers.
    fn start(host: &SshHost, flags: &[&str], script: &str) -> Self {
        let socket = host.remote_dir().join("j.sock");
        let mut process = test_jars::tie(&mut Command::new(env!("CARGO_BIN_EXE_spyc-jar")))
            .args(["--wire", "1"])
            .args(flags)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .fork_spawn()
            .unwrap();
        process
            .stdin
            .take()
            .unwrap()
            .write_all(
                &spyc_jar::cli::Start {
                    token: TOKEN.to_vec(),
                    socket: socket.clone(),
                    cwd: None,
                    rows: 24,
                    cols: 80,
                    hold: None,
                    exit_linger: None,
                    argv: ["/bin/sh", "-c", script].map(String::from).to_vec(),
                }
                .encode(),
            )
            .unwrap();
        let mut patience = Patience::new("the jar to answer");
        while spyc_jar::client::describe(&socket).is_err() {
            patience.tick(|| "the jar never answered".to_string());
            std::thread::sleep(Duration::from_millis(20));
        }
        Self { socket, process }
    }

    /// What the jar says of `key`, asked on its own host.
    fn described(&self, key: &str) -> Option<String> {
        described(&self.socket, key)
    }

    /// Wait until the jar's owner is a connection from the far side's
    /// `sshd`: what a forward's client looks like to the jar.
    fn wait_owned_through(&self, host: &SshHost) {
        let mut patience = Patience::new("the jar to take an owner through the forward");
        loop {
            let owner = self.described("owner_pid");
            let far = host.far_end_pids();
            if owner
                .as_deref()
                .and_then(|p| p.parse::<u32>().ok())
                .is_some_and(|p| far.contains(&p))
            {
                return;
            }
            patience.tick(|| format!("owner_pid {owner:?}, the far side {far:?}"));
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// Wait until the jar has no owner.
    fn wait_ownerless(&self) {
        let mut patience = Patience::new("the jar to lose its owner");
        while self
            .described("owner")
            .is_none_or(|o| !o.starts_with("none"))
        {
            patience.tick(|| format!("owner {:?}", self.described("owner")));
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

/// What the jar at `socket` says of `key`.
fn described(socket: &Path, key: &str) -> Option<String> {
    spyc_jar::client::describe(socket)
        .ok()?
        .into_iter()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v)
}

/// `spyc-jar attach` on a PTY of the test's own.
struct Attached {
    client: Box<dyn portable_pty::Child + Send + Sync>,
    master: Box<dyn portable_pty::MasterPty + Send>,
    keys: Box<dyn Write + Send>,
    seen: Arc<Mutex<Vec<u8>>>,
}

impl Attached {
    /// The attach client on the jar at `socket`, `token_file` its token.
    fn start(socket: &Path, token_file: &Path) -> Self {
        let pair = native_pty_system()
            .openpty(PtySize {
                rows: 24,
                cols: 80,
                pixel_width: 0,
                pixel_height: 0,
            })
            .unwrap();
        let keys = pair.master.take_writer().unwrap();
        let mut cmd = pty_command(env!("CARGO_BIN_EXE_spyc-jar"));
        cmd.arg("attach");
        cmd.arg(socket);
        cmd.arg(token_file);
        let client = spawn_on(&*pair.slave, cmd).unwrap();
        drop(pair.slave);
        let seen = Arc::new(Mutex::new(Vec::new()));
        {
            let seen = Arc::clone(&seen);
            let mut reader = pair.master.try_clone_reader().unwrap();
            std::thread::spawn(move || {
                let mut buf = [0u8; 16384];
                while let Ok(n) = reader.read(&mut buf) {
                    if n == 0 {
                        break;
                    }
                    seen.lock().unwrap().extend_from_slice(&buf[..n]);
                }
            });
        }
        Self {
            client,
            master: pair.master,
            keys,
            seen,
        }
    }

    fn shown(&self) -> String {
        String::from_utf8_lossy(&self.seen.lock().unwrap()).into_owned()
    }

    fn running(&mut self) -> bool {
        self.client.try_wait().unwrap().is_none()
    }

    fn type_keys(&mut self, keys: &[u8]) {
        self.keys.write_all(keys).unwrap();
        self.keys.flush().unwrap();
    }

    fn resize(&self, rows: u16, cols: u16) {
        self.master
            .resize(PtySize {
                rows,
                cols,
                pixel_width: 0,
                pixel_height: 0,
            })
            .unwrap();
    }

    /// Wait until the terminal shows `text`: the reader may take the
    /// client's last bytes after the client has ended.
    fn wait_shown(&self, text: &str) {
        let mut patience = Patience::new(format!("{text} shown"));
        while !self.shown().contains(text) {
            patience.tick(|| format!("never shown: {text}; the terminal showed: {}", self.shown()));
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// Type `line` until the terminal shows `answer`: keys typed before the
    /// client relays them go nowhere.
    fn type_until_shown(&mut self, line: &str, answer: &str) {
        let mut patience = Patience::new(format!("{answer} after typing {line}"));
        while !self.shown().contains(answer) {
            patience.tick(|| {
                format!(
                    "never shown: {answer}; the terminal showed: {}",
                    self.shown()
                )
            });
            self.type_keys(format!("{line}\r").as_bytes());
            std::thread::sleep(Duration::from_millis(250));
        }
    }
}

impl Drop for Attached {
    fn drop(&mut self) {
        let _ = self.client.kill();
    }
}

/// What an owner or a reader has read: the output's bytes, each frame's at
/// its offset; each `Output` frame's offset and length, in the order they
/// came; and every gap.
#[derive(Default)]
struct Seen {
    text: Vec<u8>,
    frames: Vec<(u64, usize)>,
    gaps: Vec<(u64, u64)>,
}

impl Seen {
    fn shows(&self, needle: &str) -> bool {
        String::from_utf8_lossy(&self.text).contains(needle)
    }

    /// Whether `needle` shows, or a frame came out of place, which the
    /// caller reports: a skipped byte could keep `needle` from ever showing.
    fn shows_or_misplaced(&self, needle: &str) -> bool {
        self.shows(needle) || !self.out_of_place(0).is_empty()
    }

    /// Put `bytes` at `offset`, where the jar says they go, whatever came
    /// before them.
    fn place(&mut self, offset: u64, bytes: &[u8]) {
        let at = usize::try_from(offset).unwrap();
        let end = at + bytes.len();
        if self.text.len() < end {
            self.text.resize(end, 0);
        }
        self.text[at..end].copy_from_slice(bytes);
        self.frames.push((offset, bytes.len()));
    }

    /// Each frame that doesn't begin where the one before it ended (the
    /// first: at `from`), with its number in arrival order, its offset and
    /// length, and where it should have begun. A repeat begins before that,
    /// a skip after it.
    fn out_of_place(&self, from: u64) -> Vec<(usize, u64, usize, u64)> {
        let mut due = from;
        let mut out = Vec::new();
        for (i, &(offset, len)) in self.frames.iter().enumerate() {
            if offset != due {
                out.push((i, offset, len, due));
            }
            due = offset + u64::try_from(len).unwrap();
        }
        out
    }

    /// The frames that came around the one holding byte `at` (number in
    /// arrival order, offset, length).
    fn frames_around(&self, at: usize) -> Vec<(usize, u64, usize)> {
        let at = u64::try_from(at).unwrap();
        let hit = self
            .frames
            .iter()
            .position(|&(o, n)| o <= at && at < o + u64::try_from(n).unwrap())
            .unwrap_or(self.frames.len());
        self.frames
            .iter()
            .enumerate()
            .skip(hit.saturating_sub(3))
            .take(7)
            .map(|(i, &(o, n))| (i, o, n))
            .collect()
    }
}

/// Where `got` first differs from `want`, or ends before it: `None` when
/// it starts with all of it.
fn first_difference(got: &[u8], want: &[u8]) -> Option<usize> {
    got.iter()
        .zip(want)
        .position(|(g, w)| g != w)
        .or_else(|| (got.len() < want.len()).then_some(got.len()))
}

/// What a replay that differs from `want` at byte `at` shows there: its
/// bytes and the wanted ones around it, the frames around it, and what the
/// owner read at that offset from the same log.
fn replay_differs(replayed: &Seen, owner: &Seen, want: &[u8], at: usize) -> String {
    let around = |bytes: &[u8]| {
        let from = at.saturating_sub(120).min(bytes.len());
        String::from_utf8_lossy(&bytes[from..(at + 200).min(bytes.len())]).into_owned()
    };
    let owner_read = match (owner.text.get(at), replayed.text.get(at)) {
        (Some(o), Some(r)) if o == r => "the same byte".to_string(),
        (Some(o), _) => format!("{:?}", char::from(*o)),
        (None, _) => "nothing that far".to_string(),
    };
    format!(
        "the replay lost or broke lines: {} bytes, LINE-1..2000 {}; first differs at byte {at}, \
         frames around it (number, offset, length) {:?} of {}; the owner read {owner_read} there.\n\
         replay from byte {}: {:?}\nwanted:            {:?}",
        replayed.text.len(),
        want.len(),
        replayed.frames_around(at),
        replayed.frames.len(),
        at.saturating_sub(120),
        around(&replayed.text),
        around(want),
    )
}

/// Read output on `client`, acknowledging it, until `done` holds.
fn read_until(client: &mut Client, read: &mut Seen, done: impl Fn(&Seen) -> bool) {
    let mut patience = Patience::new("output to read");
    while !done(read) {
        patience.tick(|| {
            let tail = &read.text[read.text.len().saturating_sub(200)..];
            format!(
                "read {} bytes, ending {:?}",
                read.text.len(),
                String::from_utf8_lossy(tail)
            )
        });
        match client.recv(Duration::from_millis(200)).expect("recv") {
            Some(Msg::Output { offset, bytes }) => {
                read.place(offset, &bytes);
                let next = offset + u64::try_from(bytes.len()).unwrap();
                client.send(&Msg::Ack { offset: next }).expect("ack");
            }
            Some(Msg::Gap { from, to }) => read.gaps.push((from, to)),
            _ => {}
        }
    }
}

/// Connect to the jar at `socket` as `role`, as long as it takes.
fn connect(socket: &Path, role: Role) -> (Client, Msg) {
    spyc_jar::patience::install_hang_sampler();
    Client::connect(socket, role, patience::HANG_GUARD / 2, TOKEN)
        .unwrap_or_else(|e| panic!("connect to {} as {role:?}: {e:#}", socket.display()))
}

/// The harness skips where OpenSSH is missing and fails on CI's Linux jobs,
/// where a skip would pass every remote test unrun.
#[test]
fn a_missing_openssh_skips_except_where_the_tests_must_run() {
    assert_eq!(
        when_missing("no sshd".into(), false),
        Missing::Skip("no sshd".into())
    );
    assert!(
        matches!(when_missing("no sshd".into(), true), Missing::Fail(why) if why.contains("no sshd")),
        "CI's Linux jobs fail on a missing sshd"
    );
    let set = Some(OsStr::new("true"));
    assert!(must_run(true, set, None), "Linux, CI set");
    assert!(must_run(true, None, set), "Linux, GITHUB_ACTIONS=true");
    assert!(!must_run(true, None, None), "Linux outside CI");
    assert!(!must_run(false, set, set), "a Mac in CI");
}

/// The far side runs in a `HOME` of its own, and every command goes
/// through the one connection: the far side's `sshd` processes are the
/// same before and after.
#[test]
fn commands_on_the_far_side_reuse_the_one_connection() {
    let Some(host) = SshHost::start() else {
        return;
    };
    let before = host.far_end_pids();
    assert!(!before.is_empty(), "premise: a connection: {}", host.said());
    let out = host.run("echo \"home=$HOME\"; echo \"cwd=$(pwd -P)\"");
    let said = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "the command failed: {said} {}",
        host.said()
    );
    let remote = std::fs::canonicalize(host.remote_dir()).unwrap();
    assert!(
        said.contains(&format!("home={}\n", host.remote_dir().display())),
        "HOME on the far side: {said}"
    );
    assert!(
        said.contains(&format!("cwd={}\n", remote.display())),
        "the far side's directory: {said}"
    );
    assert_eq!(
        host.far_end_pids(),
        before,
        "a command made a connection of its own"
    );
}

/// Spike run 1: `spyc-jar attach` through a forward types and reads,
/// takes a resize to the program, detaches with `^\` and attaches again;
/// a lookup through the forward reaches the same jar.
#[test]
fn an_attach_through_a_forward_types_resizes_detaches_and_attaches_again() {
    let Some(mut host) = SshHost::start() else {
        return;
    };
    let jar = Jar::start(&host, &[], &test_programs::echoes_lines_and_size());
    let near = host.local_dir().join("j.sock");
    host.forward(&near, &jar.socket);
    assert_eq!(
        described(&near, "instance"),
        jar.described("instance"),
        "a lookup through the forward reached another jar"
    );
    let token_file = host.local_dir().join("token");
    std::fs::write(&token_file, TOKEN).unwrap();

    let mut term = Attached::start(&near, &token_file);
    jar.wait_owned_through(&host);
    term.type_until_shown("one", "got=one");
    term.resize(40, 120);
    term.type_until_shown("size", "size=40 120");

    term.type_keys(b"\x1c");
    let mut patience = Patience::new("the client to detach");
    while term.running() {
        patience.tick(|| format!("it never detached: {}", term.shown()));
        std::thread::sleep(Duration::from_millis(20));
    }
    term.wait_shown("[detached]");
    jar.wait_ownerless();

    let mut again = Attached::start(&near, &token_file);
    jar.wait_owned_through(&host);
    again.type_until_shown("again", "got=again");
    assert!(
        again.running(),
        "the second client ended: {}",
        again.shown()
    );
}

/// Spike run 4: the link killed while the program prints. The owner's
/// connection ends, the jar loses its owner and the program runs on; over a
/// new connection a reader's replay holds every line, with no gap.
#[test]
fn the_link_killed_mid_output_loses_nothing() {
    let Some(mut host) = SshHost::start() else {
        return;
    };
    let half = host.remote_dir().join("half");
    let jar = Jar::start(
        &host,
        &[],
        &test_programs::prints_lines_held_halfway(2000, &half),
    );
    let near = host.local_dir().join("j.sock");
    host.forward(&near, &jar.socket);
    let (mut owner, _) = connect(&near, Role::Owner);
    owner.send(&Msg::Replay { from: 0 }).expect("replay");
    let mut read = Seen::default();
    read_until(&mut owner, &mut read, |r| {
        r.shows_or_misplaced("LINE-1000\n")
    });

    std::fs::write(&half, "").unwrap();
    read_until(&mut owner, &mut read, |r| {
        r.shows_or_misplaced("LINE-1001\n")
    });
    assert_eq!(
        read.out_of_place(0),
        [],
        "the jar skipped, repeated or reordered bytes to its owner"
    );
    host.kill_link();
    let mut patience = Patience::new("the owner's connection to end with the link");
    while owner.recv(Duration::from_millis(200)).is_ok() {
        patience.tick(|| "it never ended".to_string());
    }
    jar.wait_ownerless();
    assert_eq!(
        jar.described("owner_left").as_deref(),
        Some("closed"),
        "the owner left other than by its connection ending with the link"
    );
    assert_eq!(
        jar.described("exit"),
        None,
        "the program ended with the link"
    );

    host.reconnect();
    let (mut reader, welcome) = connect(&near, Role::Reader);
    reader.send(&Msg::Replay { from: 0 }).expect("replay");
    let mut replayed = Seen::default();
    read_until(&mut reader, &mut replayed, |r| {
        r.shows_or_misplaced("DONE-LOOP")
    });
    assert!(
        matches!(welcome, Msg::Welcome { base: 0, .. }),
        "the jar dropped history: {welcome:?}"
    );
    assert_eq!(replayed.gaps, [], "the replay had gaps");
    assert_eq!(
        replayed.out_of_place(0),
        [],
        "the jar's replay skipped, repeated or reordered bytes: each frame out of place \
         (number in arrival order, offset, length, where it should have begun)"
    );
    let want = (1..=2000).fold(String::new(), |mut want, i| {
        let _ = writeln!(want, "LINE-{i}");
        want
    });
    let differs = first_difference(&replayed.text, want.as_bytes());
    assert!(
        differs.is_none(),
        "{}",
        replay_differs(&replayed, &read, want.as_bytes(), differs.unwrap_or(0))
    );
}

/// `JAR_PROTOCOL.md` R21 through a stalled link: the far side's `sshd`
/// stopped, the owner's pings stop reaching the jar, and the jar drops it as
/// silent at its deadline while the program runs on. The deadline is the one
/// the jar was started with: the owner pings only after a quiet past the
/// default's, and is kept through it. Once the link runs again, the owner
/// hears its connection end.
#[test]
fn a_stalled_link_loses_its_owner_at_the_jars_deadline() {
    let Some(mut host) = SshHost::start() else {
        return;
    };
    let jar = Jar::start(
        &host,
        &["--deadline-ms", STALL_DEADLINE_MS],
        &test_programs::echoes_lines(),
    );
    let near = host.local_dir().join("j.sock");
    host.forward(&near, &jar.socket);
    let (owner, _) = connect(&near, Role::Owner);
    let (mut rx, outbox) = owner
        .split_queued(OWNER_QUIET, patience::HANG_GUARD)
        .unwrap_or_else(|u| panic!("split the owner: {u:?}"));
    // The first ping goes once the owner has been quiet past the jar's default
    // deadline. Its answer comes through the link, and shows the jar kept the
    // owner through that quiet.
    let mut patience = Patience::new("a pong through the link");
    loop {
        match rx.recv(Duration::from_millis(200)) {
            Ok(Some(Msg::Pong { .. })) => break,
            Ok(_) => {}
            Err(e) => panic!(
                "the owner's first ping went unanswered, owner_left {:?}: the jar kept a \
                 deadline other than --deadline-ms {STALL_DEADLINE_MS}: {e:#}",
                jar.described("owner_left")
            ),
        }
        patience.tick(|| format!("no pong, owner_left {:?}", jar.described("owner_left")));
    }
    jar.wait_owned_through(&host);
    assert_eq!(
        jar.described("owner_left"),
        None,
        "premise: no owner has left"
    );

    let stall = host.stall_link();
    let mut patience = Patience::new("the jar to drop its owner behind the stalled link");
    while jar.described("owner_left").as_deref() != Some("silent") {
        patience.tick(|| format!("owner {:?}", jar.described("owner")));
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(
        jar.described("exit"),
        None,
        "the program ended with the stall"
    );
    drop(stall);

    let mut patience = Patience::new("the owner to hear its connection end");
    while rx.recv(Duration::from_millis(200)).is_ok() {
        patience.tick(|| "it never ended".to_string());
    }
    drop(outbox);
}

/// The reverse forward's fault point: dropped, the far side's socket takes
/// no more connections while the link stays up.
#[test]
fn a_dropped_reverse_forward_takes_no_connection() {
    use std::io::BufRead;
    use std::os::unix::net::{UnixListener, UnixStream};
    let Some(mut host) = SshHost::start() else {
        return;
    };
    let here = host.local_dir().join("mcp.sock");
    let listener = UnixListener::bind(&here).unwrap();
    std::thread::spawn(move || {
        for conn in listener.incoming().map_while(Result::ok) {
            let mut line = String::new();
            let mut reader = std::io::BufReader::new(&conn);
            if reader.read_line(&mut line).is_ok() {
                let _ = (&conn).write_all(format!("heard {line}").as_bytes());
            }
        }
    });
    let there = host.remote_dir().join("mcp.sock");
    host.reverse(&there, &here);
    let mut conn = UnixStream::connect(&there).unwrap();
    conn.write_all(b"ping\n").unwrap();
    let mut answer = String::new();
    std::io::BufReader::new(&conn)
        .read_line(&mut answer)
        .unwrap();
    assert_eq!(answer, "heard ping\n", "through the reverse forward");

    host.drop_reverse(&there);
    let mut patience = Patience::new("the far side's socket to refuse");
    while UnixStream::connect(&there).is_ok() {
        patience.tick(|| host.said());
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(
        host.run("true").status.success(),
        "the link went with the forward"
    );
}

/// The relay's delay: over a link with a round trip of 100 ms, no key's
/// echo comes back sooner than that. How much later says nothing.
#[test]
fn a_keys_echo_over_a_slow_link_takes_the_round_trip_at_least() {
    const ROUND_TRIP: Duration = Duration::from_millis(100);
    let Some(mut host) = SshHost::start_set_up(&Setup {
        relay: true,
        ..Setup::default()
    }) else {
        return;
    };
    let jar = Jar::start(&host, &[], "exec cat");
    let near = host.local_dir().join("j.sock");
    host.forward(&near, &jar.socket);
    let (mut owner, _) = connect(&near, Role::Owner);
    owner.send(&Msg::Replay { from: 0 }).expect("replay");
    host.relay().set_round_trip(ROUND_TRIP);
    let mut read = Seen::default();
    for key in ["a", "b", "c", "d", "e"] {
        let typed = Instant::now();
        owner
            .send(&Msg::Input {
                bytes: key.as_bytes().to_vec(),
            })
            .expect("type a key");
        read_until(&mut owner, &mut read, |r| r.shows(key));
        let took = typed.elapsed();
        assert!(took >= ROUND_TRIP, "{key} was echoed after {took:?}");
    }
}

/// `ssh` with `host`'s configuration on a connection of its own, not
/// through the harness's.
fn own_connection(host: &SshHost) -> Command {
    let client = host.client();
    let mut ssh = Command::new(&client.program);
    ssh.args(&client.args).args(["-o", "ControlPath=none"]);
    for (key, value) in &client.env {
        match value {
            Some(value) => ssh.env(key, value),
            None => ssh.env_remove(key),
        };
    }
    ssh
}

/// The relay's fault point: the link down, a new connection fails and a
/// client that asks after its link ends, hearing nothing. The harness's own
/// connection, which doesn't ask, carries on once the link is back, and the
/// far side then hears that the other client went.
#[test]
fn a_link_that_goes_down_ends_who_asks_after_it_and_comes_back_for_the_rest() {
    use std::io::BufRead;
    let Some(host) = SshHost::start_set_up(&Setup {
        relay: true,
        ..Setup::default()
    }) else {
        return;
    };
    let before = host.far_end_pids();
    let mut asks = own_connection(&host)
        .args(["-o", "ServerAliveInterval=1"])
        .args(["-o", "ServerAliveCountMax=2"])
        .args([host.client().host, "echo up; exec cat"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .fork_spawn()
        .unwrap();
    let mut line = String::new();
    std::io::BufReader::new(asks.stdout.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    assert_eq!(line, "up\n", "premise: it is connected: {}", host.said());

    host.relay().drop_link();
    let answers = || {
        own_connection(&host)
            .args([host.client().host, "true"])
            .stdin(Stdio::null())
            .fork_output()
            .unwrap()
            .status
            .success()
    };
    assert!(!answers(), "a new connection crossed a link that is down");
    let mut patience = Patience::new("the client that asks after its link to end");
    while asks.try_wait().unwrap().is_none() {
        patience.tick(|| host.said());
        std::thread::sleep(Duration::from_millis(20));
    }

    host.relay().restore_link();
    assert!(
        host.run("true").status.success(),
        "the harness's connection didn't outlive the outage: {}",
        host.said()
    );
    assert!(answers(), "no new connection once the link is back");
    let mut patience = Patience::new("the far side to hear the other clients went");
    while host.far_end_pids() != before {
        patience.tick(|| format!("{before:?} before, {:?} now", host.far_end_pids()));
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// A host that refuses forwarding: `ssh` still listens here for a forward
/// to it, and a connection there ends with nothing said, the refusal only
/// in the far side's log. `ssh` hears a reverse forward refused. Commands
/// run.
#[test]
fn a_host_that_refuses_forwarding_runs_commands_and_carries_no_socket() {
    use std::os::unix::net::{UnixListener, UnixStream};
    let Some(mut host) = SshHost::start_set_up(&Setup {
        refuses_forwarding: true,
        ..Setup::default()
    }) else {
        return;
    };
    let there = host.remote_dir().join("there.sock");
    let listener = UnixListener::bind(&there).unwrap();
    std::thread::spawn(move || {
        for mut conn in listener.incoming().map_while(Result::ok) {
            let _ = conn.write_all(b"reached\n");
        }
    });
    let near = host.local_dir().join("near.sock");
    host.forward(&near, &there);
    let mut conn = UnixStream::connect(&near).unwrap();
    conn.set_read_timeout(Some(patience::HANG_GUARD)).unwrap();
    let mut heard = Vec::new();
    let ended = conn.read_to_end(&mut heard);
    assert_eq!(
        String::from_utf8_lossy(&heard),
        "",
        "the host forwarded a connection: {ended:?}"
    );
    let mut patience = Patience::new("the far side to say it refused the forward");
    while !host.said().contains("refused streamlocal port forward") {
        patience.tick(|| host.said());
        std::thread::sleep(Duration::from_millis(20));
    }

    let back = host.remote_dir().join("back.sock");
    let asked = host.try_reverse(&back, &host.local_dir().join("here.sock"));
    assert!(asked.is_err(), "the host took a reverse forward");
    assert!(!back.exists(), "a refused forward left a socket there");
    assert!(
        host.run("true").status.success(),
        "a command after the refusals: {}",
        host.said()
    );
}

#[path = "../src/pane/jar/owner_word.rs"]
mod owner_word;

/// Through a forward: the word an owner names itself by to a far jar
/// (`owner_spyc`), read through the forward as spyc reads it
/// (`src/pane/jar/owner_word.rs`), tells two spycs with one pid and one host
/// apart by their instance, where the pid the jar gives for its owner is the
/// far side's `sshd`'s. This spyc's own word is this spyc's, and a `PID@HOST`
/// word, which an older spyc writes with no instance, is known by its pid and
/// host.
#[test]
fn a_far_owner_with_this_pid_and_host_but_another_instance_is_another_spyc() {
    use owner_word::{Read, Spyc, read};
    let Some(mut host) = SshHost::start() else {
        return;
    };
    let jar = Jar::start(&host, &[], "exec cat");
    let near = host.local_dir().join("j.sock");
    host.forward(&near, &jar.socket);
    let name = rustix::system::uname()
        .nodename()
        .to_string_lossy()
        .trim()
        .to_owned();
    let me = Spyc {
        pid: std::process::id(),
        instance: 0x5eed_0000_0000_0b06,
        host: &name,
    };
    let another = Spyc {
        instance: 0x0000_0000_0000_00b6,
        ..me
    };
    let cases = [
        (
            another.word(),
            Read::Another(Some(me.pid)),
            "another instance",
        ),
        (me.word(), Read::Me, "this spyc's own word"),
        (
            format!("{}@{}", me.pid, me.host),
            Read::Me,
            "this pid and host, from before the instance",
        ),
    ];
    for (word, want, what) in cases {
        let (mut owner, _) = connect(&near, Role::Owner);
        owner
            .send(&Msg::SetInfo {
                key: "owner_spyc".into(),
                value: word.clone(),
            })
            .unwrap();
        owner.send(&Msg::Ping { n: 77 }).unwrap();
        let mut patience = Patience::new("the jar to answer the owner's ping");
        while !matches!(
            owner.recv(Duration::from_millis(200)),
            Ok(Some(Msg::Pong { n: 77 }))
        ) {
            patience.tick(|| "no pong".to_string());
        }
        jar.wait_owned_through(&host);
        let said = described(&near, "owner_spyc").unwrap_or_default();
        assert_eq!(said, word, "{what}: the word through the forward");
        assert_eq!(read(&said, me), want, "{what}: {said:?}");
        drop(owner);
        jar.wait_ownerless();
    }
}
