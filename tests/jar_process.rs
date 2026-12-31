//! The jar binary, driven as spyc would drive it: one real program on a PTY,
//! one or two connections, nothing of spyc's.

use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use spyc_jar::client::Client;
use spyc_jar::limits::UPGRADE_AT_MOST;
use spyc_jar::pause::Gate;
use spyc_jar::proto::{Msg, Role, SNAPSHOT_VT, Snapshot};

#[path = "../src/fork_lock.rs"]
mod fork_lock;
use fork_lock::{Fork, copy_program, write_program};

const WAIT: Duration = Duration::from_secs(10);
/// How long a jar may take to bind its socket before the test reports it hung:
/// far past a loaded machine's start, as it decides nothing else.
const START_AT_MOST: Duration = Duration::from_secs(120);
/// The name a test's jar is started under (its `argv[0]`), as spyc names a
/// pane's jar for its program.
const NAME: &str = "spyc-jar some-program";
const TOKEN: &[u8] = b"test-token-0123456789";

struct Jar {
    dir: tempfile::TempDir,
    socket: PathBuf,
    process: Child,
    program: Option<u32>,
    /// Where the jar's standard error goes, apart from its directory, which
    /// a test may delete: printed when the test fails.
    stderr: tempfile::NamedTempFile,
}

/// The deadlines every test's jar stretches to an hour (a debug build's
/// `SPYC_JAR_STRETCH`), unless the test sets `SPYC_JAR_STRETCH` itself:
/// both validations of a new binary, whose 30 s (#1780, #1748) and 5 s
/// (#2042) a loaded machine can outrun with a good binary, so an upgrade
/// asked once is never refused as busy by either clock. A test of one of
/// those limits keeps it ([`first_validation_limit`],
/// [`parked_validation_limit`]).
const STRETCHED: &str = "validation,parked";

/// The environment for a jar that keeps the first validation's own limit,
/// for a test of it.
fn first_validation_limit() -> (&'static str, &'static std::path::Path) {
    ("SPYC_JAR_STRETCH", std::path::Path::new("parked"))
}

/// The environment for a jar that keeps the parked validation's own limit,
/// for a test of it.
fn parked_validation_limit() -> (&'static str, &'static std::path::Path) {
    ("SPYC_JAR_STRETCH", std::path::Path::new("validation"))
}

/// A start for a jar at `socket` running `argv` at 24×80, held for its
/// first owner for `hold` milliseconds.
fn start(socket: &std::path::Path, hold: Option<u64>, argv: &[&str]) -> spyc_jar::cli::Start {
    spyc_jar::cli::Start {
        token: TOKEN.to_vec(),
        socket: socket.to_path_buf(),
        cwd: None,
        rows: 24,
        cols: 80,
        hold: hold.map(Duration::from_millis),
        exit_linger: None,
        argv: argv.iter().map(|a| (*a).to_string()).collect(),
    }
}

/// Run the freshly built jar once, untimed, so macOS's first-run scan of it
/// is paid here rather than inside a test's wait.
fn warm(jar: &str) {
    static WARM: std::sync::Once = std::sync::Once::new();
    WARM.call_once(|| {
        let _ = Command::new(jar)
            .arg("build-info")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .fork_status();
    });
}

impl Jar {
    /// Start a jar for `argv` with `extra` options. The socket lives under
    /// `/tmp`, because macOS caps a socket's path at about 104 bytes.
    fn start(extra: &[&str], argv: &[&str]) -> Self {
        Self::start_limited(None, extra, argv)
    }

    /// [`Jar::start`], with the jar's open descriptors limited to `nofile`
    /// when it is given.
    fn start_limited(nofile: Option<u32>, extra: &[&str], argv: &[&str]) -> Self {
        Self::spawn(
            nofile.map(|n| format!("ulimit -n {n}")),
            &[],
            None,
            extra,
            argv,
        )
    }

    /// [`Jar::start`], started by a shell that first runs `prelude`, as
    /// `trap '' TTOU` makes the jar's starter ignore `SIGTTOU`, as spyc does.
    fn start_after(prelude: &str, argv: &[&str]) -> Self {
        Self::spawn(Some(prelude.to_string()), &[], None, &[], argv)
    }

    /// [`Jar::start_after`], with `env` in the jar's environment, started
    /// from this thread with `blocked` blocked, so the jar inherits them
    /// blocked; the thread's mask is put back after.
    fn start_blocking(
        blocked: &[nix::sys::signal::Signal],
        prelude: &str,
        env: &[(&str, &std::path::Path)],
        argv: &[&str],
    ) -> Self {
        use nix::sys::signal::{SigSet, SigmaskHow, pthread_sigmask};
        let mut set = SigSet::empty();
        for signal in blocked {
            set.add(*signal);
        }
        let mut was = SigSet::empty();
        pthread_sigmask(SigmaskHow::SIG_BLOCK, Some(&set), Some(&mut was)).expect("block");
        let jar = Self::spawn(Some(prelude.to_string()), env, None, &[], argv);
        pthread_sigmask(SigmaskHow::SIG_SETMASK, Some(&was), None).expect("unblock");
        jar
    }

    /// [`Jar::start`], its exit kept until an owner collects it, as a `!`
    /// capture's is.
    fn keeping_its_exit(extra: &[&str], argv: &[&str]) -> Self {
        Self::spawn_with(
            None,
            &[],
            None,
            extra,
            argv,
            Some(spyc_jar::cli::UNTIL_READ),
        )
    }

    /// [`Jar::start`], with `env` set for the jar.
    fn start_env(env: &[(&str, &std::path::Path)], extra: &[&str], argv: &[&str]) -> Self {
        Self::spawn(None, env, None, extra, argv)
    }

    /// [`Jar::start`], its program held for a first owner for `ms`.
    fn holding(ms: u64, extra: &[&str], argv: &[&str]) -> Self {
        Self::spawn(None, &[], Some(ms), extra, argv)
    }

    fn spawn(
        prelude: Option<String>,
        env: &[(&str, &std::path::Path)],
        hold: Option<u64>,
        extra: &[&str],
        argv: &[&str],
    ) -> Self {
        Self::spawn_with(prelude, env, hold, extra, argv, None)
    }

    fn spawn_with(
        prelude: Option<String>,
        env: &[(&str, &std::path::Path)],
        hold: Option<u64>,
        extra: &[&str],
        argv: &[&str],
        exit_linger: Option<Duration>,
    ) -> Self {
        Self::spawn_placed(
            Placed::default(),
            (prelude, env),
            hold,
            extra,
            argv,
            exit_linger,
        )
    }

    /// [`Jar::start`], its socket and its program's directory where `placed`
    /// puts them.
    #[cfg(target_os = "linux")]
    fn start_placed(placed: Placed, argv: &[&str]) -> Self {
        Self::spawn_placed(placed, (None, &[]), None, &[], argv, None)
    }

    fn spawn_placed(
        placed: Placed,
        (prelude, env): (Option<String>, &[(&str, &std::path::Path)]),
        hold: Option<u64>,
        extra: &[&str],
        argv: &[&str],
        exit_linger: Option<Duration>,
    ) -> Self {
        use std::os::unix::fs::DirBuilderExt;
        let dir = socket_dir();
        let socket = dir
            .path()
            .join(placed.socket.unwrap_or_else(|| "j.sock".into()));
        let cwd = placed.cwd.map(|c| dir.path().join(c));
        if let Some(cwd) = &cwd {
            std::fs::DirBuilder::new()
                .mode(0o700)
                .create(cwd)
                .expect("the program's directory");
        }
        let stderr = tempfile::Builder::new()
            .prefix("jar-stderr")
            .tempfile()
            .expect("the jar's stderr file");
        let jar = env!("CARGO_BIN_EXE_spyc-jar");
        warm(jar);
        // The token goes on stdin, here a file the jar reads to its end. Not a
        // pipe: macOS makes a pipe's ends close-on-exec only after it has made
        // them, so a jar another test starts in between inherits this one's
        // write end and holds its start open for its whole life, and this jar
        // never binds its socket.
        let start_at = dir.path().join("start");
        std::fs::write(
            &start_at,
            spyc_jar::cli::Start {
                exit_linger,
                cwd,
                ..start(&socket, hold, argv)
            }
            .encode(),
        )
        .expect("write the start");
        let start_file = std::fs::File::open(&start_at).expect("open the start");
        // A limit, or a signal ignored, goes through a shell, whose `exec`
        // can't give the jar its name.
        let mut command = if let Some(prelude) = prelude {
            let mut c = Command::new("/bin/sh");
            c.args(["-c", &format!("{prelude} && exec \"$0\" \"$@\""), jar]);
            c
        } else {
            use std::os::unix::process::CommandExt;
            let mut c = Command::new(jar);
            c.arg0(NAME);
            c
        };
        test_jars::tie(&mut command);
        // A jar's standard error is a person's to read, and tests compare it
        // exactly: with `RUST_BACKTRACE` or `RUST_LIB_BACKTRACE` set, as CI
        // sets it, anyhow adds a backtrace after the `Error:` line. A test
        // that wants one sets it in `env`.
        let process = command
            .env_remove("RUST_BACKTRACE")
            .env_remove("RUST_LIB_BACKTRACE")
            .env("SPYC_JAR_STRETCH", STRETCHED)
            .envs(env.iter().copied())
            .args(["--wire", "1"])
            .args(extra)
            .stdin(start_file)
            .stdout(Stdio::null())
            .stderr(stderr.reopen().expect("the jar's stderr file"))
            .fork_spawn()
            .expect("spawn the jar");
        std::fs::remove_file(&start_at).expect("remove the start");
        let mut jar = Self {
            dir,
            socket,
            process,
            program: None,
            stderr,
        };
        jar.until_bound();
        jar
    }

