#![cfg(unix)]
// Helpers outside `#[test]` fns, where `clippy.toml`'s test allowance stops.
#![allow(clippy::unwrap_used)]

//! The attach client (`spyc-jar attach`) on a real terminal: what it relays,
//! and what it doesn't. Driven through the binary, on a PTY of the test's own,
//! to a jar running a program that answers each line.

use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use portable_pty::{CommandBuilder, PtySize, native_pty_system};

const WAIT: Duration = Duration::from_secs(30);
const TOKEN: &[u8] = b"attach-test-token-0123456789";

/// A jar running a program that answers each line, ended with the test.
struct Jar {
    dir: tempfile::TempDir,
    socket: PathBuf,
    process: Child,
}

impl Drop for Jar {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

impl Jar {
    fn start() -> Self {
        Self::start_with(&[])
    }

    /// [`Self::start`], with the jar's flags after `--wire 1`.
    fn start_with(flags: &[&str]) -> Self {
        Self::start_running(flags, "while read l; do echo got=$l; done")
    }

    /// A jar with `flags` after `--wire 1`, running `script` in `/bin/sh`.
    fn start_running(flags: &[&str], script: &str) -> Self {
        Self::start_env(flags, script, &[])
    }

    /// [`Self::start_running`], with `env` set for the jar.
    fn start_env(flags: &[&str], script: &str, env: &[(&str, &std::ffi::OsStr)]) -> Self {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::Builder::new()
            .prefix("jt")
            .permissions(std::fs::Permissions::from_mode(0o700))
            .tempdir_in("/tmp")
            .unwrap();
        let socket = dir.path().join("j.sock");
        let mut process = Command::new(env!("CARGO_BIN_EXE_spyc-jar"))
            .envs(env.iter().copied())
            .args(["--wire", "1"])
            .args(flags)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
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
        let until = Instant::now() + WAIT;
        while spyc_jar::client::describe(&socket).is_err() {
            assert!(Instant::now() < until, "the jar never answered");
            std::thread::sleep(Duration::from_millis(20));
        }
        Self {
            dir,
            socket,
            process,
        }
    }

    fn described(&self, key: &str) -> Option<String> {
        spyc_jar::client::describe(&self.socket)
            .ok()?
            .into_iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v)
    }
}

/// Keys typed before the attach client could show the program were typed
/// blind, and would land wherever the program is now: the client drops them,
/// and relays what is typed once it's attached.
#[test]
fn keys_typed_before_the_client_attaches_are_dropped() {
    let jar = Jar::start();
    let token_file = jar.dir.path().join("token");
    std::fs::write(&token_file, TOKEN).unwrap();

    let pair = native_pty_system()
        .openpty(PtySize {
            rows: 24,
            cols: 80,
            pixel_width: 0,
            pixel_height: 0,
        })
        .unwrap();
    let mut keys = pair.master.take_writer().unwrap();
    // In the terminal's input before the client starts.
    keys.write_all(b"early\r").unwrap();
    keys.flush().unwrap();
    let mut cmd = CommandBuilder::new(env!("CARGO_BIN_EXE_spyc-jar"));
    cmd.args(["attach"]);
    cmd.arg(&jar.socket);
    cmd.arg(&token_file);
    let mut client = pair.slave.spawn_command(cmd).unwrap();
    drop(pair.slave);
    let seen = Arc::new(Mutex::new(Vec::new()));
    {
        let seen = Arc::clone(&seen);
        let mut reader = pair.master.try_clone_reader().unwrap();
        std::thread::spawn(move || {
            let _master = pair.master;
            let mut buf = [0u8; 4096];
            while let Ok(n) = reader.read(&mut buf) {
                if n == 0 {
                    break;
                }
                seen.lock().unwrap().extend_from_slice(&buf[..n]);
            }
        });
    }
    let shown = || String::from_utf8_lossy(&seen.lock().unwrap()).into_owned();
    let until = Instant::now() + WAIT;
    while jar.described("owner_pid") != client.process_id().map(|p| p.to_string()) {
        assert!(
            Instant::now() < until,
            "the client never attached: {}",
            shown()
        );
        std::thread::sleep(Duration::from_millis(20));
    }

    // The jar names its owner as the client connects, a moment before the
    // client relays keys: type until the program answers.
    let until = Instant::now() + WAIT;
    while !shown().contains("got=late") {
        assert!(
            Instant::now() < until,
            "keys typed now never arrived: {}",
            shown()
        );
        keys.write_all(b"late\r").unwrap();
        keys.flush().unwrap();
        std::thread::sleep(Duration::from_millis(250));
    }
    assert!(
        !shown().contains("got=early"),
        "keys typed before the client attached reached the program: {}",
        shown()
    );
    let _ = client.kill();
}