    /// Wait until the jar has bound its socket, or has ended: a test is never
    /// handed a jar still starting, which a `describe`, reaching for only two
    /// seconds, would take for none (#1476). One that ended is the test's to
    /// read. [`START_AT_MOST`] only reports a jar that hangs before binding.
    fn until_bound(&mut self) {
        let until = Instant::now() + START_AT_MOST;
        while !self.socket.exists() && self.process.try_wait().ok().flatten().is_none() {
            assert!(
                Instant::now() < until,
                "the jar, still running, hadn't bound its socket in {START_AT_MOST:?}"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn connect(&mut self, role: Role) -> Client {
        self.welcome(role).0
    }

    /// Connect as `role`, its welcome waited for as long as the jar runs: a
    /// jar starts its program before its first welcome, and a loaded machine
    /// may take a while to (#1473). Waited for through [`Patience`].
    fn welcome(&mut self, role: Role) -> (Client, Msg) {
        let socket = self.socket.clone();
        let process = &mut self.process;
        let mut patience = Patience::new("the jar's welcome");
        let waiting = || process.try_wait().ok().flatten().is_none() && !patience.over();
        let (client, welcome) =
            Client::connect_while(&socket, role, WAIT, TOKEN, waiting).expect("connect");
        // A held jar's lookup is welcomed with no program (pid 0): the jar's
        // program stays the one this test's drop kills.
        if let Msg::Welcome { child_pid, .. } = welcome
            && child_pid != 0
        {
            self.program = Some(child_pid);
        }
        (client, welcome)
    }

    /// Whether the jar ends: waited for through [`Patience`], so `true`, or
    /// the hang guard fails the test.
    fn ended(&mut self) -> bool {
        let mut patience = Patience::new("the jar to end");
        while self.process.try_wait().ok().flatten().is_none() {
            patience.tick(String::new);
            std::thread::sleep(Duration::from_millis(20));
        }
        true
    }

    /// Whether the jar ends within `wait`, a bound the jar promises (its
    /// linger), or a window it must not end in.
    fn ended_within(&mut self, wait: Duration) -> bool {
        let until = Instant::now() + wait;
        while Instant::now() < until {
            if self.process.try_wait().ok().flatten().is_some() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        false
    }
}

/// Where a test's jar puts its socket and its program, under its directory.
#[derive(Default)]
struct Placed {
    /// The socket's path, `j.sock` when `None`.
    socket: Option<PathBuf>,
    /// The program's directory, made `0700` before the jar starts; the
    /// jar's own when `None`.
    cwd: Option<PathBuf>,
}

impl Drop for Jar {
    fn drop(&mut self) {
        if std::thread::panicking() {
            let exit = self.process.try_wait().ok().flatten();
            eprintln!(
                "the jar (pid {}, {}) wrote to its stderr:\n{}",
                self.process.id(),
                exit.map_or_else(|| "running".to_string(), |s| format!("ended: {s}")),
                std::fs::read_to_string(self.stderr.path()).unwrap_or_else(|e| format!("({e})"))
            );
        }
        test_jars::end_jar(&mut self.process, self.program);
    }
}

/// Poll until `done` holds, or fail naming what never happened. A test waits
/// for the state it needs, never for a fixed time.
/// A directory for a jar's socket: under `/tmp`, because macOS caps a
/// socket's path at about 104 bytes, and `0700`, as a jar requires.
fn socket_dir() -> tempfile::TempDir {
    use std::os::unix::fs::PermissionsExt;
    tempfile::Builder::new()
        .prefix("jar")
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir_in("/tmp")
        .expect("tempdir")
}

/// Poll until `done` holds. A clock never decides that it won't: see
/// [`Patience`].
fn eventually(what: &str, mut done: impl FnMut() -> bool) {
    let mut patience = Patience::new(what);
    while !done() {
        patience.tick(String::new);
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// How long a wait for a state goes on before the test is taken for hung: a
/// guard against a test that never ends, never a verdict that the state
/// won't come.
const SETTLE_GUARD: Duration = Duration::from_secs(120);

/// A wait for a state, which a clock may bound but never decides: every
/// `WAIT` it is still waited for, it says so, and only past [`SETTLE_GUARD`]
/// is the test taken for hung. A loaded machine slows a jar; it doesn't
/// make one wrong.
struct Patience<'a> {
    what: &'a str,
    since: Instant,
    said: Instant,
    until: Instant,
}

impl<'a> Patience<'a> {
    fn new(what: &'a str) -> Self {
        let now = Instant::now();
        Self {
            what,
            since: now,
            said: now,
            until: now + SETTLE_GUARD,
        }
    }

    /// Once each time round the wait; `seen` says what it has seen, for the
    /// hang guard's message.
    fn tick(&mut self, seen: impl FnOnce() -> String) {
        spyc_jar::patience::install_hang_sampler();
        assert!(
            !self.over(),
            "hang guard, not a verdict: still waiting for {} after {SETTLE_GUARD:?}; {}",
            self.what,
            seen()
        );
    }

    /// [`Patience::tick`] for a wait with something to do before it fails:
    /// whether the hang guard has passed.
    fn over(&mut self) -> bool {
        self.say();
        Instant::now() >= self.until
    }

    /// Progress: a wait bounded by each stretch without any starts again.
    fn heard(&mut self) {
        *self = Self::new(self.what);
    }

    fn say(&mut self) {
        if self.said.elapsed() >= WAIT {
            self.said = Instant::now();
            eprintln!(
                "still waiting for {}, {} s in",
                self.what,
                self.since.elapsed().as_secs()
            );
        }
    }
}

/// The next frame on `client`, or how its connection ended: waited for
/// through [`Patience`], so never `Ok(None)`.
fn next_msg(client: &mut Client) -> anyhow::Result<Option<Msg>> {
    let mut patience = Patience::new("the next frame");
    loop {
        match client.recv(Duration::from_millis(200)) {
            Ok(None) => patience.tick(String::new),
            other => return other,
        }
    }
}

/// What `rx` is sent next, waited for through [`Patience`].
fn received<T>(rx: &std::sync::mpsc::Receiver<T>, what: &str) -> T {
    let mut patience = Patience::new(what);
    loop {
        match rx.recv_timeout(Duration::from_millis(200)) {
            Ok(t) => return t,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => patience.tick(String::new),
            Err(e) => panic!("{what}: {e}"),
        }
    }
}

/// One field of the jar's description, asked as a lookup.
fn described(jar: &Jar, key: &str) -> String {
    field(
        &spyc_jar::client::describe(&jar.socket).expect("describe"),
        key,
    )
}

/// What a client saw: output bytes in order, checked contiguous, and the
/// other frames.
#[derive(Default)]
struct Seen {
    text: Vec<u8>,
    first_offset: Option<u64>,
    next_offset: Option<u64>,
    frames: Vec<Msg>,
    /// For each of `frames`, how many bytes of `text` had come before it.
    frames_at: Vec<usize>,
}

impl Seen {
    fn take(&mut self, msg: Msg) {
        if let Msg::Output { offset, bytes } = &msg {
            if let Some(next) = self.next_offset {
                assert_eq!(*offset, next, "output arrives contiguous");
            }
            self.first_offset.get_or_insert(*offset);
            self.next_offset = Some(offset + bytes.len() as u64);
            self.text.extend(bytes);
        } else {
            self.frames.push(msg);
            self.frames_at.push(self.text.len());
        }
    }

    fn contains(&self, needle: &str) -> bool {
        String::from_utf8_lossy(&self.text).contains(needle)
    }
}

/// The next message, or none within 200 ms. A failed read (the jar gone, its
/// connection ended) panics saying what `seen` holds and how it ends.
fn recv_saying(client: &mut Client, seen: &Seen) -> Option<Msg> {
    client.recv(Duration::from_millis(200)).unwrap_or_else(|e| {
        let tail = &seen.text[seen.text.len().saturating_sub(200)..];
        panic!(
            "recv: {e:#}; saw {} bytes, frames {:?}, ending {:?}",
            seen.text.len(),
            seen.frames,
            String::from_utf8_lossy(tail)
        )
    })
}

/// Read a program's finite output until `done` holds, acknowledging it as it
/// arrives when `ack`. The wait bounds each silence, never the whole: a
/// loaded machine slows a long transfer, and only one that stops fails.
fn read_while_it_comes(client: &mut Client, ack: bool, done: impl Fn(&Seen) -> bool) -> Seen {
    let mut seen = Seen::default();
    let mut patience = Patience::new("more to read");
    while !done(&seen) {
        patience.tick(|| {
            format!(
                "nothing new; saw {} bytes, frames {:?}",
                seen.text.len(),
                seen.frames
            )
        });
        if let Some(msg) = recv_saying(client, &seen) {
            patience.heard();
            seen.take(msg);
            if ack && let Some(next) = seen.next_offset {
                client.send(&Msg::Ack { offset: next }).expect("ack");
            }
        }
    }
    seen
}

/// #2281: an owner whose jar ends while it reads says what it had read, so
/// a program that stalled first shows in the failure. The jar is killed once
/// the program's mark has come.
#[test]
#[should_panic(expected = "ready-mark")]
fn an_owner_whose_jar_ends_mid_read_says_what_it_read() {
    let dir = tempfile::tempdir().expect("tempdir");
    let program = test_programs::marks_then_waits_for(&dir.path().join("go"));
    let mut jar = Jar::start(&[], &["/bin/sh", "-c", &program]);
    let mut owner = jar.connect(Role::Owner);
    owner.send(&Msg::Replay { from: 0 }).expect("replay");
    let pid = rustix::process::Pid::from_child(&jar.process);
    read_while_it_comes(&mut owner, true, |s| {
        if s.contains("ready-mark") {
            let _ = rustix::process::kill_process(pid, rustix::process::Signal::KILL);
        }
        false
    });
}

/// Read until `done` holds, acknowledging output as it arrives when `ack`;
/// a clock never decides that it won't (see [`Patience`]).
fn read_until(client: &mut Client, ack: bool, done: impl Fn(&Seen) -> bool) -> Seen {
    let mut patience = Patience::new("what the client reads for");
    read_bounded(client, ack, done, |seen| {
        patience.tick(|| format!("saw {} bytes, frames {:?}", seen.text.len(), seen.frames));
    })
}

/// [`read_until`], waiting up to `wait`: an upgrade's answer is waited for
/// as long as the jar promises to take, [`UPGRADE_AT_MOST`].
fn read_until_within(
    client: &mut Client,
    ack: bool,
    wait: Duration,
    done: impl Fn(&Seen) -> bool,
) -> Seen {
    let until = Instant::now() + wait;
    read_bounded(client, ack, done, |seen| {
        assert!(
            Instant::now() < until,
            "timed out; saw {} bytes, frames {:?}",
            seen.text.len(),
            seen.frames
        );
    })
}

/// Read until `done` holds, `bound` called each time round.
fn read_bounded(
    client: &mut Client,
    ack: bool,
    done: impl Fn(&Seen) -> bool,
    mut bound: impl FnMut(&Seen),
) -> Seen {
    let mut seen = Seen::default();
    while !done(&seen) {
        bound(&seen);
        if let Some(msg) = recv_saying(client, &seen) {
            seen.take(msg);
            if ack && let Some(next) = seen.next_offset {
                client.send(&Msg::Ack { offset: next }).expect("ack");
            }
        }
    }
    seen
}

fn sh(script: &str) -> Vec<&str> {
    vec!["/bin/sh", "-c", script]
}

#[path = "jar_process/pause_points.rs"]
mod pause_points;
use pause_points::Pause;

#[test]
fn input_reaches_the_program_and_its_output_comes_back() {
    let mut jar = Jar::start(&[], &["/bin/cat"]);
    let mut owner = jar.connect(Role::Owner);
    owner.send(&Msg::Replay { from: 0 }).unwrap();
    owner
        .send(&Msg::Input {
            bytes: b"hello jar\n".to_vec(),
        })
        .unwrap();
    let seen = read_until(&mut owner, true, |s| s.contains("hello jar\r\nhello jar"));
    assert_eq!(seen.first_offset, Some(0));
}

/// A live owner that stops acknowledging holds the program a window behind, and
/// nothing is lost when it catches up.
#[test]
fn a_live_owner_paces_the_program_and_loses_nothing() {
    let window = 65_536u64;
    let mut jar = Jar::start(
        &["--window", &window.to_string()],
        &sh("read go; head -c 2000000 /dev/zero | tr '\\000' a; echo; echo END"),
    );
    let mut owner = jar.connect(Role::Owner);
    owner.send(&Msg::Replay { from: 0 }).unwrap();
    // The program prints only once the owner is there to pace it: started
    // free, it may print everything before the owner connects.
    owner
        .send(&Msg::Input {
            bytes: b"go\n".to_vec(),
        })
        .unwrap();

    // With no acks the jar stops reading the program once a window is
    // unacknowledged: it reads while one is, so it stops within one read
    // (`PTY_READ`, 8 KiB) past the window, as its log says.
    let printed = || {
        printed_in(&field(
            &spyc_jar::client::describe(&jar.socket).expect("describe"),
            "log",
        ))
    };
    while_it_grows("the jar to stop at the window", &printed, |n| n >= window);
    let paused = printed();
    assert!(
        paused <= window + 8_192,
        "with no acks the program printed on: {paused} bytes against a window of {window}"
    );
    // The owner takes all of it; the log stays where it paused.
    let stalled = read_while_it_comes(&mut owner, false, |s| s.text.len() as u64 >= paused);
    assert_eq!(printed(), paused, "with no acks the program printed on");
    let got = stalled.text.len() as u64;
    assert_eq!(got, paused, "the owner was sent what the jar holds");

    owner.send(&Msg::Ack { offset: got }).unwrap();
    let mut rest = read_while_it_comes(&mut owner, true, |s| s.contains("END"));
    assert_eq!(
        rest.first_offset,
        Some(got),
        "picks up where the stall left off"
    );
    rest.text.splice(0..0, stalled.text);
    let a_count: usize = rest.text.iter().map(|b| usize::from(*b == b'a')).sum();
    assert_eq!(a_count, 2_000_000, "every byte arrived once");
    assert!(
        rest.frames.iter().all(|f| !matches!(f, Msg::Gap { .. })),
        "{:?}",
        rest.frames
    );
}

/// The crash case: an owner vanishes mid-stream, the program runs on, and the
/// next owner replays from what the first one acknowledged.
#[test]
fn a_new_owner_replays_from_what_the_last_one_acknowledged() {
    let dir = tempfile::tempdir().expect("tempdir");
    let go = dir.path().join("go");
    let mut jar = Jar::start(
        &["--ring", "8388608"],
        &sh(&test_programs::prints_lines_held_halfway(800, &go)),
    );
    let mut first = jar.connect(Role::Owner);
    first.send(&Msg::Replay { from: 0 }).unwrap();
    let early = read_while_it_comes(&mut first, true, |s| s.text.len() > 2_000);
    let acked = early.next_offset.unwrap();
    first.drop_connection();
    eventually("the first owner's lease to end", || {
        described(&jar, "owner") != "connected"
    });
    // Printed with no owner there: what the second is to be sent.
    std::fs::write(&go, "").expect("let the program go on");
    eventually("more to be printed", || {
        printed_in(&described(&jar, "log")) > acked
    });

    let mut second = jar.connect(Role::Owner);
    second.send(&Msg::Replay { from: acked }).unwrap();
    let rest = read_while_it_comes(&mut second, true, |s| s.contains("DONE-LOOP"));
    assert_eq!(rest.first_offset, Some(acked), "no byte lost or repeated");
    assert!(rest.contains("LINE-800"));
    assert!(
        rest.frames.iter().all(|f| !matches!(f, Msg::Gap { .. })),
        "{:?}",
        rest.frames
    );
}

/// With no owner, a full log drops its oldest bytes, and a later replay is told
/// which.
#[test]
fn an_ownerless_jar_drops_the_oldest_bytes_and_says_which() {
    let mut jar = Jar::start(
        &["--ring", "65536", "--window", "32768"],
        &sh("head -c 1000000 /dev/zero | tr '\\000' b; echo; echo END; sleep 5"),
    );
    // Until the program has printed it all, as the jar describes its log:
    // the million `b`s, then `\r\n` and `END\r\n`.
    let mut log = String::new();
    while_it_grows(
        "the program to print everything",
        || {
            log = field(
                &spyc_jar::client::describe(&jar.socket).expect("describe"),
                "log",
            );
            printed_in(&log)
        },
        |n| n >= 1_000_007,
    );
    let (mut owner, welcome) = jar.welcome(Role::Owner);
    let Msg::Welcome { base, head, .. } = welcome else {
        unreachable!()
    };
    assert!(
        base > 0,
        "the oldest bytes were dropped: base {base}, head {head}"
    );
    owner.send(&Msg::Replay { from: 0 }).unwrap();
    let seen = read_while_it_comes(&mut owner, true, |s| s.contains("END"));
    assert_eq!(seen.frames.first(), Some(&Msg::Gap { from: 0, to: base }));
    assert_eq!(seen.first_offset, Some(base));
    assert_eq!(described(&jar, "overflow"), "drop");
}

/// A jar that keeps its exit until read, a `!` capture's, keeps all its output
/// too. With no owner and its log full, the program waits to print more, and
/// the next owner is replayed every byte from the first.
#[test]
fn a_captures_jar_with_no_owner_holds_its_program_rather_than_drop_output() {
    let mut jar = Jar::keeping_its_exit(
        &["--ring", "65536", "--window", "32768"],
        &sh(&format!("{MILLION_BS}; echo; echo END")),
    );
    assert_every_byte_replays(&mut jar);
}

/// Prints a million `b`s.
const MILLION_BS: &str = "head -c 1000000 /dev/zero | tr '\\000' b";

/// The bytes the program has printed, from a jar's `log` description
/// (`HELD of CAP bytes held, PRINTED printed, from BASE`).
fn printed_in(log: &str) -> u64 {
    log.split(", ")
        .nth(1)
        .and_then(|s| s.split(' ').next())
        .and_then(|n| n.parse().ok())
        .unwrap_or(0)
}

/// Poll `measure` until `enough` holds of what it reads, each stretch with
/// no growth waited through [`Patience`]: a loaded machine slows a program,
/// and only one that stops for good fails.
fn while_it_grows(what: &str, mut measure: impl FnMut() -> u64, enough: impl Fn(u64) -> bool) {
    let mut last = measure();
    let mut patience = Patience::new(what);
    while !enough(last) {
        patience.tick(|| format!("stopped at {last}"));
        std::thread::sleep(Duration::from_millis(20));
        let now = measure();
        if now != last {
            patience.heard();
            last = now;
        }
    }
}

/// With no owner, `jar`'s program printed a million `b`s past its 64 KiB
/// ring and then `END`: once the log stops growing, a new owner is replayed
/// every byte from the first, with no gap.
pub(crate) fn assert_every_byte_replays(jar: &mut Jar) {
    // Until the jar has read all it will hold: with nobody there, it reads
    // the PTY while one more read (`PTY_READ`, 8 KiB) fits in the 64 KiB
    // ring, so it stops past 56 KiB, or once the program has printed all.
    while_it_grows(
        "the jar to fill its ring",
        || {
            printed_in(&field(
                &spyc_jar::client::describe(&jar.socket).expect("describe"),
                "log",
            ))
        },
        |n| n > 65_536 - 8_192,
    );
    let (mut owner, welcome) = jar.welcome(Role::Owner);
    let Msg::Welcome { base, .. } = welcome else {
        unreachable!()
    };
    assert_eq!(base, 0, "the jar dropped the output's start");
    owner.send(&Msg::Replay { from: 0 }).unwrap();
    let seen = read_while_it_comes(&mut owner, true, |s| s.contains("END"));
    assert!(
        !seen.frames.iter().any(|f| matches!(f, Msg::Gap { .. })),
        "{:?}",
        seen.frames
    );
    assert_eq!(seen.first_offset, Some(0));
    assert_eq!(
        String::from_utf8_lossy(&seen.text).matches('b').count(),
        1_000_000
    );
    assert_eq!(described(jar, "overflow"), "block");
}

#[test]
fn the_exit_is_reported_and_collecting_it_ends_the_jar() {
    let mut jar = Jar::start(&[], &sh("echo bye; exit 7"));
    let mut owner = jar.connect(Role::Owner);
    owner.send(&Msg::Replay { from: 0 }).unwrap();
    let seen = read_until(&mut owner, true, |s| {
        s.frames.iter().any(|f| matches!(f, Msg::Exited { .. }))
    });
    assert!(seen.contains("bye"), "output before the exit");
    assert!(
        seen.frames.contains(&Msg::Exited {
            code: 7,
            signaled: false
        }),
        "{:?}",
        seen.frames
    );
    owner.send(&Msg::AckExit).unwrap();
    assert!(
        jar.ended_within(Duration::from_secs(3)),
        "the jar ends once its exit is collected"
    );
    assert!(!jar.socket.exists(), "and removes its socket");
}

/// A `!` capture's jar keeps its output and exit, once its program has ended
/// with nobody there, until an owner collects them, however long past the jar's
/// own exit linger; then it ends.
#[test]
fn a_captures_exit_is_kept_until_an_owner_collects_it() {
    let mut jar = Jar::keeping_its_exit(&["--linger-ms", "300"], &sh("echo RESULT=42; exit 7"));
    eventually("the program ended", || {
        spyc_jar::client::describe(&jar.socket).is_ok_and(|f| field(&f, "exit") == "7")
    });
    assert!(
        !jar.ended_within(Duration::from_secs(2)),
        "the jar ended with its output unread"
    );
    let mut owner = jar.connect(Role::Owner);
    owner.send(&Msg::Replay { from: 0 }).unwrap();
    let seen = read_until(&mut owner, true, |s| {
        s.frames.iter().any(|f| matches!(f, Msg::Exited { .. }))
    });
    assert!(seen.contains("RESULT=42"), "the output is all there");
    owner.send(&Msg::AckExit).unwrap();
    assert!(
        jar.ended_within(Duration::from_secs(3)),
        "the jar ends once its exit is collected"
    );
}

/// A resize is logged at the offset it took effect.
#[test]
fn a_resize_is_logged_where_it_happened() {
    let mut jar = Jar::start(&[], &sh("read go; stty size; sleep 1"));
    let mut owner = jar.connect(Role::Owner);
    owner.send(&Msg::Replay { from: 0 }).unwrap();
    owner
        .send(&Msg::Resize {
            rows: 41,
            cols: 101,
            px_w: 0,
            px_h: 0,
        })
        .unwrap();
    owner
        .send(&Msg::Input {
            bytes: b"\n".to_vec(),
        })
        .unwrap();
    let seen = read_until(&mut owner, true, |s| s.contains("41 101"));
    assert!(
        seen.frames.iter().any(|f| matches!(
            f,
            Msg::Resized {
                rows: 41,
                cols: 101,
                ..
            }
        )),
        "{:?}",
        seen.frames
    );
}

#[test]
fn a_stored_snapshot_is_handed_to_the_next_client() {
    let mut jar = Jar::start(&[], &["/bin/cat"]);
    let owner = jar.connect(Role::Owner);
    let snap = Snapshot {
        format: SNAPSHOT_VT,
        offset: 0,
        rows: 24,
        cols: 80,
        blob: b"\x1b[2Jscreen".to_vec(),
    };
    owner.send(&Msg::StoreSnapshot(snap.clone())).unwrap();
    owner.drop_connection();
    eventually("the snapshot to be stored", || {
        !described(&jar, "snapshots").is_empty()
    });
    let mut next = jar.connect(Role::Reader);
    next.send(&Msg::FetchSnapshot).unwrap();
    let reply = next_msg(&mut next).unwrap();
    assert_eq!(reply, Some(Msg::Snapshot(Some(snap))));
}

/// An owner that goes silent past the deadline loses its lease, even though its
/// socket is still open, and another can take the jar.
#[test]
fn a_silent_owner_loses_the_jar() {
    let mut jar = Jar::start(&["--deadline-ms", "300"], &["/bin/cat"]);
    let mut silent = jar.connect(Role::Owner);
    // It sends nothing, so the read ends only when the jar closes it.
    let after = next_msg(&mut silent);
    assert!(
        !matches!(after, Ok(None)),
        "the jar closed the silent owner's connection: {after:?}"
    );
    // The connection ends before the jar's reader for it lets the lease go.
    eventually("the jar to let the silent owner's lease go", || {
        described(&jar, "owner") != "connected"
    });
    assert_eq!(
        described(&jar, spyc_jar::state::OWNER_LEFT),
        spyc_jar::state::OwnerLeft::Silent.word()
    );
    let _next = jar.connect(Role::Owner);
}

#[test]
fn one_owner_at_a_time_and_a_reader_cannot_type() {
    let mut jar = Jar::start(&[], &["/bin/cat"]);
    let _owner = jar.connect(Role::Owner);
    let second = answered_at(&jar.socket, Role::Owner, TOKEN);
    assert!(
        second.is_err(),
        "a second owner is refused while the first is live"
    );

    let mut reader = jar.connect(Role::Reader);
    reader
        .send(&Msg::Input {
            bytes: b"x".to_vec(),
        })
        .unwrap();
    let reply = next_msg(&mut reader).unwrap();
    assert!(matches!(reply, Some(Msg::Refused { .. })), "{reply:?}");
}

#[test]
fn ping_is_answered() {
    let mut jar = Jar::start(&[], &["/bin/cat"]);
    let mut owner = jar.connect(Role::Owner);
    owner.send(&Msg::Ping { n: 41 }).unwrap();
    assert_eq!(next_msg(&mut owner).unwrap(), Some(Msg::Pong { n: 41 }));
}

/// A `hello` names the highest version its client speaks, and the welcome the
/// one the connection speaks: a newer client, capabilities after its token,
/// learns from the welcome that this jar is version 1, with no refusal and
/// no second try. Version 0 is no version.
#[test]
fn a_newer_client_is_welcomed_at_version_1() {
    use spyc_jar::proto;
    let mut jar = Jar::start(&[], &["/bin/cat"]);
    drop(jar.connect(Role::Reader));
    let hello = |version: u16| {
        let mut p = version.to_be_bytes().to_vec();
        p.push(Role::Owner as u8);
        p.extend(u16::try_from(TOKEN.len()).unwrap().to_be_bytes());
        p.extend(TOKEN);
        p.extend(b"\x00\x02caps from a later version");
        let mut f = u32::try_from(p.len() + 2).unwrap().to_be_bytes().to_vec();
        f.extend([1, proto::CRITICAL]);
        f.extend(p);
        f
    };
    let mut s = std::os::unix::net::UnixStream::connect(&jar.socket).unwrap();
    s.set_read_timeout(Some(SETTLE_GUARD)).unwrap();
    s.write_all(&hello(2)).unwrap();
    let welcome = proto::read_msg(&mut s).unwrap();
    assert!(
        matches!(welcome, Some(Msg::Welcome { version: 1, .. })),
        "{welcome:?}"
    );
    // It owns the jar: the owner's frames come back to it.
    proto::write_msg(&mut s, &Msg::Ping { n: 9 }).unwrap();
    while proto::read_msg(&mut s).unwrap() != Some(Msg::Pong { n: 9 }) {}
    drop(s);

    let mut zero = std::os::unix::net::UnixStream::connect(&jar.socket).unwrap();
    zero.set_read_timeout(Some(SETTLE_GUARD)).unwrap();
    zero.write_all(&hello(0)).unwrap();
    assert!(matches!(
        proto::read_msg(&mut zero).unwrap(),
        Some(Msg::Refused { .. })
    ));
}

/// The jar reports the PTY's foreground process group, which only it can read:
/// the shell's at first, then a job's while the shell runs one.
#[test]
fn the_foreground_process_group_is_reported_as_it_changes() {
    let mut jar = Jar::start(&[], &["/bin/sh", "-i"]);
    let (mut owner, welcome) = jar.welcome(Role::Owner);
    let Msg::Welcome { child_pid, .. } = welcome else {
        unreachable!()
    };
    owner.send(&Msg::Replay { from: 0 }).unwrap();
    let shell = read_until(&mut owner, true, |s| {
        s.frames.contains(&Msg::Foreground { pgid: child_pid })
    });
    assert!(
        !shell.frames.is_empty(),
        "the shell's own group is reported"
    );
    owner
        .send(&Msg::Input {
            bytes: b"sleep 3\n".to_vec(),
        })
        .unwrap();
    // The job prints nothing: the jar reads the group again at the owner's
    // next word, as spyc's owner pings while it has nothing to send.
    let mut patience = Patience::new("a job's group to be reported");
    let mut n = 0;
    let mut job = Seen::default();
    while !job
        .frames
        .iter()
        .any(|f| matches!(f, Msg::Foreground { pgid } if *pgid != child_pid))
    {
        patience.tick(|| format!("frames {:?}", job.frames));
        n += 1;
        owner.send(&Msg::Ping { n }).unwrap();
        if let Some(m) = owner.recv(Duration::from_millis(200)).expect("recv") {
            job.take(m);
            if let Some(next) = job.next_offset {
                owner.send(&Msg::Ack { offset: next }).expect("ack");
            }
        }
    }
}

// The jar replaces its own binary under a running program.

/// A program that counts forever and echoes back each line it's sent, so a
/// lost or repeated byte shows as a broken count and input as `got=`. The
/// terminal doesn't echo what's typed: an echo lands inside a count's line
/// under load, which reads as a count missing.
fn counter() -> Vec<&'static str> {
    static PROGRAM: std::sync::LazyLock<String> =
        std::sync::LazyLock::new(test_programs::counts_and_echoes);
    vec!["/bin/sh", "-c", &PROGRAM]
}

/// The counts seen, which must run 1, 2, 3… with nothing missing or doubled.
fn counts(seen: &Seen) -> Vec<u64> {
    String::from_utf8_lossy(&seen.text)
        .lines()
        .filter_map(|l| l.trim().strip_prefix("n=")?.parse().ok())
        .collect()
}

/// The counts run 1, 2, 3… A break fails with the text around it and where
/// each other frame (an upgrade's `upgraded` among them) arrived.
fn assert_unbroken(seen: &Seen) {
    let mut last: Option<(u64, usize)> = None;
    let mut at = 0;
    for line in seen.text.split_inclusive(|b| *b == b'\n') {
        let n = std::str::from_utf8(line)
            .ok()
            .and_then(|l| l.trim().strip_prefix("n=")?.parse::<u64>().ok());
        if let Some(n) = n {
            if let Some((before, from)) = last
                && n != before + 1
            {
                let window = &seen.text
                    [from.saturating_sub(300)..(at + line.len() + 300).min(seen.text.len())];
                let frames: Vec<_> = seen.frames_at.iter().zip(&seen.frames).collect();
                panic!(
                    "the count runs on unbroken: {before} then {n}, at byte {at}; the text around it: {:?}; frames by the byte they came after: {frames:?}",
                    String::from_utf8_lossy(window)
                );
            }
            last = Some((n, at));
        }
        at += line.len();
    }
    assert!(last.is_some(), "the program printed counts");
}

/// A copy of the jar's binary under another name, so the upgrade can be seen
/// to have run it.
fn next_binary(dir: &std::path::Path) -> PathBuf {
    let next = dir.join("jar-next");
    copy_program(env!("CARGO_BIN_EXE_spyc-jar"), &next).expect("copy the jar binary");
    next
}

#[test]
fn an_upgrade_keeps_the_program_its_pty_and_every_connection() {
    let mut jar = Jar::start(&[], &counter());
    let mut owner = jar.connect(Role::Owner);
    let mut reader = jar.connect(Role::Reader);
    owner.send(&Msg::Replay { from: 0 }).expect("replay");
    reader.send(&Msg::Replay { from: 0 }).expect("replay");
    // The reader reads throughout, as a real one does: one that stops lets
    // its socket fill, its writer can't park, and the upgrade is busy. It
    // reads until it hears the upgrade or its connection ends; how long
    // that may take is bounded from the owner's `upgraded`, not from here.
    let (heard, reader_heard) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut seen = Seen::default();
        let got = loop {
            match reader.recv(Duration::from_millis(200)) {
                Ok(Some(m @ Msg::Upgraded { .. })) => {
                    seen.take(m);
                    break Ok(seen);
                }
                Ok(Some(m)) => seen.take(m),
                Ok(None) => {}
                Err(e) => {
                    break Err(format!(
                        "the reader's connection ended after {} bytes: {e:#}",
                        seen.text.len()
                    ));
                }
            }
        };
        let _ = heard.send(got);
    });
    let next = next_binary(jar.dir.path());
    let mut seen = read_while_it_comes(&mut owner, true, |s| {
        counts(s).last().is_some_and(|n| *n >= 30)
    });
    let before = jar.process.id();
    owner
        .send(&Msg::Upgrade {
            binary: next.display().to_string(),
        })
        .expect("upgrade");
    let until = Instant::now() + UPGRADE_AT_MOST;
    while !seen
        .frames
        .iter()
        .any(|f| matches!(f, Msg::Upgraded { .. }))
    {
        assert!(
            Instant::now() < until,
            "no Upgraded; frames {:?}",
            seen.frames
        );
        if let Some(m) = owner.recv(Duration::from_millis(200)).expect("recv") {
            seen.take(m);
            if let Some(next) = seen.next_offset {
                owner.send(&Msg::Ack { offset: next }).expect("ack");
            }
        }
    }
    let build = seen.frames.iter().find_map(|f| match f {
        Msg::Upgraded { build } => Some(build.clone()),
        _ => None,
    });
    assert!(
        build.is_some_and(|b| b.starts_with("jar-next")),
        "the new binary runs"
    );
    assert!(
        jar.process.try_wait().expect("try_wait").is_none(),
        "the jar's process lives on"
    );
    assert_eq!(jar.process.id(), before);

    // The same program, counting on from where it was, still reading input.
    owner
        .send(&Msg::Input {
            bytes: b"after\n".to_vec(),
        })
        .expect("input");
    let at = counts(&seen).last().copied().unwrap_or(0);
    let mut patience = Patience::new("the program's count and its input after the upgrade");
    loop {
        patience.tick(|| {
            format!(
                "last count {:?}, got: {}, tail {:?}, frames {:?}",
                counts(&seen).last(),
                seen.contains("got=after"),
                String::from_utf8_lossy(&seen.text[seen.text.len().saturating_sub(120)..]),
                seen.frames
            )
        });
        if let Some(m) = owner.recv(Duration::from_millis(200)).expect("recv") {
            seen.take(m);
            if let Some(next) = seen.next_offset {
                owner.send(&Msg::Ack { offset: next }).expect("ack");
            }
        }
        if seen.contains("got=after") && counts(&seen).last().is_some_and(|n| *n >= at + 30) {
            break;
        }
    }
    assert_unbroken(&seen);

    // The reader's connection crossed too, and the listener takes new ones.
    let r = received(
        &reader_heard,
        "the reader to hear the upgrade the owner heard",
    )
    .unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(r.first_offset, Some(0), "the reader replays from the start");
    let (_late, welcome) = jar.welcome(Role::Reader);
    assert!(matches!(welcome, Msg::Welcome { .. }));

    // A resize after the upgrade reaches the PTY.
    owner
        .send(&Msg::Resize {
            rows: 33,
            cols: 99,
            px_w: 0,
            px_h: 0,
        })
        .expect("resize");
    let s = read_until(&mut owner, true, |s| {
        s.frames.iter().any(|f| {
            matches!(
                f,
                Msg::Resized {
                    rows: 33,
                    cols: 99,
                    ..
                }
            )
        })
    });
    assert!(!s.frames.is_empty(), "the resize is in the log");
}

/// A new binary for an upgrade, in `dir`, that refuses it, marking `mark`
/// as it does. Built here, not a system binary: macOS kills a copy of
/// `/usr/bin/false` for its signature, a refusal the binary never made.
fn refusing_jar(dir: &std::path::Path, mark: &std::path::Path) -> std::path::PathBuf {
    let path = dir.join("jar-refusing");
    write_program(
        &path,
        format!("#!/bin/sh\ntouch '{}'\nexit 1\n", mark.display()),
    )
    .expect("write the refusing jar");
    path
}

#[test]
fn an_upgrade_the_new_binary_refuses_leaves_the_old_jar_running() {
    let mut jar = Jar::start(&[], &counter());
    let mut owner = jar.connect(Role::Owner);
    owner.send(&Msg::Replay { from: 0 }).expect("replay");
    let mut seen = read_while_it_comes(&mut owner, true, |s| {
        counts(s).last().is_some_and(|n| *n >= 10)
    });
    // The refusal must be the new binary's own: one that ran, and said no.
    let refused = jar.dir.path().join("refused");
    let refusing = refusing_jar(jar.dir.path(), &refused);
    for binary in [refusing.to_str().expect("a path"), "/nonexistent/spyc-jar"] {
        owner
            .send(&Msg::Upgrade {
                binary: binary.into(),
            })
            .expect("upgrade");
        let until = Instant::now() + UPGRADE_AT_MOST;
        loop {
            assert!(Instant::now() < until, "no refusal for {binary}");
            if let Some(m) = owner.recv(Duration::from_millis(200)).expect("recv") {
                if let Msg::Refused { why, .. } = &m {
                    assert!(why.contains("upgrade refused"), "{why}");
                    break;
                }
                seen.take(m);
                if let Some(next) = seen.next_offset {
                    owner.send(&Msg::Ack { offset: next }).expect("ack");
                }
            }
        }
    }
    let at = counts(&seen).last().copied().unwrap_or(0);
    let mut more = read_while_it_comes(&mut owner, true, |s| {
        counts(s).last().is_some_and(|n| *n >= at + 20)
    });
    assert!(
        !seen
            .frames
            .iter()
            .chain(&more.frames)
            .any(|f| matches!(f, Msg::Upgraded { .. }))
    );
    more.text.splice(0..0, seen.text.clone());
    assert_unbroken(&more);
    assert!(
        refused.exists(),
        "the refusing binary never ran: the refusal wasn't its own"
    );
}

#[test]
fn a_jar_upgrades_again_after_an_upgrade() {
    let mut jar = Jar::start(&[], &counter());
    let mut owner = jar.connect(Role::Owner);
    owner.send(&Msg::Replay { from: 0 }).expect("replay");
    let next = next_binary(jar.dir.path());
    let mut seen = read_while_it_comes(&mut owner, true, |s| {
        counts(s).last().is_some_and(|n| *n >= 5)
    });
    for _ in 0..3 {
        let upgrades = |s: &Seen| {
            s.frames
                .iter()
                .filter(|f| matches!(f, Msg::Upgraded { .. }))
                .count()
        };
        let had = upgrades(&seen);
        owner
            .send(&Msg::Upgrade {
                binary: next.display().to_string(),
            })
            .expect("upgrade");
        let until = Instant::now() + UPGRADE_AT_MOST;
        while upgrades(&seen) == had {
            assert!(
                Instant::now() < until,
                "no Upgraded; frames {:?}",
                seen.frames
            );
            if let Some(m) = owner.recv(Duration::from_millis(200)).expect("recv") {
                seen.take(m);
                if let Some(next) = seen.next_offset {
                    owner.send(&Msg::Ack { offset: next }).expect("ack");
                }
            }
        }
    }
    let at = counts(&seen).last().copied().unwrap_or(0);
    let more = read_while_it_comes(&mut owner, true, |s| {
        counts(s).last().is_some_and(|n| *n >= at + 10)
    });
    seen.text.extend(more.text);
    assert_unbroken(&seen);
}

#[test]
fn an_upgrade_survives_unix_sockets_closing_elsewhere() {
    // On macOS any unix socket closing runs the collector that flushes a
    // socket whose every reference is in flight, as a jar's connections are
    // across its `exec`. Without the holder, every upgrade here cut them.
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let churn = {
        let stop = std::sync::Arc::clone(&stop);
        std::thread::spawn(move || {
            while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                let _ = std::os::unix::net::UnixStream::pair();
            }
        })
    };
    let mut jar = Jar::start(&[], &counter());
    let mut owner = jar.connect(Role::Owner);
    let mut reader = jar.connect(Role::Reader);
    owner.send(&Msg::Replay { from: 0 }).expect("replay");
    let next = next_binary(jar.dir.path());
    let mut seen = read_while_it_comes(&mut owner, true, |s| {
        counts(s).last().is_some_and(|n| *n >= 5)
    });
    for round in 1..=3 {
        owner
            .send(&Msg::Upgrade {
                binary: next.display().to_string(),
            })
            .expect("upgrade");
        let more = read_until_within(&mut owner, true, UPGRADE_AT_MOST, |s| {
            s.frames.iter().any(|f| matches!(f, Msg::Upgraded { .. }))
        });
        seen.text.extend(more.text);
        let at = counts(&seen).last().copied().unwrap_or(0);
        let more = read_while_it_comes(&mut owner, true, |s| {
            counts(s).last().is_some_and(|n| *n >= at + 5)
        });
        seen.text.extend(more.text);
        reader.send(&Msg::Ping { n: round }).expect("ping");
        assert!(
            matches!(recv_matching(&mut reader, |m| matches!(m, Msg::Pong { .. })), Msg::Pong { n } if n == round)
        );
    }
    stop.store(true, std::sync::atomic::Ordering::Relaxed);
    let _ = churn.join();
    assert_unbroken(&seen);
}

// How a jar ends, and how it describes itself.

fn field(fields: &[(String, String)], key: &str) -> String {
    fields
        .iter()
        .find(|(k, _)| k == key)
        .map_or_else(String::new, |(_, v)| v.clone())
}

#[test]
fn a_finite_linger_ends_the_program_once_its_owner_has_gone() {
    for (program, why) in [
        ("sleep 1000".to_string(), "a program that ends on a hangup"),
        (test_programs::ignores_hangup(), "a program that ignores it"),
    ] {
        let mut jar = Jar::start(&["--linger-ownerless-ms", "300"], &sh(&program));
        let owner = jar.connect(Role::Owner);
        std::thread::sleep(Duration::from_millis(500));
        assert!(
            jar.process.try_wait().expect("try_wait").is_none(),
            "{why}: alive while owned"
        );
        owner.drop_connection();
        assert!(
            jar.ended_within(Duration::from_secs(6)),
            "{why}: the jar ended after its linger"
        );
        assert!(
            jar.program.is_some_and(|p| !running(p)),
            "{why}: the program is gone too"
        );
    }
}

#[test]
fn without_a_linger_the_program_waits_for_an_owner() {
    let mut jar = Jar::start(&[], &sh("sleep 1000"));
    jar.connect(Role::Owner).drop_connection();
    std::thread::sleep(Duration::from_secs(2));
    assert!(
        jar.process.try_wait().expect("try_wait").is_none(),
        "the jar waits"
    );
    let (_again, welcome) = jar.welcome(Role::Owner);
    assert!(
        matches!(welcome, Msg::Welcome { .. }),
        "and a new owner gets it"
    );
}

#[test]
fn a_jar_describes_itself_and_keeps_its_identity_across_an_upgrade() {
    let mut jar = Jar::start(&["--linger-ownerless-ms", "60000"], &sh("sleep 1000"));
    let _owner = jar.connect(Role::Owner);
    let before = spyc_jar::client::describe(&jar.socket).expect("describe");
    assert_eq!(
        field(&before, "program_pid"),
        jar.program.expect("pid").to_string()
    );
    assert_eq!(field(&before, "linger"), "60000 ms");
    assert_eq!(field(&before, "overflow"), "drop");
    assert_eq!(field(&before, "owner"), "connected");
    assert_eq!(field(&before, "pid"), jar.process.id().to_string());
    assert!(
        !field(&before, "commit").is_empty(),
        "the binary knows its commit"
    );

    let next = next_binary(jar.dir.path());
    let (mut asker, _) = answered_at(&jar.socket, Role::Reader, TOKEN).expect("connect");
    asker
        .send(&Msg::Upgrade {
            binary: next.display().to_string(),
        })
        .expect("upgrade");
    read_until_within(&mut asker, false, UPGRADE_AT_MOST, |s| {
        s.frames.iter().any(|f| matches!(f, Msg::Upgraded { .. }))
    });
    let after = spyc_jar::client::describe(&jar.socket).expect("describe");
    for key in ["instance", "created", "pid", "program_pid", "linger"] {
        assert_eq!(
            field(&before, key),
            field(&after, key),
            "{key} survives the upgrade"
        );
    }
    assert!(field(&after, "build").starts_with("jar-next"));
}

// The token every role but a lookup presents.

#[test]
fn without_the_token_a_client_can_only_ask_what_the_jar_is() {
    let mut jar = Jar::start(&[], &sh("echo secret-on-screen; sleep 1000"));
    let _owner = jar.connect(Role::Owner);
    for role in [Role::Owner, Role::Reader] {
        for token in [&b""[..], b"test-token-0123456780", b"test-token-012345678"] {
            let got = answered_at(&jar.socket, role, token);
            assert!(
                got.is_err_and(|e| e.to_string().contains("wrong token")),
                "{role:?} with {token:?}"
            );
        }
    }
    let (mut lookup, _) = answered_at(&jar.socket, Role::Lookup, b"").expect("a lookup");
    for msg in [
        Msg::Replay { from: 0 },
        Msg::FetchSnapshot,
        Msg::Input {
            bytes: b"x".to_vec(),
        },
        Msg::Upgrade {
            binary: "/bin/sh".into(),
        },
    ] {
        lookup.send(&msg).expect("send");
        let answer = recv_matching(&mut lookup, |m| {
            matches!(m, Msg::Refused { .. } | Msg::Output { .. })
        });
        assert!(
            matches!(answer, Msg::Refused { .. }),
            "{msg:?} from a lookup: {answer:?}"
        );
    }
    lookup.send(&Msg::Describe).expect("describe");
    let answer = recv_matching(&mut lookup, |m| matches!(m, Msg::Description { .. }));
    let Msg::Description { fields } = answer else {
        unreachable!()
    };
    assert!(
        fields.iter().all(|(_, v)| !v.contains("test-token")),
        "the token is never described"
    );
}

/// The first message `want` accepts; a clock never decides that none will
/// come (see [`Patience`]).
fn recv_matching(client: &mut Client, want: impl Fn(&Msg) -> bool) -> Msg {
    let mut patience = Patience::new("a matching message");
    loop {
        patience.tick(String::new);
        if let Some(m) = client.recv(Duration::from_millis(200)).expect("recv")
            && want(&m)
        {
            return m;
        }
    }
}

/// [`recv_matching`], within `wait`.
fn recv_matching_within(client: &mut Client, wait: Duration, want: impl Fn(&Msg) -> bool) -> Msg {
    let until = Instant::now() + wait;
    while Instant::now() < until {
        if let Some(m) = client.recv(Duration::from_millis(200)).expect("recv")
            && want(&m)
        {
            return m;
        }
    }
    panic!("no matching message within {wait:?}");
}

/// The answer to an upgrade an owner asked for, within [`UPGRADE_AT_MOST`],
/// pinging meanwhile: an owner waiting out the answer keeps its lease as
/// spyc's does, rather than fall silent past the jar's deadline and lose it.
fn upgrade_answer_pinging(owner: &mut Client, want: impl Fn(&Msg) -> bool) -> Msg {
    let until = Instant::now() + UPGRADE_AT_MOST;
    let mut n = 1 << 40;
    let mut pinged = Instant::now();
    while Instant::now() < until {
        if pinged.elapsed() >= Duration::from_secs(1) {
            n += 1;
            let _ = owner.send(&Msg::Ping { n });
            pinged = Instant::now();
        }
        match owner.recv(Duration::from_millis(200)).expect("recv") {
            Some(m) if want(&m) => return m,
            Some(Msg::Output { offset, bytes }) => {
                let _ = owner.send(&Msg::Ack {
                    offset: offset + bytes.len() as u64,
                });
            }
            _ => {}
        }
    }
    panic!("no answer to the upgrade within {UPGRADE_AT_MOST:?}");
}

// The $TMPDIR check: macOS's cleaner may delete a socket left untouched for
// days. The jar puts its address back.

#[test]
fn a_jar_whose_socket_was_deleted_binds_it_again() {
    // A debug build looks at its socket this often, not once a minute.
    let mut jar = Jar::start_env(
        &[("SPYC_JAR_SOCKET_CHECK_MS", std::path::Path::new("100"))],
        &[],
        &sh("sleep 1000"),
    );
    let owner = jar.connect(Role::Owner);
    // The directory goes in one step, its socket and lock file with it, as a
    // logout's unmount takes `/run/user/UID`: deleted one by one, a socket
    // check between the deletes put the socket back, and the directory
    // wasn't empty (#1513).
    let dir = jar.socket.parent().expect("its directory").to_path_buf();
    let aside = dir.with_extension("gone");
    std::fs::rename(&dir, &aside).expect("its directory goes");
    eventually("the socket back", || jar.socket.exists());
    std::fs::remove_dir_all(&aside).expect("clear what went");
    let mode = std::os::unix::fs::PermissionsExt::mode(
        &std::fs::metadata(jar.socket.parent().expect("dir"))
            .expect("stat")
            .permissions(),
    );
    assert_eq!(mode & 0o777, 0o700, "its directory is private again");
    eventually("the lock held again", || {
        spyc_jar::lock::state(&jar.socket) == spyc_jar::lock::LockState::Held
    });
    let (mut reader, _) = answered_at(&jar.socket, Role::Reader, TOKEN).expect("a new connection");
    reader.send(&Msg::Ping { n: 7 }).expect("ping");
    assert!(matches!(
        recv_matching(&mut reader, |m| matches!(m, Msg::Pong { .. })),
        Msg::Pong { n: 7 }
    ));
    owner
        .send(&Msg::Ping { n: 1 })
        .expect("the owner's connection is untouched");
}

// What a jar refuses, and what it tells its program.

fn refusal(r: anyhow::Result<Client>) -> u16 {
    let e = r.err().expect("refused");
    e.downcast_ref::<spyc_jar::client::Refusal>()
        .unwrap_or_else(|| panic!("not a refusal: {e:#}"))
        .reason
}

fn try_connect(jar: &Jar, role: Role, token: &[u8]) -> anyhow::Result<Client> {
    answered_at(&jar.socket, role, token).map(|(c, _)| c)
}

/// A refusal says why, as a reason a client can act on.
#[test]
fn a_refusal_says_why() {
    use spyc_jar::proto::reason;
    let mut jar = Jar::start(&[], &["/bin/cat"]);
    let mut owner = jar.connect(Role::Owner);
    assert_eq!(
        refusal(try_connect(&jar, Role::Reader, b"not-the-token-at-all")),
        reason::WRONG_TOKEN
    );
    assert_eq!(
        refusal(try_connect(&jar, Role::Owner, TOKEN)),
        reason::OWNER_PRESENT
    );
    assert_eq!(
        refusal(try_connect(&jar, Role::Program, b"")),
        reason::ROLE_NOT_PERMITTED,
        "the test isn't the jar's program"
    );
    let reader = jar.connect(Role::Reader);
    reader
        .send(&Msg::Input {
            bytes: b"x".to_vec(),
        })
        .unwrap();
    let mut reader = reader;
    let m = recv_matching(&mut reader, |m| matches!(m, Msg::Refused { .. }));
    assert!(
        matches!(
            m,
            Msg::Refused {
                reason: reason::ROLE_NOT_PERMITTED,
                ..
            }
        ),
        "{m:?}"
    );
    owner
        .send(&Msg::StoreSnapshot(Snapshot {
            format: SNAPSHOT_VT,
            offset: 1 << 40,
            rows: 24,
            cols: 80,
            blob: b"x".to_vec(),
        }))
        .unwrap();
    let m = recv_matching(&mut owner, |m| matches!(m, Msg::Refused { .. }));
    assert!(
        matches!(
            m,
            Msg::Refused {
                reason: reason::INVALID,
                ..
            }
        ),
        "{m:?}"
    );
}

/// A jar asked for a wire version it doesn't speak, or for none, exits with 75
/// before it binds its socket or starts the program.
#[test]
fn a_jar_asked_for_a_wire_version_it_doesnt_speak_exits_75() {
    for wire in [Some("2"), Some("0"), None] {
        let dir = socket_dir();
        let socket = dir.path().join("j.sock");
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_spyc-jar"));
        test_jars::tie(&mut cmd);
        if let Some(w) = wire {
            cmd.args(["--wire", w]);
        }
        let mark = dir.path().join("ran");
        let script = format!("touch {}", mark.display());
        let mut jar = cmd
            .stdin(Stdio::piped())
            .stderr(Stdio::null())
            .fork_spawn()
            .unwrap();
        // A jar that refuses may have gone before its start arrives.
        let _ = jar
            .stdin
            .take()
            .unwrap()
            .write_all(&start(&socket, None, &["/bin/sh", "-c", &script]).encode());
        let status = jar.wait().unwrap();
        assert_eq!(status.code(), Some(75), "--wire {wire:?}");
        std::thread::sleep(Duration::from_millis(200));
        assert!(
            !socket.exists() && !mark.exists(),
            "--wire {wire:?} started something"
        );
    }
}

/// A jar listens only in a directory of its user's own, `0700` and not a link;
/// anywhere else it starts nothing.
#[test]
fn a_jar_refuses_a_socket_directory_others_could_reach() {
    use std::os::unix::fs::PermissionsExt;
    let dir = socket_dir();
    let open = dir.path().join("open");
    std::fs::create_dir(&open).unwrap();
    std::fs::set_permissions(&open, std::fs::Permissions::from_mode(0o755)).unwrap();
    let private = dir.path().join("private");
    std::fs::create_dir(&private).unwrap();
    std::fs::set_permissions(&private, std::fs::Permissions::from_mode(0o700)).unwrap();
    let linked = dir.path().join("linked");
    std::os::unix::fs::symlink(&private, &linked).unwrap();
    for (i, (sockets, ok)) in [(&private, true), (&open, false), (&linked, false)]
        .into_iter()
        .enumerate()
    {
        let socket = sockets.join(format!("j{i}.sock"));
        let mark = dir.path().join("ran");
        let _ = std::fs::remove_file(&mark);
        let mut jar = test_jars::tie(&mut Command::new(env!("CARGO_BIN_EXE_spyc-jar")))
            .args(["--wire", "1"])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .fork_spawn()
            .unwrap();
        let touch = format!("touch {}", mark.display());
        let started = start(&socket, None, &["/bin/sh", "-c", &touch]);
        jar.stdin
            .take()
            .unwrap()
            .write_all(&started.encode())
            .unwrap();
        if ok {
            eventually("the program runs", || mark.exists());
            let _ = jar.kill();
            let _ = jar.wait();
            continue;
        }
        let status = jar.wait().unwrap();
        assert!(!status.success(), "{}: the jar ran", sockets.display());
        assert!(
            !socket.exists() && !mark.exists(),
            "{}: the jar started something",
            sockets.display()
        );
    }
}

/// A program in a jar, and whatever it starts, finds the jar by
/// `SPYC_JAR_SOCKET`, not by working the path out again.
#[test]
fn a_program_knows_its_jars_socket() {
    let mut jar = Jar::start(&[], &sh("echo \"sock=$SPYC_JAR_SOCKET.\"; exec cat"));
    let want = format!("sock={}.", jar.socket.display());
    let mut owner = jar.connect(Role::Owner);
    owner.send(&Msg::Replay { from: 0 }).unwrap();
    read_until(&mut owner, true, |s| s.contains(&want));
}

/// The program hears an owner attach and go, and can ask the jar to detach its
/// owner once what it printed has gone out.
#[test]
fn the_program_hears_attaches_and_detaches_its_owner() {
    let program = [env!("CARGO_BIN_EXE_spyc-jar"), "program-events"];
    let mut jar = Jar::start(&[], &program);
    let mut owner = jar.connect(Role::Owner);
    owner.send(&Msg::Replay { from: 0 }).unwrap();
    read_until(&mut owner, true, |s| s.contains("program: attached"));
    let fields = spyc_jar::client::describe(&jar.socket).unwrap();
    assert_eq!(field(&fields, "owner_pid"), std::process::id().to_string());
    owner
        .send(&Msg::Input {
            bytes: b"detach\r".to_vec(),
        })
        .unwrap();
    // Everything up to its last words, then the connection ends.
    let mut seen = Seen::default();
    // The jar says why the lease ended: the program's detach, not the
    // owner's 10 s deadline, which would end it anyway.
    let mut patience = Patience::new("the owner to be detached");
    loop {
        patience.tick(String::new);
        match owner.recv(Duration::from_millis(200)) {
            Ok(Some(m)) => seen.take(m),
            Ok(None) => {}
            Err(_) => break,
        }
    }
    assert!(
        seen.contains("program: bye"),
        "its last words reached the owner"
    );
    // The connection ends before the jar's reader for it lets the lease go.
    eventually("the jar to let the detached owner's lease go", || {
        described(&jar, "owner").starts_with("none")
    });
    assert_eq!(
        described(&jar, spyc_jar::state::OWNER_LEFT),
        spyc_jar::state::OwnerLeft::Detached.word()
    );
    assert!(described(&jar, "exit").is_empty(), "the program runs on");
    let mut again = jar.connect(Role::Owner);
    again.send(&Msg::Replay { from: 0 }).unwrap();
    read_until(&mut again, true, |s| {
        String::from_utf8_lossy(&s.text)
            .matches("program: attached")
            .count()
            == 2
            && s.contains("program: detached")
    });
}

/// A program hears one `attached` for each owner, however its own connection
/// and the owner's race. An owner that connects as the program does, here at
/// once, must not be told to it twice: once by the owner's arrival and once by
/// the program's, both read after either had registered.
#[test]
fn a_program_hears_one_attached_per_owner_however_the_connections_race() {
    let program = [env!("CARGO_BIN_EXE_spyc-jar"), "program-events"];
    for round in 0..40 {
        let mut jar = Jar::start(&[], &program);
        let mut owner = jar.connect(Role::Owner);
        owner.send(&Msg::Replay { from: 0 }).unwrap();
        read_until(&mut owner, true, |s| s.contains("program: attached"));
        // The owner leaves: the program hears `detached` after anything the
        // jar told it before, a second `attached` included.
        owner.drop_connection();
        let mut reader = jar.connect(Role::Reader);
        reader.send(&Msg::Replay { from: 0 }).unwrap();
        let seen = read_until(&mut reader, false, |s| s.contains("program: detached"));
        let text = String::from_utf8_lossy(&seen.text);
        let before = &text[..text.find("program: detached").unwrap_or(text.len())];
        let heard = before.matches("program: attached").count();
        assert_eq!(
            heard, 1,
            "round {round}: the program heard {heard} for one owner"
        );
    }
}

/// A program that asks to detach its owner has its last words reach the owner
/// first, however slowly the owner reads: here a window of 16 bytes holds the
/// rest of the program's output in its PTY until the owner acknowledges, which
/// it starts doing 2 s after the program was told to detach. spyc writes its
/// terminal's reset before it detaches, so a reset cut short would leave the
/// terminal in spyc's modes.
#[test]
fn a_programs_last_words_reach_a_slow_owner_before_it_is_detached() {
    let program = [env!("CARGO_BIN_EXE_spyc-jar"), "program-events"];
    let mut jar = Jar::start(&["--window", "16"], &program);
    let mut owner = jar.connect(Role::Owner);
    owner.send(&Msg::Replay { from: 0 }).unwrap();
    owner
        .send(&Msg::Input {
            bytes: b"detach\r".to_vec(),
        })
        .unwrap();
    std::thread::sleep(Duration::from_secs(2));
    let mut seen = Seen::default();
    let mut patience = Patience::new("the owner to be detached");
    loop {
        patience.tick(String::new);
        match owner.recv(Duration::from_millis(200)) {
            Ok(Some(m)) => {
                seen.take(m);
                if let Some(next) = seen.next_offset {
                    let _ = owner.send(&Msg::Ack { offset: next });
                }
            }
            Ok(None) => {}
            Err(_) => break,
        }
    }
    assert!(
        seen.contains("program: bye"),
        "its last words reached the owner: {:?}",
        String::from_utf8_lossy(&seen.text)
    );
}

/// A lookup is answered once and closed.
#[test]
fn a_lookup_is_answered_once_and_closed() {
    // At once, not when its idle limit would close it: with that limit an
    // hour (a debug build's `SPYC_JAR_STRETCH`), a lookup that ends inside
    // the wait below ended for having its answer.
    let stretch: &std::path::Path = "lookup".as_ref();
    let jar = Jar::start_env(&[("SPYC_JAR_STRETCH", stretch)], &[], &["/bin/cat"]);
    let mut lookup = try_connect(&jar, Role::Lookup, b"").unwrap();
    lookup.send(&Msg::Describe).unwrap();
    assert!(matches!(
        next_msg(&mut lookup).unwrap(),
        Some(Msg::Description { .. })
    ));
    let after = next_msg(&mut lookup);
    assert!(
        after.is_err(),
        "the jar kept the lookup open after its answer: {after:?}"
    );
    // One that asks nothing is closed too, when its idle limit is up (an
    // `Ok(None)` is the wait running out first): a jar with its own limit.
    let plain = Jar::start(&[], &["/bin/cat"]);
    let mut idle = try_connect(&plain, Role::Lookup, b"").unwrap();
    let idled = idle.recv(Duration::from_secs(8));
    assert!(idled.is_err(), "the jar kept an idle lookup: {idled:?}");
}

/// A jar refuses what its own upgrade would reject, so it can still be upgraded
/// after.
#[test]
fn a_snapshot_past_the_head_is_refused_and_the_jar_still_upgrades() {
    use spyc_jar::proto::reason;
    let mut jar = Jar::start(&[], &["/bin/cat"]);
    let mut owner = jar.connect(Role::Owner);
    owner.send(&Msg::Replay { from: 0 }).unwrap();
    owner
        .send(&Msg::StoreSnapshot(Snapshot {
            format: SNAPSHOT_VT,
            offset: 1 << 40,
            rows: 24,
            cols: 80,
            blob: b"x".to_vec(),
        }))
        .unwrap();
    let m = recv_matching(&mut owner, |m| matches!(m, Msg::Refused { .. }));
    assert!(
        matches!(
            m,
            Msg::Refused {
                reason: reason::INVALID,
                ..
            }
        ),
        "{m:?}"
    );
    let next = next_binary(jar.dir.path());
    owner
        .send(&Msg::Upgrade {
            binary: next.display().to_string(),
        })
        .unwrap();
    let m = upgrade_answer_pinging(&mut owner, |m| {
        matches!(m, Msg::Upgraded { .. } | Msg::Refused { .. })
    });
    assert!(matches!(m, Msg::Upgraded { .. }), "{m:?}");
}

/// Once the program's exit is recorded and it left nothing on its terminal, a
/// signal reaches no one.
#[test]
fn a_signal_after_the_exit_is_refused() {
    use spyc_jar::proto::reason;
    let mut jar = Jar::start(&[], &sh("exit 3"));
    let mut owner = jar.connect(Role::Owner);
    owner.send(&Msg::Replay { from: 0 }).unwrap();
    recv_matching(&mut owner, |m| matches!(m, Msg::Exited { .. }));
    owner.send(&Msg::Signal { signal: 3 }).unwrap();
    let m = recv_matching(&mut owner, |m| matches!(m, Msg::Refused { .. }));
    assert!(
        matches!(
            m,
            Msg::Refused {
                reason: reason::PROGRAM_EXITED,
                ..
            }
        ),
        "{m:?}"
    );
}

/// An `exec` that fails after the new binary accepted the handover leaves a jar
/// that a later refusing validator can't kill.
#[test]
fn a_failed_exec_leaves_a_jar_that_survives_the_next_refusal() {
    // An owner deadline past any stall of this process under load: a lease
    // lost to one ends the owner's connection, which isn't what's tested
    // (#1367).
    let mut jar = Jar::start(&["--deadline-ms", "60000"], &counter());
    let mut owner = jar.connect(Role::Owner);
    owner.send(&Msg::Replay { from: 0 }).unwrap();
    // A new binary that loses its execute bit while it holds the sockets, as
    // a package manager replacing it mid-upgrade might.
    let flaky = jar.dir.path().join("jar-flaky");
    write_program(
        &flaky,
        format!(
            "#!/bin/sh\ncase \"$1\" in hold-handover) chmod -x \"$0\";; esac\nexec {} \"$@\"\n",
            env!("CARGO_BIN_EXE_spyc-jar")
        ),
    )
    .unwrap();
    owner
        .send(&Msg::Upgrade {
            binary: flaky.display().to_string(),
        })
        .unwrap();
    let m = upgrade_answer_pinging(&mut owner, |m| {
        matches!(m, Msg::Refused { .. } | Msg::Upgraded { .. })
    });
    assert!(
        matches!(
            m,
            Msg::Refused {
                reason: spyc_jar::proto::reason::UPGRADE_FAILED,
                ..
            }
        ),
        "{m:?}"
    );
    // The refusal must be the new binary's own: one that ran, and said no.
    let refused = jar.dir.path().join("refused");
    let refusing = refusing_jar(jar.dir.path(), &refused);
    owner
        .send(&Msg::Upgrade {
            binary: refusing.display().to_string(),
        })
        .unwrap();
    let m = upgrade_answer_pinging(&mut owner, |m| matches!(m, Msg::Refused { .. }));
    assert!(
        refused.exists(),
        "the refusing binary never ran: the refusal wasn't its own"
    );
    assert!(
        matches!(
            m,
            Msg::Refused {
                reason: spyc_jar::proto::reason::UPGRADE_REJECTED,
                ..
            }
        ),
        "{m:?}"
    );
    std::thread::sleep(Duration::from_millis(300));
    assert!(jar.process.try_wait().unwrap().is_none(), "the jar lives");
    owner.send(&Msg::Ping { n: 5 }).unwrap();
    recv_matching(&mut owner, |m| matches!(m, Msg::Pong { n: 5 }));
}

#[path = "jar_process/upgrade.rs"]
mod upgrade;

#[path = "jar_process/raw.rs"]
mod raw;

#[path = "jar_process/contain.rs"]
mod contain;

#[path = "jar_process/timers.rs"]
mod timers;

#[path = "jar_process/fixed_waits.rs"]
mod fixed_waits;

#[path = "jar_process/ownership.rs"]
mod ownership;

#[path = "jar_process/lock.rs"]
mod lock;

#[path = "jar_process/threads.rs"]
mod threads;

#[path = "jar_process/answers.rs"]
mod answers;

#[path = "jar_process/sigpipe.rs"]
mod sigpipe;

#[path = "jar_process/socket_dir.rs"]
mod socket_dir;

#[path = "jar_process/signals.rs"]
mod signals;

#[path = "jar_process/output.rs"]
mod output;

#[path = "jar_process/describe.rs"]
mod describe;
#[cfg(target_os = "linux")]
#[path = "jar_process/leftover.rs"]
mod leftover;

#[path = "jar_process/clean_slate.rs"]
mod clean_slate;
#[path = "jar_process/cleaner.rs"]
mod cleaner;
#[path = "jar_process/end_gap.rs"]
mod end_gap;
#[cfg(target_os = "linux")]
#[path = "jar_process/idle.rs"]
mod idle;
#[path = "jar_process/last_frames.rs"]
mod last_frames;
#[path = "jar_process/pastes.rs"]
mod pastes;
#[path = "jar_process/paths.rs"]
mod paths;
#[path = "jar_process/program_start.rs"]
mod program_start;
#[path = "jar_process/record.rs"]
mod record;
#[path = "jar_process/release.rs"]
mod release;
#[path = "jar_process/remote.rs"]
mod remote;
#[cfg(target_os = "macos")]
#[path = "jar_process/rewritten.rs"]
mod rewritten;
#[path = "jar_process/room.rs"]
mod room;
#[path = "jar_process/state_end.rs"]
mod state_end;
#[path = "jar_process/stopped.rs"]
mod stopped;
#[path = "jar_process/upgrade_claim.rs"]
mod upgrade_claim;
#[path = "jar_process/upgrade_states.rs"]
mod upgrade_states;

// A jar can't be wedged by a client that stops reading or a program that stops
// reading, nor held by connections without its token, and it keeps what an
// owner yet to come will need.

/// [`try_connect`], giving up after `wait`.
fn connect_within(jar: &Jar, role: Role, token: &[u8], wait: Duration) -> anyhow::Result<Client> {
    Client::connect(&jar.socket, role, wait, token).map(|(c, _)| c)
}

/// Connect as `role` with `token`, the jar's answer (its welcome or its
/// refusal) waited for while its socket is there, through [`Patience`]: a
/// loaded machine can be slow to answer, and silence is neither.
fn answered(jar: &Jar, role: Role, token: &[u8]) -> anyhow::Result<Client> {
    answered_at(&jar.socket, role, token).map(|(c, _)| c)
}

/// [`answered`], at `socket`, with the jar's welcome.
fn answered_at(
    socket: &std::path::Path,
    role: Role,
    token: &[u8],
) -> anyhow::Result<(Client, Msg)> {
    let mut patience = Patience::new("the jar's answer");
    // `WAIT` here is only how often the welcome is asked again.
    Client::connect_while(socket, role, WAIT, token, || {
        !patience.over() && socket.exists()
    })
}

/// What `ps` shows as the command line of process `pid`.
fn command_line(pid: u32) -> String {
    let out = Command::new(crate::fork_lock::tool("ps"))
        .args(["-o", "command=", "-p", &pid.to_string()])
        .fork_output()
        .expect("ps");
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

/// Ask on `client` for an upgrade to a copy of the jar's binary, and return
/// the new build, or how the jar refused: [`upgrade_binary`]. Call it once a
/// test: the copy is running afterwards.
fn upgrade(jar: &Jar, client: &mut Client) -> Result<String, String> {
    upgrade_binary(client, &next_binary(jar.dir.path()))
}

/// [`upgrade`] asked once: a busy answer is the answer, for a test that
/// makes the jar busy on purpose.
fn upgrade_once(jar: &Jar, client: &mut Client) -> Result<String, String> {
    upgrade_asked(client, &next_binary(jar.dir.path())).map_err(|(_, why)| why)
}

/// Ask on `client` for an upgrade to `binary`, and return the new build, or
/// how the jar refused. A busy answer (reason 5) is asked again, each time
/// once the jar has answered: a slow machine's check of the new binary runs
/// past its limit, and the jar says the upgrade can be tried again (#2040).
/// Any other refusal is the answer.
fn upgrade_binary(client: &mut Client, binary: &std::path::Path) -> Result<String, String> {
    let mut patience = Patience::new("an upgrade the jar answers busy");
    loop {
        match upgrade_asked(client, binary) {
            Err((Some(spyc_jar::proto::reason::UPGRADE_BUSY), why)) => patience.tick(|| why),
            answer => return answer.map_err(|(_, why)| why),
        }
    }
}

/// One request on `client` for an upgrade to `binary`: the new build, or the
/// refusal's reason, when it is one, and how the request failed.
fn upgrade_asked(
    client: &mut Client,
    binary: &std::path::Path,
) -> Result<String, (Option<u16>, String)> {
    client
        .send(&Msg::Upgrade {
            binary: binary.display().to_string(),
        })
        .map_err(|e| (None, format!("send: {e}")))?;
    // The jar serves its program while it first validates the new binary,
    // and keeps every deadline meanwhile: an owner waiting for the answer
    // still pings and acknowledges, as spyc does.
    let until = Instant::now() + UPGRADE_AT_MOST;
    let mut n = 0;
    while Instant::now() < until {
        n += 1;
        let _ = client.send(&Msg::Ping { n });
        match client.recv(Duration::from_millis(100)) {
            Ok(Some(Msg::Upgraded { build })) => return Ok(build),
            Ok(Some(Msg::Refused { reason, why })) => {
                return Err((Some(reason), format!("refused ({reason}): {why}")));
            }
            Ok(Some(Msg::Output { offset, bytes })) => {
                let _ = client.send(&Msg::Ack {
                    offset: offset + bytes.len() as u64,
                });
            }
            Ok(_) => {}
            Err(e) => return Err((None, format!("connection: {e:#}"))),
        }
    }
    Err((None, "no answer".into()))
}

/// A lookup's `hello` as raw bytes, the frozen fixture: no token.
const LOOKUP_HELLO: [u8; 11] = [0, 0, 0, 7, 1, 0x80, 0, 1, 3, 0, 0];

/// Write `bytes` to `s` a byte at a time, `pace` before each, while it
/// takes them.
fn trickled(s: &UnixStream, bytes: &[u8], pace: Duration) {
    for b in bytes {
        std::thread::sleep(pace);
        if (&*s).write_all(&[*b]).is_err() {
            return;
        }
    }
}

/// A connection that has said `hello` as a lookup and been welcomed, and
/// that the test drives byte by byte from here.
fn raw_lookup(socket: &std::path::Path) -> UnixStream {
    let mut connected = None;
    eventually("the jar's socket", || {
        connected = UnixStream::connect(socket).ok();
        connected.is_some()
    });
    let mut s = connected.expect("connected");
    s.write_all(&LOOKUP_HELLO).expect("hello");
    s.set_read_timeout(Some(SETTLE_GUARD)).expect("timeout");
    let welcome = spyc_jar::proto::read_msg(&mut s);
    assert!(
        matches!(welcome, Ok(Some(Msg::Welcome { .. }))),
        "a lookup is welcomed: {welcome:?}"
    );
    s
}

/// A lookup's `describe`, or why there was none, however the jar fails to
/// answer: its answer waited for through [`Patience`].
fn describe_within(socket: &std::path::Path) -> Result<Vec<(String, String)>, String> {
    let socket = socket.to_path_buf();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(spyc_jar::client::describe(&socket).map_err(|e| format!("{e:#}")));
    });
    received(&rx, "the jar's answer to a describe")
}

/// A whole frame of kind 250, which no version knows, with a byte of
/// payload: critical (`proto::CRITICAL`), or ancillary.
fn unknown_frame(critical: bool) -> Vec<u8> {
    let flags = if critical {
        spyc_jar::proto::CRITICAL
    } else {
        0
    };
    vec![0, 0, 0, 3, 250, flags, 0]
}

/// Whether the jar has shut `s`, the test's end of one of its connections,
/// whatever of the jar's `s` still holds unread: told by the socket's state,
/// looked at once, never by a read. Linux says so once the jar has shut both
/// directions, macOS once its reads have ended; an error on it is an end too.
fn shut_by_the_jar(s: &UnixStream) -> bool {
    use rustix::event::{PollFd, PollFlags, Timespec, poll};
    let mut fds = [PollFd::new(s, PollFlags::IN)];
    let now = Timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    matches!(poll(&mut fds, Some(&now)), Ok(n) if n > 0)
        && fds[0].revents().intersects(PollFlags::HUP | PollFlags::ERR)
}

/// Whether `client`'s jar answers its ping `n`: false once the jar has ended
/// its connection.
fn answers_ping(client: &mut Client, n: u64) -> bool {
    if client.send(&Msg::Ping { n }).is_err() {
        return false;
    }
    loop {
        match next_msg(client) {
            Ok(Some(Msg::Pong { n: got })) if got == n => return true,
            Ok(_) => {}
            Err(_) => return false,
        }
    }
}