/// A jar says why its owner left (`owner_left`), so a client that sees its
/// connection close can ask: one that sent nothing for the jar's deadline
/// went silent, and one that closed its connection closed it. An owner that
/// connects clears it.
#[test]
fn a_jar_says_why_its_owner_left() {
    use spyc_jar::client::Client;
    use spyc_jar::proto::Role;
    let jar = Jar::start_with(&["--deadline-ms", "1000"]);
    let owner_gone = |what: &str| {
        let until = Instant::now() + WAIT;
        loop {
            if let Some(why) = jar.described("owner_left") {
                return why;
            }
            assert!(Instant::now() < until, "{what}: the owner never left");
            std::thread::sleep(Duration::from_millis(20));
        }
    };

    // Connected, then nothing more.
    let (silent, _) = Client::connect(&jar.socket, Role::Owner, WAIT, TOKEN).unwrap();
    assert_eq!(owner_gone("silent"), "silent");
    drop(silent);

    let (closing, _) = Client::connect(&jar.socket, Role::Owner, WAIT, TOKEN).unwrap();
    assert_eq!(
        jar.described("owner_left"),
        None,
        "an owner connected, and the last one's reason stayed"
    );
    closing.drop_connection();
    assert_eq!(owner_gone("closed"), "closed");
}

/// `spyc-jar attach` on a PTY of the test's own, which reads what the client
/// writes to it unless paused, as a terminal that has stopped reading.
struct Attached {
    client: Box<dyn portable_pty::Child + Send + Sync>,
    keys: Box<dyn Write + Send>,
    seen: Arc<Mutex<Vec<u8>>>,
    paused: Arc<std::sync::atomic::AtomicBool>,
}

impl Attached {
    fn start(jar: &Jar) -> Self {
        Self::start_env(jar, &[])
    }