/// What a lookup on `socket`'s jar is sent once its 5 s have run out while
/// the jar worked on its answer: the jar, its question read, is held at
/// `pause`'s point `at` until it has closed, unasked, a lookup it welcomed
/// later, then let go, and the lookup reads to the end of its connection.
fn sent_a_lookup_out_of_time(
    socket: &std::path::Path,
    pause: &pause_points::Pause,
    at: &str,
) -> Vec<u8> {
    let asker = raw_lookup(socket);
    (&asker)
        .write_all(&spyc_jar::proto::encode(&Msg::Ping { n: 1 }))
        .expect("the question");
    let held = pause.reached(at);
    let control = raw_lookup(socket);
    let closed = (&control).read(&mut [0u8; 1]);
    assert!(
        matches!(closed, Ok(0)),
        "premise: the jar closes the later lookup unasked: {closed:?}"
    );
    drop(held);
    let mut sent = Vec::new();
    let _ = (&asker).read_to_end(&mut sent);
    sent
}

/// Whether a lookup on `socket`'s jar that sends critical frames of a kind the
/// jar doesn't know, late in its 5 s, and never reads the `unsupported`
/// answers, is still open when the jar closes, unasked, a lookup it welcomed 2
/// s after it. That the flooder's 5 s have passed is the fact the later
/// lookup's end reports. A jar that gives each answer a whole write timeout of
/// its own keeps the flooder open up to that timeout past its deadline: past
/// the later lookup's end, though the flooder's deadline came first (#1789).
fn a_lookup_that_wont_read_outlives_a_later_one(socket: &std::path::Path) -> bool {
    let flooder = raw_lookup(socket);
    // The two lookups' 5 s end 2 s apart, the flooder's first.
    std::thread::sleep(Duration::from_secs(2));
    let control = raw_lookup(socket);
    // After the later lookup's welcome, so an answer's write that blocks with
    // 5 s of its own would end past the later lookup's 5 s, and well inside
    // the flooder's: more answers than the socket holds.
    std::thread::sleep(Duration::from_millis(1500));
    let flood: Vec<u8> = (0..5000).flat_map(|_| unknown_frame(true)).collect();
    std::thread::scope(|s| {
        // The jar reads the flood only as fast as its answers are taken, so
        // it is written from a thread of its own, which ends as the flooder
        // is shut.
        s.spawn(|| {
            let _ = (&flooder).write_all(&flood);
        });
        let closed = (&control).read(&mut [0u8; 1]);
        assert!(
            matches!(closed, Ok(0)),
            "premise: the jar closes the later lookup unasked: {closed:?}"
        );
        let open = !shut_by_the_jar(&flooder);
        let _ = flooder.shutdown(std::net::Shutdown::Both);
        open
    })
}