    /// [`Self::start`], with `env` set for the client.
    fn start_env(jar: &Jar, env: &[(&str, &std::ffi::OsStr)]) -> Self {
        let token_file = jar.dir.path().join("token");
        std::fs::write(&token_file, TOKEN).unwrap();
        let pair = native_pty_system()
            .openpty(PtySize {
                rows: 24,
                cols: 80,
                pixel_width: 0,
                pixel_height: 0,
            })
            .unwrap();
        let keys = pair.master.take_writer().unwrap();
        let mut cmd = CommandBuilder::new(env!("CARGO_BIN_EXE_spyc-jar"));
        cmd.args(["attach"]);
        cmd.arg(&jar.socket);
        cmd.arg(&token_file);
        for (k, v) in env {
            cmd.env(k, v);
        }
        let client = pair.slave.spawn_command(cmd).unwrap();
        drop(pair.slave);
        let seen = Arc::new(Mutex::new(Vec::new()));
        let paused = Arc::new(std::sync::atomic::AtomicBool::new(false));
        {
            let (seen, paused) = (Arc::clone(&seen), Arc::clone(&paused));
            let mut reader = pair.master.try_clone_reader().unwrap();
            std::thread::spawn(move || {
                let _master = pair.master;
                let mut buf = [0u8; 16384];
                loop {
                    while paused.load(std::sync::atomic::Ordering::SeqCst) {
                        std::thread::sleep(Duration::from_millis(20));
                    }
                    match reader.read(&mut buf) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => seen.lock().unwrap().extend_from_slice(&buf[..n]),
                    }
                }
            });
        }
        let mut attached = Self {
            client,
            keys,
            seen,
            paused,
        };
        attached.wait_attached(jar);
        attached.type_until_shown("ready");
        attached
    }

    fn pid(&self) -> u32 {
        self.client.process_id().unwrap()
    }

    fn shown(&self) -> String {
        String::from_utf8_lossy(&self.seen.lock().unwrap()).into_owned()
    }

    fn running(&mut self) -> bool {
        self.client.try_wait().unwrap().is_none()
    }

    fn pause(&self, paused: bool) {
        self.paused
            .store(paused, std::sync::atomic::Ordering::SeqCst);
    }

    fn type_keys(&mut self, keys: &[u8]) {
        self.keys.write_all(keys).unwrap();
        self.keys.flush().unwrap();
    }

    /// Type `line` until the program answers it. The jar names its owner as
    /// the client connects, a moment before the client relays keys, and keys
    /// typed before then go nowhere.
    fn type_until_shown(&mut self, line: &str) {
        let answer = format!("got={line}");
        let until = Instant::now() + WAIT;
        while !self.shown().contains(&answer) {
            assert!(
                Instant::now() < until,
                "never shown: {answer}; the terminal showed: {}",
                self.shown()
            );
            self.type_keys(format!("{line}\r").as_bytes());
            std::thread::sleep(Duration::from_millis(250));
        }
    }

    /// Wait for the jar to have this client as its owner.
    fn wait_attached(&self, jar: &Jar) {
        let until = Instant::now() + WAIT;
        while jar.described("owner_pid") != Some(self.pid().to_string()) {
            assert!(
                Instant::now() < until,
                "the client never attached: {}",
                self.shown()
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn wait_shown(&self, needle: &str) {
        let until = Instant::now() + WAIT;
        while !self.shown().contains(needle) {
            let shown = self.shown();
            assert!(
                Instant::now() < until,
                "never shown: {needle}; the terminal showed: {}",
                &shown[shown.len().saturating_sub(2000)..]
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

impl Drop for Attached {
    fn drop(&mut self) {
        let _ = self.client.kill();
    }
}

/// A terminal slow to read what the program prints keeps its session: the
/// client's writes to it wait, and meanwhile the client still answers its
/// jar, so the jar never takes it for gone. A terminal app paused while its
/// computer sleeps reads nothing.
#[test]
fn a_terminal_slow_to_read_keeps_its_session() {
    let jar = Jar::start_running(
        &["--deadline-ms", "4000"],
        "while read l; do if [ \"$l\" = flood ]; then yes | head -c 2000000; fi; echo got=$l; done",
    );
    let mut term = Attached::start(&jar);
    term.pause(true);
    term.type_keys(b"flood\r");
    // Past the jar's deadline, reading none of it.
    std::thread::sleep(Duration::from_secs(6));
    assert_eq!(
        jar.described("owner_left"),
        None,
        "the jar dropped the client of a terminal slow to read"
    );
    term.pause(false);
    term.wait_shown("got=flood");
    term.type_keys(b"after\r");
    term.wait_shown("got=after");
    assert!(term.running(), "the client ended: {}", term.shown());
}

/// A client stopped past the jar's deadline, as a computer's sleep can stop
/// it, is dropped by the jar. Once it runs again it attaches again by
/// itself, and what is typed then reaches the program; what was typed while
/// it was dropped was typed blind, and doesn't.
#[test]
fn a_client_stopped_past_the_deadline_attaches_again() {
    use rustix::process::{Pid, Signal, kill_process};
    let jar = Jar::start_with(&["--deadline-ms", "3000"]);
    let mut term = Attached::start(&jar);
    let pid = Pid::from_raw(i32::try_from(term.pid()).unwrap()).unwrap();
    kill_process(pid, Signal::STOP).unwrap();
    let until = Instant::now() + WAIT;
    while jar.described("owner_left").as_deref() != Some("silent") {
        assert!(
            Instant::now() < until,
            "the jar never dropped the stopped client"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    term.type_keys(b"blind\r");
    kill_process(pid, Signal::CONT).unwrap();
    term.wait_attached(&jar);
    term.type_until_shown("back");
    assert!(term.running(), "the client ended: {}", term.shown());
    assert!(
        !term.shown().contains("got=blind"),
        "keys typed while the client was dropped reached the program: {}",
        term.shown()
    );
}

/// A debug build's pause points (`SPYC_JAR_PAUSE`), each a FIFO the process
/// that reaches it waits on until the test lets it go.
struct Pauses {
    dir: tempfile::TempDir,
}

impl Pauses {
    fn new(names: &[&str]) -> Self {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::Builder::new()
            .prefix("jp")
            .permissions(std::fs::Permissions::from_mode(0o700))
            .tempdir_in("/tmp")
            .unwrap();
        for name in names {
            let made = Command::new("mkfifo")
                .arg(dir.path().join(name))
                .status()
                .unwrap();
            assert!(made.success(), "mkfifo {name}");
        }
        Self { dir }
    }

    /// The environment that has a process stop at `name`.
    fn env<'a>(&'a self, name: &'a str) -> [(&'a str, &'a std::ffi::OsStr); 2] {
        [
            ("SPYC_JAR_PAUSE", std::ffi::OsStr::new(name)),
            ("SPYC_JAR_PAUSE_DIR", self.dir.path().as_os_str()),
        ]
    }

    /// Wait until a process is at `name`; it stays there until the returned
    /// end is dropped.
    fn reached(&self, name: &str) -> std::fs::File {
        let fifo = self.dir.path().join(name);
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(std::fs::OpenOptions::new().write(true).open(fifo));
        });
        rx.recv_timeout(WAIT)
            .unwrap_or_else(|_| panic!("nothing reached its pause at {name}"))
            .unwrap()
    }
}

/// Review finding B11 (issue #1443): a client the jar dropped for silence
/// that comes back while its jar is parked for an upgrade attaches again
/// once the park ends. A parked jar answers no lookup, so the client's first
/// `describe` goes unanswered (its pause `describe-unanswered`); the jar is
/// held parked (`upgrade-parked`) until then, and let go before the client
/// asks again.
#[test]
fn a_client_back_while_its_jar_is_parked_attaches_once_the_park_ends() {
    use rustix::process::{Pid, Signal, kill_process};
    use spyc_jar::client::Client;
    use spyc_jar::proto::{Msg, Role};
    let pauses = Pauses::new(&["upgrade-parked", "describe-unanswered"]);
    let jar = Jar::start_env(
        &["--deadline-ms", "3000"],
        "while read l; do echo got=$l; done",
        &pauses.env("upgrade-parked"),
    );
    let mut term = Attached::start_env(&jar, &pauses.env("describe-unanswered"));
    let pid = Pid::from_raw(i32::try_from(term.pid()).unwrap()).unwrap();
    kill_process(pid, Signal::STOP).unwrap();
    let until = Instant::now() + WAIT;
    while jar.described("owner_left").as_deref() != Some("silent") {
        assert!(
            Instant::now() < until,
            "the jar never dropped the stopped client"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    let (reader, _) = Client::connect(&jar.socket, Role::Reader, WAIT, TOKEN).unwrap();
    reader
        .send(&Msg::Upgrade {
            binary: env!("CARGO_BIN_EXE_spyc-jar").into(),
        })
        .unwrap();
    let parked = pauses.reached("upgrade-parked");
    kill_process(pid, Signal::CONT).unwrap();
    let unanswered = pauses.reached("describe-unanswered");
    drop(parked);
    drop(unanswered);
    let until = Instant::now() + WAIT;
    while jar.described("owner_pid") != Some(term.pid().to_string()) {
        assert!(
            term.running(),
            "the client gave up on its parked jar: {:?}",
            term.shown()
        );
        assert!(
            Instant::now() < until,
            "the client never attached again: {:?}",
            term.shown()
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    term.type_until_shown("back");
    assert!(term.running(), "the client ended: {}", term.shown());
}

/// What a PTY showed, the shell on it (to wait on) and its keys.
type Panicking = (
    Arc<Mutex<Vec<u8>>>,
    Box<dyn portable_pty::Child + Send + Sync>,
    Box<dyn Write + Send>,
);

/// `spyc-jar attach` on a PTY of the test's own, with `SPYC_PANIC_AT=point`
/// (`spyc_jar::panic_at`), run through `sh -c script` with the binary as
/// `$0`, the socket `$1` and the token file `$2`. What the PTY showed, the
/// shell (to wait on) and its keys.
fn attached_panicking(jar: &Jar, point: &str, script: &str) -> Panicking {
    let token_file = jar.dir.path().join("token");
    std::fs::write(&token_file, TOKEN).unwrap();
    let pair = native_pty_system()
        .openpty(PtySize {
            rows: 24,
            cols: 80,
            pixel_width: 0,
            pixel_height: 0,
        })
        .unwrap();
    let keys = pair.master.take_writer().unwrap();
    let mut cmd = CommandBuilder::new("/bin/sh");
    cmd.args(["-c", script, env!("CARGO_BIN_EXE_spyc-jar")]);
    cmd.arg(&jar.socket);
    cmd.arg(&token_file);
    cmd.env("SPYC_PANIC_AT", point);
    let child = pair.slave.spawn_command(cmd).unwrap();
    drop(pair.slave);
    let seen = Arc::new(Mutex::new(Vec::new()));
    {
        let seen = Arc::clone(&seen);
        let mut reader = pair.master.try_clone_reader().unwrap();
        std::thread::spawn(move || {
            let _master = pair.master;
            let mut buf = [0u8; 4096];
            while let Ok(n) = reader.read(&mut buf) {
                if n == 0 {
                    break;
                }
                seen.lock().unwrap().extend_from_slice(&buf[..n]);
            }
        });
    }
    (seen, child, keys)
}

fn wait_for(
    seen: &Arc<Mutex<Vec<u8>>>,
    needle: &str,
    keys: &mut Box<dyn Write + Send>,
    typing: Option<&[u8]>,
) {
    let shown = || String::from_utf8_lossy(&seen.lock().unwrap()).into_owned();
    let until = Instant::now() + WAIT;
    while !shown().contains(needle) {
        assert!(
            Instant::now() < until,
            "never shown: {needle}; the terminal showed: {}",
            shown()
        );
        if let Some(keys_to_type) = typing {
            let _ = keys.write_all(keys_to_type).and_then(|()| keys.flush());
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// The seam (`SPYC_PANIC_AT`, a debug build's) panics the attach client at
/// the point it names: `attach.relay` before it relays anything, and
/// `attach.output` as the program's first output reaches the terminal.
#[test]
fn the_attach_client_panics_where_it_is_asked() {
    let jar = Jar::start();
    let (seen, mut child, mut keys) =
        attached_panicking(&jar, "attach.relay", r#""$0" attach "$1" "$2""#);
    wait_for(&seen, "a panic at attach.relay", &mut keys, None);
    let _ = child.kill();

    let jar = Jar::start();
    let (seen, mut child, mut keys) =
        attached_panicking(&jar, "attach.output", r#""$0" attach "$1" "$2""#);
    wait_for(&seen, "a panic at attach.output", &mut keys, Some(b"x\r"));
    let _ = child.kill();
}

/// G8b: a panic in the attach client, its terminal raw, gives the terminal
/// back as it found it: the shell after it reads lines again.
#[test]
fn a_panicking_attach_client_gives_the_terminal_back() {
    let jar = Jar::start();
    let script = r#""$0" attach "$1" "$2"; printf 'MODE:%s\n' "$(stty -a | tr ' ' '\n' | grep -x -- '-\{0,1\}icanon')""#;
    let (seen, mut child, mut keys) = attached_panicking(&jar, "attach.relay", script);
    wait_for(&seen, "MODE:", &mut keys, None);
    let shown = String::from_utf8_lossy(&seen.lock().unwrap()).into_owned();
    assert!(
        shown.contains("MODE:icanon"),
        "the terminal was left raw: {shown}"
    );
    let _ = child.kill();
}

/// G8c: the attach client's output thread panicking ends the client, saying
/// why, rather than leaving it waiting with nothing on the screen.
#[test]
#[ignore = "red until G8c (#1448), fix/attach-output-dies-1448"]
fn an_attach_client_whose_output_relay_dies_ends_and_says_why() {
    let jar = Jar::start();
    let script = r#""$0" attach "$1" "$2"; echo "CLIENT-ENDED:$?""#;
    let (seen, mut child, mut keys) = attached_panicking(&jar, "attach.output", script);
    wait_for(&seen, "CLIENT-ENDED:", &mut keys, Some(b"x\r"));
    let shown = String::from_utf8_lossy(&seen.lock().unwrap()).into_owned();
    assert!(shown.contains("the output relay stopped"), "{shown}");
    let _ = child.kill();
}