/// Whether process `pid` runs: a zombie doesn't.
fn running(pid: u32) -> bool {
    crate::running::runs(pid)
}

/// The CPU time process `pid` has used, as `ps` reports it on macOS
/// (`M:SS.ss`) and Linux (`[DD-]HH:MM:SS`).
fn cpu_seconds(pid: u32) -> f64 {
    let out = Command::new(crate::fork_lock::tool("ps"))
        .args(["-o", "time=", "-p", &pid.to_string()])
        .fork_output()
        .expect("ps");
    let text = String::from_utf8_lossy(&out.stdout);
    let clock = text.trim().rsplit('-').next().unwrap_or_default();
    clock.split(':').fold(0.0, |total, part| {
        f64::mul_add(total, 60.0, part.parse::<f64>().unwrap_or(0.0))
    })
}

/// An owner gone silent while its program prints loses the lease at its
/// deadline, though the jar's writes to it are stuck.
#[test]
fn a_silent_owner_loses_the_lease_while_its_program_prints() {
    let mut jar = Jar::start(
        &["--deadline-ms", "500"],
        &["yes", "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"],
    );
    let silent = jar.connect(Role::Owner);
    silent.send(&Msg::Replay { from: 0 }).expect("replay");
    // From here it never reads, acknowledges or pings: a stopped spyc.
    let mut next = None;
    eventually("a new owner's welcome", || {
        next = connect_within(&jar, Role::Owner, TOKEN, Duration::from_millis(500)).ok();
        next.is_some()
    });
    // The lease has passed, and the silent owner's stuck writes don't wedge
    // the jar: it can still be upgraded. Asked by a reader, which no 500 ms
    // deadline binds, so a loaded machine's pause between pings can't end
    // the asker's connection.
    next.expect("welcomed").drop_connection();
    let mut asker = jar.connect(Role::Reader);
    let answer = upgrade(&jar, &mut asker);
    assert!(
        answer.as_ref().is_ok_and(|b| b.starts_with("jar-next")),
        "the jar can still be upgraded: {answer:?}"
    );
    drop(silent);
}

/// A connection without the token can't hold off an upgrade by sending a frame
/// a byte at a time.
#[test]
fn a_lookup_trickling_a_frame_does_not_block_an_upgrade() {
    let mut jar = Jar::start(&[], &["/bin/cat"]);
    let mut owner = jar.connect(Role::Owner);
    owner.send(&Msg::Replay { from: 0 }).expect("replay");
    let raw = raw_lookup(&jar.socket);
    // The header of a 4,000-byte ping, then a byte at a time.
    (&raw).write_all(&[0, 0, 0x0f, 0xa0, 9]).expect("header");
    let stop = Arc::new(AtomicBool::new(false));
    let trickle = {
        let stop = Arc::clone(&stop);
        let raw = raw.try_clone().expect("clone");
        std::thread::spawn(move || {
            while !stop.load(Ordering::SeqCst) && (&raw).write_all(&[0]).is_ok() {
                std::thread::sleep(Duration::from_millis(200));
            }
        })
    };
    let answer = upgrade(&jar, &mut owner);
    stop.store(true, Ordering::SeqCst);
    let _ = trickle.join();
    assert!(
        answer.as_ref().is_ok_and(|b| b.starts_with("jar-next")),
        "the upgrade goes ahead: {answer:?}"
    );
}

/// A frame that has begun arrives whole by its deadline, however its bytes
/// trickle, or the jar closes the connection.
#[test]
fn a_frame_that_trickles_is_cut_off() {
    let jar = Jar::start(&[], &["/bin/cat"]);
    let raw = raw_lookup(&jar.socket);
    (&raw).write_all(&[0, 0, 0x0f, 0xa0, 9]).expect("header");
    let stop = Arc::new(AtomicBool::new(false));
    let trickle = {
        let stop = Arc::clone(&stop);
        let raw = raw.try_clone().expect("clone");
        std::thread::spawn(move || {
            while !stop.load(Ordering::SeqCst) && (&raw).write_all(&[0]).is_ok() {
                std::thread::sleep(Duration::from_millis(200));
            }
        })
    };
    let mut rest = Vec::new();
    let read = (&raw).read_to_end(&mut rest);
    stop.store(true, Ordering::SeqCst);
    let _ = trickle.join();
    assert!(read.is_ok(), "the jar closed it: {read:?}");
}

/// Idle connections without the token, more than a handover carries, neither
/// hold off an upgrade nor cross it.
#[test]
fn idle_lookups_neither_block_nor_cross_an_upgrade() {
    let mut jar = Jar::start(&[], &["/bin/cat"]);
    let mut owner = jar.connect(Role::Owner);
    owner.send(&Msg::Replay { from: 0 }).expect("replay");
    let lookups: Vec<UnixStream> = (0..201).map(|_| raw_lookup(&jar.socket)).collect();
    let answer = upgrade(&jar, &mut owner);
    assert!(
        answer.as_ref().is_ok_and(|b| b.starts_with("jar-next")),
        "the upgrade goes ahead: {answer:?}"
    );
    // A connection that crossed is told `upgraded`; a lookup reads to its end
    // and is told nothing.
    for (i, mut s) in lookups.into_iter().enumerate() {
        let mut rest = Vec::new();
        let read = s.read_to_end(&mut rest);
        assert!(read.is_ok(), "lookup {i} is closed: {read:?}");
        let mut frames = rest.as_slice();
        while let Ok(Some(m)) = spyc_jar::proto::read_msg(&mut frames) {
            assert!(!matches!(m, Msg::Upgraded { .. }), "lookup {i} crossed");
        }
    }
    let described = describe_within(&jar.socket);
    assert!(
        described.is_ok(),
        "the new image answers a lookup: {described:?}"
    );
}

/// Connections without the token can't take every descriptor the jar may open.
/// A token holder is still welcomed, the upgrade goes ahead, and the jar
/// doesn't spin.
#[test]
fn tokenless_connections_cannot_exhaust_the_jars_descriptors() {
    let mut jar = Jar::start_limited(Some(64), &[], &["/bin/cat"]);
    let mut owner = jar.connect(Role::Owner);
    owner.send(&Msg::Replay { from: 0 }).expect("replay");
    let mut held = Vec::new();
    for _ in 0..60 {
        let Ok(mut s) = UnixStream::connect(&jar.socket) else {
            break;
        };
        let _ = s.write_all(&LOOKUP_HELLO);
        held.push(s);
    }
    let reader = answered(&jar, Role::Reader, TOKEN);
    assert!(
        reader.is_ok(),
        "a token holder is welcomed: {:?}",
        reader.err()
    );
    let pid = jar.process.id();
    let before = cpu_seconds(pid);
    std::thread::sleep(Duration::from_secs(3));
    let spent = cpu_seconds(pid) - before;
    assert!(spent < 1.0, "the jar spent {spent:.2} s of CPU in 3 s");
    let answer = upgrade(&jar, &mut owner);
    assert!(
        answer.as_ref().is_ok_and(|b| b.starts_with("jar-next")),
        "the upgrade goes ahead: {answer:?}"
    );
    drop(held);
}

/// A large paste into a program that reads nothing doesn't stop the jar hearing
/// its owner. A ping is answered; once the owner has gone, its paste goes with
/// it, so the next owner can upgrade the jar and end the program.
#[test]
fn a_paste_the_program_never_reads_does_not_block_its_owner() {
    let mut jar = Jar::start(&[], &sh("stty raw -echo; echo READY; exec sleep 1000"));
    let mut owner = jar.connect(Role::Owner);
    owner.send(&Msg::Replay { from: 0 }).expect("replay");
    read_until(&mut owner, true, |s| s.contains("READY"));
    owner
        .send(&Msg::Input {
            bytes: vec![b'x'; 1 << 20],
        })
        .expect("paste");
    owner.send(&Msg::Ping { n: 42 }).expect("ping");
    recv_matching(&mut owner, |m| matches!(m, Msg::Pong { n: 42 }));
    drop(owner);
    let mut next = None;
    eventually("the owner's lease freed", || {
        next = connect_within(&jar, Role::Owner, TOKEN, Duration::from_millis(500)).ok();
        next.is_some()
    });
    let mut next = next.expect("welcomed");
    let answer = upgrade(&jar, &mut next);
    assert!(
        answer.as_ref().is_ok_and(|b| b.starts_with("jar-next")),
        "the upgrade goes ahead: {answer:?}"
    );
    next.send(&Msg::Replay { from: 0 }).expect("replay");
    next.send(&Msg::Signal {
        signal: spyc_jar::proto::JarSignal::Kill as i32,
    })
    .expect("kill");
    let exit = recv_matching(&mut next, |m| matches!(m, Msg::Exited { .. }));
    assert!(
        matches!(exit, Msg::Exited { signaled: true, .. }),
        "the program was killed: {exit:?}"
    );
}

/// A window the ring can't hold, plus one read, is refused at the start; a live
/// owner's bytes are never dropped from under it.
#[test]
fn a_window_must_fit_inside_the_ring() {
    let dir = socket_dir();
    let mut refused = test_jars::tie(&mut Command::new(env!("CARGO_BIN_EXE_spyc-jar")))
        .args(["--wire", "1", "--ring", "65536"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .fork_spawn()
        .expect("spawn the jar");
    // A jar that refuses its options may have gone before its token arrives.
    let _ = refused
        .stdin
        .take()
        .expect("stdin")
        .write_all(&start(&dir.path().join("j.sock"), None, &["/bin/cat"]).encode());
    let mut patience = Patience::new("the jar to refuse its options");
    let mut status = None;
    while status.is_none() && !patience.over() {
        status = refused.try_wait().expect("try_wait");
        std::thread::sleep(Duration::from_millis(20));
    }
    // A jar that started after all is ended here, not left behind.
    let _ = refused.kill();
    let _ = refused.wait();
    assert!(
        status.is_some_and(|s| !s.success()),
        "a 1 MiB window in a 64 KiB ring is refused: {status:?}"
    );

    let mut jar = Jar::start(
        &["--ring", "65536", "--window", "32768"],
        &sh("read go; head -c 1000000 /dev/zero | tr '\\000' a; echo; echo END"),
    );
    let mut owner = jar.connect(Role::Owner);
    owner.send(&Msg::Replay { from: 0 }).expect("replay");
    // The program prints once its owner is there: with none, the jar drops
    // the oldest bytes by design.
    owner
        .send(&Msg::Input {
            bytes: b"go\n".to_vec(),
        })
        .expect("go");
    // A live owner, slow to read: every byte arrives, contiguous.
    let mut seen = Seen::default();
    let mut patience = Patience::new("more of the program's output");
    while !seen.contains("END") {
        patience.tick(|| format!("nothing new; saw {} bytes", seen.text.len()));
        if let Some(m) = owner.recv(Duration::from_millis(200)).expect("recv") {
            patience.heard();
            seen.take(m);
            std::thread::sleep(Duration::from_millis(5));
            if let Some(next) = seen.next_offset {
                owner.send(&Msg::Ack { offset: next }).expect("ack");
            }
        }
    }
    assert_eq!(seen.first_offset, Some(0));
    assert!(
        seen.frames.iter().all(|f| !matches!(f, Msg::Gap { .. })),
        "{:?}",
        seen.frames
    );
}

/// A program that ends while nobody is there keeps its exit for the hold,
/// counted from the exit, not from when its owner left.
#[test]
fn an_exit_with_nobody_there_is_kept_from_the_exit() {
    let mut jar = Jar::start(
        &["--linger-ms", "2000"],
        &sh("sleep 3; echo RESULT=42; exit 7"),
    );
    let owner = jar.connect(Role::Owner);
    owner.send(&Msg::Replay { from: 0 }).expect("replay");
    // spyc crashes; the program ends three seconds later.
    drop(owner);
    let mut ended = false;
    eventually("the exit, or the jar's end", || {
        ended = jar.process.try_wait().ok().flatten().is_some();
        ended || spyc_jar::client::describe(&jar.socket).is_ok_and(|f| field(&f, "exit") == "7")
    });
    assert!(!ended, "the jar ended as its program did");
    let mut back = answered(&jar, Role::Owner, TOKEN).expect("a new owner");
    back.send(&Msg::Replay { from: 0 }).expect("replay");
    let seen = read_until(&mut back, true, |s| {
        s.frames.iter().any(|f| matches!(f, Msg::Exited { .. }))
    });
    assert!(
        seen.contains("RESULT=42"),
        "the last of the output is there"
    );
    assert!(
        seen.frames
            .iter()
            .any(|f| matches!(f, Msg::Exited { code: 7, .. })),
        "{:?}",
        seen.frames
    );
}

// An exit says which signal ended it, a reader that falls behind is told what
// it missed, input is never written to a file, and a frame too big to send is
// refused before it is sent.

/// A program ended by a signal is reported with that signal as its code, as
/// the frozen `exited` fixture has it.
#[test]
fn a_signalled_exit_reports_its_signal() {
    let mut jar = Jar::start(&[], &sh("kill -TERM $$"));
    let mut owner = jar.connect(Role::Owner);
    owner.send(&Msg::Replay { from: 0 }).expect("replay");
    let exit = recv_matching(&mut owner, |m| matches!(m, Msg::Exited { .. }));
    assert_eq!(
        exit,
        Msg::Exited {
            code: 15,
            signaled: true
        }
    );
    assert_eq!(described(&jar, "exit"), "signal 15");
}

/// A reader that falls behind the ring is told which bytes it missed, as a
/// replay from before the ring would be, never handed a jump.
#[test]
fn a_reader_that_falls_behind_is_told_what_it_missed() {
    use spyc_jar::proto::{self, VERSION};
    let mut jar = Jar::start(
        &["--ring", "65536", "--window", "32768"],
        &sh(
            "read go; yes line-aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa | head -c 3000000; echo; echo END",
        ),
    );
    let mut owner = jar.connect(Role::Owner);
    owner.send(&Msg::Replay { from: 0 }).expect("replay");
    // The late reader takes 4 KiB every half second while the owner takes
    // everything: far behind, and never so still that the jar takes it for a
    // reader that has stopped (one that takes nothing for the jar's deadline
    // is closed).
    let mut late = UnixStream::connect(&jar.socket).expect("connect");
    proto::write_msg(
        &mut late,
        &Msg::Hello {
            version: VERSION,
            role: Role::Reader,
            token: TOKEN.to_vec(),
        },
    )
    .expect("hello");
    assert!(
        matches!(proto::read_msg(&mut late), Ok(Some(Msg::Welcome { .. }))),
        "premise: the reader is welcomed"
    );
    proto::write_msg(&mut late, &Msg::Replay { from: 0 }).expect("replay");
    let owner_done = Arc::new(AtomicBool::new(false));
    let trickle = {
        let owner_done = Arc::clone(&owner_done);
        std::thread::spawn(move || {
            let mut taken = Vec::new();
            let mut some = [0u8; 4096];
            while !owner_done.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(500));
                if let Ok(n) = (&late).read(&mut some) {
                    taken.extend_from_slice(&some[..n]);
                }
            }
            (late, taken)
        })
    };
    owner
        .send(&Msg::Input {
            bytes: b"go\n".to_vec(),
        })
        .expect("go");
    read_while_it_comes(&mut owner, true, |s| s.contains("END"));
    owner_done.store(true, Ordering::SeqCst);
    let (late, taken) = trickle.join().expect("the late reader");
    // Now it reads everything left, as frames from what it took so far.
    late.set_read_timeout(Some(SETTLE_GUARD)).expect("timeout");
    let mut frames = std::io::Cursor::new(taken).chain(&late);
    let (mut next, mut gaps, mut tail) = (None::<u64>, 0, Vec::new());
    while !String::from_utf8_lossy(&tail).contains("END") {
        let got = match proto::read_msg(&mut frames) {
            Ok(Some(m)) => Some(m),
            other => panic!("the reader stopped short of the end, at {next:?}: {other:?}"),
        };
        match got {
            Some(Msg::Gap { from, to }) => {
                if let Some(n) = next {
                    assert_eq!(from, n, "a gap from where the reader was");
                }
                next = Some(to);
                gaps += 1;
            }
            Some(Msg::Output { offset, bytes }) => {
                if let Some(n) = next {
                    assert_eq!(offset, n, "output after {gaps} gap(s) jumped");
                }
                next = Some(offset + bytes.len() as u64);
                tail.extend_from_slice(&bytes);
                tail.drain(..tail.len().saturating_sub(64));
            }
            _ => {}
        }
    }
    assert!(
        gaps > 0,
        "a reader 3 MB behind a 64 KiB ring missed nothing?"
    );
}

/// What the owner types never reaches a file, whatever the jar's
/// environment says.
#[test]
fn input_is_never_written_to_a_file() {
    let dir = tempfile::tempdir().expect("tempdir");
    let trace = dir.path().join("trace");
    let mut jar = Jar::start_env(&[("SPYC_JAR_TRACE", &trace)], &[], &["/bin/cat"]);
    let mut owner = jar.connect(Role::Owner);
    owner.send(&Msg::Replay { from: 0 }).expect("replay");
    owner
        .send(&Msg::Input {
            bytes: b"a secret\n".to_vec(),
        })
        .expect("input");
    read_until(&mut owner, true, |s| s.contains("a secret\r\na secret"));
    assert!(
        !trace.exists(),
        "the input was written to {}",
        trace.display()
    );
}

/// A frame over the limit would end the connection that sent it, so a
/// client refuses to send one, and keeps its connection.
#[test]
fn a_frame_over_the_limit_is_refused_before_it_is_sent() {
    let mut jar = Jar::start(&[], &["/bin/cat"]);
    let mut owner = jar.connect(Role::Owner);
    owner.send(&Msg::Replay { from: 0 }).expect("replay");
    let sent = owner.send(&Msg::StoreSnapshot(Snapshot {
        format: SNAPSHOT_VT,
        offset: 0,
        rows: 24,
        cols: 80,
        blob: vec![b's'; spyc_jar::proto::MAX_FRAME],
    }));
    assert!(
        sent.as_ref()
            .is_err_and(|e| e.kind() == std::io::ErrorKind::InvalidInput),
        "{sent:?}"
    );
    owner.send(&Msg::Ping { n: 7 }).expect("ping");
    recv_matching(&mut owner, |m| matches!(m, Msg::Pong { n: 7 }));
}

/// A snapshot is handed back in a frame one byte bigger than the one that
/// stored it, so one that only just fits is refused when it is stored, not
/// stored and then impossible to fetch.
#[test]
fn a_snapshot_too_big_to_hand_back_is_refused() {
    use spyc_jar::proto::{MAX_FRAME, encode};
    let mut jar = Jar::start(&[], &["/bin/cat"]);
    let mut owner = jar.connect(Role::Owner);
    let snapshot = |blob: Vec<u8>| {
        Msg::StoreSnapshot(Snapshot {
            format: SNAPSHOT_VT,
            offset: 0,
            rows: 24,
            cols: 80,
            blob,
        })
    };
    // A frame's length field counts everything after itself.
    let overhead = encode(&snapshot(Vec::new())).len() - 4;
    let biggest = snapshot(vec![b's'; MAX_FRAME - overhead]);
    assert_eq!(encode(&biggest).len() - 4, MAX_FRAME, "it fits a frame");
    owner.send(&biggest).expect("store");
    let answer = recv_matching(&mut owner, |m| matches!(m, Msg::Refused { .. }));
    assert!(
        matches!(
            answer,
            Msg::Refused {
                reason: spyc_jar::proto::reason::INVALID,
                ..
            }
        ),
        "{answer:?}"
    );
    owner.send(&Msg::FetchSnapshot).expect("fetch");
    let fetched = recv_matching(&mut owner, |m| matches!(m, Msg::Snapshot(_)));
    assert_eq!(fetched, Msg::Snapshot(None), "nothing was stored");
}

// The property tests JAR_PROTOCOL.md promises under "Fuzzing": sequences of
// messages, drawn at random, across the roles. Each runs against one jar,
// checking the property after every sequence.
#[path = "jar_process/sequences.rs"]
mod sequences;

#[path = "../src/running.rs"]
mod running;
#[path = "../src/test_jars.rs"]
mod test_jars;
#[path = "../src/test_programs.rs"]
mod test_programs;

#[path = "jar_process/programs.rs"]
mod on_dead_terminals;

#[path = "jar_process/drops.rs"]
mod drops;

#[path = "jar_process/slot.rs"]
mod slot;
