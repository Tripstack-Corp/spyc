#![cfg(unix)]
// Helpers outside `#[test]` fns, where `.config/clippy.toml`'s test allowance stops.
#![allow(clippy::unwrap_used)]

//! The attach client (`spyc-jar attach`) on a real terminal: what it relays,
//! and what it doesn't. Driven through the binary, on a PTY of the test's own,
//! to a jar running a program that answers each line.

use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use portable_pty::PtySize;
use spyc_jar::pause::Gate;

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
use fork_lock::{Fork, openpty_unforked, pty_command, spawn_on};

const TOKEN: &[u8] = b"attach-test-token-0123456789";

/// Connect to the jar at `socket` as `role`, as long as it takes to reach it
/// and be welcomed: only the hang guard bounds it, never a verdict (#1594).
/// Reaching it and its welcome each get half of `HANG_GUARD`, so the whole
/// wait is the hang guard's. A refusal is the jar's answer, and fails at once.
fn connect_jar(
    socket: &std::path::Path,
    role: spyc_jar::proto::Role,
    token: &[u8],
) -> (spyc_jar::client::Client, spyc_jar::proto::Msg) {
    spyc_jar::patience::install_hang_sampler();
    spyc_jar::client::Client::connect(socket, role, patience::HANG_GUARD / 2, token).unwrap_or_else(
        |e| {
            let refused = e.downcast_ref::<spyc_jar::client::Refusal>().is_some();
            assert!(!refused, "the jar at {} refused: {e:#}", socket.display());
            panic!(
                "no welcome from the jar at {} (a hang guard, not a verdict, bounds reaching it \
             and its welcome at {:?} together): {e:#}",
                socket.display(),
                patience::HANG_GUARD
            )
        },
    )
}

/// A jar running a program that answers each line, ended with the test.
struct Jar {
    dir: tempfile::TempDir,
    socket: PathBuf,
    process: Child,
}

impl Drop for Jar {
    fn drop(&mut self) {
        test_jars::end_jar(&mut self.process, None);
    }
}

impl Jar {
    fn start() -> Self {
        Self::start_with(&[])
    }

    /// [`Self::start`], with the jar's flags after `--wire 1`.
    fn start_with(flags: &[&str]) -> Self {
        Self::start_running(flags, &test_programs::echoes_lines())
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
        let mut process = test_jars::tie(&mut Command::new(env!("CARGO_BIN_EXE_spyc-jar")))
            .envs(env.iter().copied())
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
        let mut patience = patience::Patience::new("the jar to answer");
        while spyc_jar::client::describe(&socket).is_err() {
            patience.tick(|| "the jar never answered".to_string());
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

    let pair = openpty_unforked(PtySize {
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
    let mut cmd = pty_command(env!("CARGO_BIN_EXE_spyc-jar"));
    cmd.args(["attach"]);
    cmd.arg(&jar.socket);
    cmd.arg(&token_file);
    let mut client = spawn_on(&*pair.slave, cmd).unwrap();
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
    let mut patience =
        patience::Patience::new("the wait in keys_typed_before_the_client_attaches_are_dropped");
    while jar.described("owner_pid") != client.process_id().map(|p| p.to_string()) {
        patience.tick(|| format!("the client never attached: {}", shown()));
        std::thread::sleep(Duration::from_millis(20));
    }

    // The jar names its owner as the client connects, a moment before the
    // client relays keys: type until the program answers.
    let mut patience =
        patience::Patience::new("the wait in keys_typed_before_the_client_attaches_are_dropped");
    while !shown().contains("got=late") {
        patience.tick(|| format!("keys typed now never arrived: {}", shown()));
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
    use spyc_jar::proto::Role;
    // The jar says why, then frees the owner's place: it stands between the
    // two until the wait below has seen it there.
    let pauses = Pauses::new(&["owner-read-ended"]);
    let jar = Jar::start_env(
        &["--deadline-ms", "1000"],
        &test_programs::echoes_lines(),
        &pauses.env("owner-read-ended"),
    );
    let place = pauses.dir.path().join("owner-read-ended");
    // Why, once the jar has freed the owner's place too: until then it
    // refuses another owner (#2523).
    let owner_gone = |what: &str| {
        let mut patience = patience::Patience::new("the wait in a_jar_says_why_its_owner_left");
        loop {
            if let Some(why) = jar.described("owner_left") {
                if jar.described("owner").as_deref() != Some("connected") {
                    return why;
                }
                drop(Gate::open_now(&place));
            }
            patience.tick(|| format!("{what}: the owner never left"));
            std::thread::sleep(Duration::from_millis(20));
        }
    };

    // Connected, then nothing more.
    let (silent, _) = connect_jar(&jar.socket, Role::Owner, TOKEN);
    assert_eq!(owner_gone("silent"), "silent");
    drop(silent);

    let (closing, _) = connect_jar(&jar.socket, Role::Owner, TOKEN);
    assert_eq!(
        jar.described("owner_left"),
        None,
        "an owner connected, and the last one's reason stayed"
    );
    closing.drop_connection();
    assert_eq!(owner_gone("closed"), "closed");
}

/// The file a client of the jar at `socket` reads its token from.
fn token_file(socket: &std::path::Path) -> PathBuf {
    socket.with_file_name("token")
}

/// `spyc-jar attach` on a PTY of the test's own, which reads what the client
/// writes to it unless paused, as a terminal that has stopped reading.
struct Attached {
    client: Box<dyn portable_pty::Child + Send + Sync>,
    master: Box<dyn portable_pty::MasterPty + Send>,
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
        let mut attached = Self::owning(jar, env);
        attached.type_until_shown("ready");
        attached
    }

    /// A client the jar has as its owner, whatever its program answers.
    fn owning(jar: &Jar, env: &[(&str, &std::ffi::OsStr)]) -> Self {
        Self::owning_sized(jar, env, (24, 80))
    }

    /// [`Self::owning`], on a terminal that reads as `rows` and `cols`.
    fn owning_sized(jar: &Jar, env: &[(&str, &std::ffi::OsStr)], size: (u16, u16)) -> Self {
        let mut cmd = pty_command(env!("CARGO_BIN_EXE_spyc-jar"));
        cmd.args(["attach"]);
        cmd.arg(&jar.socket);
        cmd.arg(token_file(&jar.socket));
        Self::becoming(jar, cmd, env, size)
    }

    /// A client of `jar`, which `cmd` becomes, on a terminal that reads as
    /// `rows` and `cols`.
    fn becoming(
        jar: &Jar,
        mut cmd: portable_pty::CommandBuilder,
        env: &[(&str, &std::ffi::OsStr)],
        (rows, cols): (u16, u16),
    ) -> Self {
        std::fs::write(token_file(&jar.socket), TOKEN).unwrap();
        for (k, v) in env {
            cmd.env(k, v);
        }
        let pair = openpty_unforked(PtySize {
            rows,
            cols,
            pixel_width: 0,
            pixel_height: 0,
        })
        .unwrap();
        let keys = pair.master.take_writer().unwrap();
        let client = spawn_on(&*pair.slave, cmd).unwrap();
        drop(pair.slave);
        let seen = Arc::new(Mutex::new(Vec::new()));
        let paused = Arc::new(std::sync::atomic::AtomicBool::new(false));
        {
            let (seen, paused) = (Arc::clone(&seen), Arc::clone(&paused));
            let mut reader = pair.master.try_clone_reader().unwrap();
            std::thread::spawn(move || {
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
        let attached = Self {
            client,
            master: pair.master,
            keys,
            seen,
            paused,
        };
        attached.wait_attached(jar);
        attached
    }

    fn pid(&self) -> u32 {
        self.client.process_id().unwrap()
    }

    /// Resize the client's terminal, as a window resized.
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

    fn shown(&self) -> String {
        String::from_utf8_lossy(&self.seen.lock().unwrap()).into_owned()
    }

    fn running(&mut self) -> bool {
        self.client.try_wait().unwrap().is_none()
    }

    /// Detach, by one `^\` typed once the client has read all that was typed
    /// before: it leaves at one it reads alone. Never a second: a client on its
    /// way out has put its terminal back, where `^\` is a `SIGQUIT` that also
    /// throws away what the terminal hasn't read of its last line.
    fn detach(&mut self) {
        use rustix::event::{PollFd, PollFlags, Timespec, poll};
        use std::os::unix::fs::OpenOptionsExt;
        let input = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(rustix::fs::OFlags::NOCTTY.bits().cast_signed())
            .open(self.master.tty_name().unwrap())
            .unwrap();
        let mut patience = patience::Patience::new("the client to read what was typed");
        while poll(
            &mut [PollFd::new(&input, PollFlags::IN)],
            Some(&Timespec::default()),
        )
        .unwrap()
            > 0
        {
            patience.tick(|| self.shown());
            std::thread::sleep(Duration::from_millis(20));
        }
        drop(input);
        self.type_keys(&[0x1c]);
        let mut patience = patience::Patience::new("the client to leave");
        let status = loop {
            if let Some(status) = self.client.try_wait().unwrap() {
                break status;
            }
            patience.tick(|| self.shown());
            std::thread::sleep(Duration::from_millis(20));
        };
        assert!(status.success(), "{status:?}: {}", self.shown());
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
    /// the client connects again, a moment before the client relays keys, and
    /// keys typed before then go nowhere.
    fn type_until_shown(&mut self, line: &str) {
        let answer = format!("got={line}");
        let mut patience = patience::Patience::new(format!("the program to answer {line}"));
        while !self.shown().contains(&answer) {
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

    /// Wait for the jar to have this client as its owner.
    fn wait_attached(&self, jar: &Jar) {
        let mut patience = patience::Patience::new("the client to attach");
        while jar.described("owner_pid") != Some(self.pid().to_string()) {
            patience.tick(|| format!("the client never attached: {}", self.shown()));
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// Wait for the jar to have `rows` and `cols` as its size.
    fn wait_size_heard(&self, jar: &Jar, (rows, cols): (u16, u16)) {
        let want = format!("{rows}x{cols}");
        let mut patience = patience::Patience::new(format!("the jar to hear the window's {want}"));
        while jar.described("size").as_deref() != Some(want.as_str()) {
            patience.tick(|| {
                format!(
                    "the jar still has {:?}; the terminal showed: {}",
                    jar.described("size"),
                    self.shown()
                )
            });
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn wait_shown(&self, needle: &str) {
        let mut patience = patience::Patience::new(format!("{needle} shown"));
        while !self.shown().contains(needle) {
            let shown = self.shown();
            patience.tick(|| {
                format!(
                    "never shown: {needle}; the terminal showed: {}",
                    &shown[shown.len().saturating_sub(2000)..]
                )
            });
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
        &test_programs::echoes_lines_flooding_on_request(),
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

/// #2521: a client that attaches to a jar whose program printed past the
/// jar's window since its last owner is shown what the program prints next.
/// The jar is held between two reads as the client attaches: it has nothing
/// to send the client, which asks only for what comes next, and what it reads
/// next waits on the client.
#[test]
fn a_client_attaching_a_window_behind_is_shown_what_comes_next() {
    const WINDOW: u64 = 8192;
    let pauses = Pauses::new(&[]);
    let jar = Jar::start_env(
        &["--window", &WINDOW.to_string()],
        &test_programs::floods_marked_lines(),
        &pauses.env("output-logged"),
    );
    let printed = || -> u64 {
        let log = jar.described("log").unwrap_or_default();
        let head = log.split(" printed").next().unwrap_or_default();
        head.rsplit(' ').next().unwrap().parse().unwrap_or(0)
    };
    patience::until(
        "the program to print past the window with no owner",
        Duration::from_millis(20),
        || printed() >= 3 * WINDOW,
    );
    pauses.make("output-logged");
    let held = pauses.reached("output-logged");
    let term = Attached::owning(&jar, &[]);
    // Passed freely from here on.
    std::fs::remove_file(pauses.dir.path().join("output-logged")).unwrap();
    drop(held);
    term.wait_shown("SPYC_FLOOD-");
}

/// A paste holding `^\` (`0x1c`) reaches the program whole, its end marker
/// included, and the client stays attached; `^\` read alone still detaches
/// (#1433). A bracketed paste cut at the byte would leave the program in paste
/// mode with half of it.
///
/// The program's terminal is raw before it answers `ready`, so the paste,
/// sent once the answer is shown, never meets a cooked terminal, where `^\`
/// is the quit key and ends the program (#2438).
#[test]
fn a_paste_holding_the_detach_byte_reaches_the_program_whole() {
    let out = tempfile::Builder::new()
        .prefix("jp")
        .tempdir_in("/tmp")
        .unwrap();
    let got = out.path().join("got");
    let jar = Jar::start_running(
        &[],
        &format!(
            "stty -echo; read l; stty raw; echo got=$l; exec cat > '{}'",
            got.display()
        ),
    );
    let mut term = Attached::start(&jar);
    let paste: &[u8] = b"\x1b[200~paste-a\x1cpaste-b\x1b[201~";
    term.type_keys(paste);
    let read = || std::fs::read(&got).unwrap_or_default();
    let has = |bytes: &[u8], needle: &[u8]| bytes.windows(needle.len()).any(|w| w == needle);
    let mut patience = patience::Patience::new(
        "the wait in a_paste_holding_the_detach_byte_reaches_the_program_whole",
    );
    while !has(&read(), b"paste-b\x1b[201~") && term.running() {
        patience.tick(|| "the paste's end never arrived".to_string());
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(
        term.running(),
        "a paste holding the byte detached the client: {}",
        term.shown()
    );
    assert!(
        has(&read(), paste),
        "the program got {:?}",
        String::from_utf8_lossy(&read())
    );
    term.type_keys(b"\x1c");
    let mut patience = patience::Patience::new(
        "the wait in a_paste_holding_the_detach_byte_reaches_the_program_whole",
    );
    while term.running() {
        patience.tick(|| "`^\\` alone never detached".to_string());
        std::thread::sleep(Duration::from_millis(20));
    }
    term.wait_shown("[detached]");
}

/// A jar whose program copies what it reads to `out`, its terminal raw, and a client
/// attached to it whose first read is over.
fn read_as_typed(out: &std::path::Path, env: &[(&str, &std::ffi::OsStr)]) -> (Jar, Attached) {
    let program = format!(
        "stty -echo; read l; stty raw; echo got=$l; exec cat > '{}'",
        out.display()
    );
    let jar = Jar::start_running(&[], &program);
    let mut term = Attached::owning(&jar, env);
    term.type_keys(b"first\r");
    term.wait_shown("got=first");
    (jar, term)
}

/// #2914: a shell may ask the terminal where the cursor is with each prompt, and the
/// answer can be read together with `^\`, or a part of it. The key detaches, and the
/// program gets the answer.
#[test]
fn a_detach_key_read_with_the_terminals_answer_detaches() {
    const CUT: &str = "attach-answer-cut";
    for (before, with) in [
        ("", "\x1b[24;80R\x1c"),
        ("", "\x1c\x1b[24;80R"),
        ("", "\x1b[24;80R\x1c\x1b[?62;22c"),
        ("\x1b[24;", "80R\x1c"),
        ("\x1c\x1b[24;", "80R"),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("out");
        let read = || std::fs::read_to_string(&out).unwrap_or_default();
        let pauses = Pauses::new(&[CUT]);
        let (_jar, mut term) = read_as_typed(&out, &pauses.env(CUT));
        term.type_keys(before.as_bytes());
        // The client waits for the rest, or has sent what there was.
        let waits = before.starts_with('\x1c').then(|| pauses.reached(CUT));
        if waits.is_none() {
            let mut patience = patience::Patience::new("the program to get the answer's start");
            while read() != before {
                patience.tick(read);
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        term.type_keys(with.as_bytes());
        drop(waits);
        let mut patience = patience::Patience::new("the client to leave");
        while term.running() {
            let got = read();
            assert!(
                !got.contains('\x1c'),
                "the key went to the program: {got:?}"
            );
            patience.tick(|| term.shown());
            std::thread::sleep(Duration::from_millis(5));
        }
        term.wait_shown("[detached]");
        let answers = format!("{before}{with}").replace('\x1c', "");
        let mut patience = patience::Patience::new("the program to get the answers");
        while read().len() < answers.len() {
            patience.tick(read);
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(read(), answers);
    }
}

/// `^\` read with a key goes to the program with it, as one in a paste does, whether the
/// terminal answered beside them or not. An `Esc` behind it, which begins as an answer
/// does, is a key when nothing follows.
#[test]
fn a_detach_key_read_with_another_key_goes_to_the_program() {
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("out");
    let read = || std::fs::read_to_string(&out).unwrap_or_default();
    let (_jar, mut term) = read_as_typed(&out, &[]);
    let mut typed = String::new();
    for keys in [
        "k\x1c",
        "\x1ck",
        "k\x1b[24;80R\x1c",
        "\x1c\x1b",
        "\x1b[200~\x1c\x1b[201~",
    ] {
        term.type_keys(keys.as_bytes());
        typed.push_str(keys);
        let mut patience = patience::Patience::new("the program to get the keys");
        while read() != typed {
            assert!(term.running(), "{keys:?} detached: {}", term.shown());
            patience.tick(|| format!("{:?} of {typed:?}", read()));
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    term.detach();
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
    let mut patience =
        patience::Patience::new("the wait in a_client_stopped_past_the_deadline_attaches_again");
    while jar.described("owner_left").as_deref() != Some("silent") {
        patience.tick(|| "the jar never dropped the stopped client".to_string());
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
        let pauses = Self { dir };
        for name in names {
            pauses.make(name);
        }
        pauses
    }

    /// Make the FIFO a process stops at `name` for.
    fn make(&self, name: &str) {
        let made = Command::new(crate::fork_lock::tool("mkfifo"))
            .arg(self.dir.path().join(name))
            .fork_status()
            .unwrap();
        assert!(made.success(), "mkfifo {name}");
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
    fn reached(&self, name: &str) -> Gate {
        self.reached_unless(name, None)
            .expect("a wait no client ends returns only at the pause")
    }

    /// [`Self::reached`], unless the attach client `client` ends first:
    /// `None` then, and the test goes on to what the client showed.
    fn reached_unless_ended(&self, name: &str, client: &Panicking) -> Option<Gate> {
        self.reached_unless(name, Some(client))
    }

    fn reached_unless(&self, name: &str, client: Option<&Panicking>) -> Option<Gate> {
        let fifo = self.dir.path().join(name);
        let (tx, rx) = std::sync::mpsc::channel();
        {
            let fifo = fifo.clone();
            std::thread::spawn(move || {
                let _ = tx.send(Gate::open(&fifo));
            });
        }
        let shown = || client.map(|c| String::from_utf8_lossy(&c.0.lock().unwrap()).into_owned());
        let mut patience =
            patience::Patience::new(format!("a process to reach its pause at {name}"));
        loop {
            match rx.recv_timeout(Duration::from_millis(200)) {
                Ok(opened) => return Some(opened.unwrap()),
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                    let now = shown();
                    if now.as_deref().is_some_and(|s| s.contains("CLIENT-ENDED:")) {
                        // The opener waits for a reader, which this is.
                        let _reader = std::fs::OpenOptions::new()
                            .read(true)
                            .write(true)
                            .open(&fifo)
                            .unwrap();
                        drop(rx.recv());
                        return None;
                    }
                    patience.tick(|| {
                        now.map_or_else(String::new, |s| format!("the client showed {s:?}"))
                    });
                }
                Err(e) => panic!("the pause's opener ended: {e}"),
            }
        }
    }
}

/// The exit's acknowledgement, sent as the attach client ends, reaches the
/// jar: a client that ends with frames still in its outbox waits for them to
/// be written. The outbox's writer is held at its pause `outbox-write` while
/// the program exits. A client that waits for its outbox stops at
/// `outbox-closing`, where the test lets the writer go; one that doesn't
/// ends with the acknowledgement unsent. The jar acts on a connection's
/// frames in order: it stops at `exit-ack-heard` when the acknowledgement
/// comes, and lets its owner go without one when it doesn't.
#[test]
fn the_exit_acknowledged_as_the_attach_client_ends_reaches_the_jar() {
    let pauses = Pauses::new(&["outbox-closing", "exit-ack-heard", "program-ends"]);
    let ends = pauses.dir.path().join("program-ends");
    let jar = Jar::start_env(
        &[],
        &format!("read l; echo got=$l; read x < {}; exit 3", ends.display()),
        &pauses.env("exit-ack-heard"),
    );
    let env = [
        (
            "SPYC_JAR_PAUSE",
            std::ffi::OsStr::new("outbox-write,outbox-closing"),
        ),
        ("SPYC_JAR_PAUSE_DIR", pauses.dir.path().as_os_str()),
    ];
    let mut term = Attached::start_env(&jar, &env);
    let ack_heard = opened_once_reached(pauses.dir.path().join("exit-ack-heard"));
    let closing = opened_once_reached(pauses.dir.path().join("outbox-closing"));
    // From here the writer stops before its next write, and the
    // acknowledgement queues behind it.
    let held = pauses.dir.path().join("outbox-write");
    let made = Command::new(crate::fork_lock::tool("mkfifo"))
        .arg(&held)
        .fork_status()
        .unwrap();
    assert!(made.success(), "mkfifo outbox-write");
    let mut program = std::fs::OpenOptions::new().write(true).open(&ends).unwrap();
    program.write_all(b"end\n").unwrap();
    drop(program);
    let mut patience =
        patience::Patience::new("the attach client to end, or to wait for its outbox as it ends");
    let waited = loop {
        if let Ok(opened) = closing.try_recv() {
            break Some(opened.unwrap());
        }
        if !term.running() {
            break None;
        }
        patience.tick(|| format!("the terminal showed: {}", term.shown()));
        std::thread::sleep(Duration::from_millis(20));
    };
    let waited_for_outbox = waited.is_some();
    if let Some(waits) = waited {
        // Let the held write go, its FIFO's name gone first so no later
        // write stops; then let the close go on.
        let mut go = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&held)
            .unwrap();
        std::fs::remove_file(&held).unwrap();
        go.write_all(b"!").unwrap();
        drop(waits);
    } else {
        let_go_unreached(&pauses.dir.path().join("outbox-closing"));
    }
    let mut patience = patience::Patience::new(
        "the jar to hear the exit acknowledged, or to let its owner go without it",
    );
    let heard = loop {
        if let Ok(opened) = ack_heard.try_recv() {
            break Some(opened.unwrap());
        }
        if jar
            .described("owner")
            .is_some_and(|o| o.starts_with("none"))
        {
            break None;
        }
        patience.tick(|| format!("the terminal showed: {}", term.shown()));
        std::thread::sleep(Duration::from_millis(20));
    };
    if heard.is_none() {
        let_go_unreached(&pauses.dir.path().join("exit-ack-heard"));
    }
    assert!(
        heard.is_some(),
        "the jar never heard the exit acknowledged by the attach client as it ended: it let its \
         owner go without it; the client waited for its outbox: {waited_for_outbox}; its \
         terminal showed: {:?}",
        term.shown()
    );
}

/// The write end of the pause point FIFO at `fifo`, once a process stops
/// there: its stop lasts until the end is dropped.
fn opened_once_reached(fifo: PathBuf) -> std::sync::mpsc::Receiver<std::io::Result<Gate>> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(Gate::open(&fifo));
    });
    rx
}

/// Let go an [`opened_once_reached`] whose pause point was never reached:
/// its open waits for a reader, given here without waiting itself.
fn let_go_unreached(fifo: &std::path::Path) {
    use std::os::unix::fs::OpenOptionsExt;
    let _ = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(rustix::fs::OFlags::NONBLOCK.bits().cast_signed())
        .open(fifo);
}

/// #1443: a client the jar dropped for silence that comes back while its jar
/// is parked for an upgrade attaches again once the park ends. A parked jar
/// answers no lookup, so the client's first `describe` goes unanswered (its
/// pause `describe-unanswered`); the jar is held parked (`upgrade-parked`)
/// until then, and let go before the client asks again.
#[test]
fn a_client_back_while_its_jar_is_parked_attaches_once_the_park_ends() {
    use rustix::process::{Pid, Signal, kill_process};
    use spyc_jar::proto::{Msg, Role};
    let pauses = Pauses::new(&["upgrade-parked", "describe-unanswered"]);
    let jar = Jar::start_env(
        &["--deadline-ms", "3000"],
        &test_programs::echoes_lines(),
        &pauses.env("upgrade-parked"),
    );
    let mut term = Attached::start_env(&jar, &pauses.env("describe-unanswered"));
    let pid = Pid::from_raw(i32::try_from(term.pid()).unwrap()).unwrap();
    kill_process(pid, Signal::STOP).unwrap();
    let mut patience = patience::Patience::new(
        "the wait in a_client_back_while_its_jar_is_parked_attaches_once_the_park_ends",
    );
    while jar.described("owner_left").as_deref() != Some("silent") {
        patience.tick(|| "the jar never dropped the stopped client".to_string());
        std::thread::sleep(Duration::from_millis(50));
    }
    let (reader, _) = connect_jar(&jar.socket, Role::Reader, TOKEN);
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
    let mut patience = patience::Patience::new(
        "the wait in a_client_back_while_its_jar_is_parked_attaches_once_the_park_ends",
    );
    while jar.described("owner_pid") != Some(term.pid().to_string()) {
        assert!(
            term.running(),
            "the client gave up on its parked jar: {:?}",
            term.shown()
        );
        patience.tick(|| format!("the client never attached again: {:?}", term.shown()));
        std::thread::sleep(Duration::from_millis(50));
    }
    term.type_until_shown("back");
    assert!(term.running(), "the client ended: {}", term.shown());
}

/// Keys typed once the jar has the client as its owner, and before the client
/// can send them, reach the program, as an `exit` typed at a session taken over
/// in its subshell must.
#[test]
fn keys_typed_as_the_client_takes_its_connection_into_use_reach_the_program() {
    let jar = Jar::start();
    let pauses = Pauses::new(&["attach-linking"]);
    let mut term = Attached::owning(&jar, &pauses.env("attach-linking"));
    let linking = pauses.reached("attach-linking");
    term.type_keys(b"first\r");
    // Time for a client that reads them now to do so.
    std::thread::sleep(Duration::from_millis(500));
    drop(linking);
    term.type_until_shown("later");
    assert!(
        term.shown().contains("got=first"),
        "keys typed as the client attached never reached the program: {}",
        term.shown()
    );
}

/// #2617: `^\` typed right behind other keys as the client connects is read
/// with them. It detaches, and the program gets the keys before it.
#[test]
fn a_detach_typed_behind_other_keys_as_the_client_connects_detaches() {
    let out = tempfile::Builder::new()
        .prefix("jd")
        .tempdir_in("/tmp")
        .unwrap();
    let got = out.path().join("got");
    let program = format!("read l; echo \"$l\" > '{}'; exec cat", got.display());
    let jar = Jar::start_running(&[], &program);
    let pauses = Pauses::new(&["attach-linking"]);
    let mut term = Attached::owning(&jar, &pauses.env("attach-linking"));
    let linking = pauses.reached("attach-linking");
    term.type_keys(b"first\r\x1c");
    // Time for a client that reads them now to do so.
    std::thread::sleep(Duration::from_millis(500));
    drop(linking);
    term.wait_shown("[detached]");
    let read = || std::fs::read_to_string(&got).unwrap_or_default();
    let mut patience = patience::Patience::new("the program to get the keys before it");
    while !read().ends_with('\n') {
        patience.tick(read);
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(read(), "first\n");
}

/// A jar, stopped, that dropped this client for silence before that: the
/// client has asked it why, and got no answer (its pause
/// `describe-unanswered`). With what lets the jar go on.
fn asking_a_stopped_jar() -> (Jar, Attached, impl Fn()) {
    use rustix::process::{Pid, Signal, kill_process};
    let pauses = Pauses::new(&["outbox-closing", "describe-unanswered"]);
    let jar = Jar::start_with(&["--deadline-ms", "3000"]);
    let term = Attached::start_env(&jar, &pauses.env("outbox-closing,describe-unanswered"));
    let of = |pid: u32| Pid::from_raw(i32::try_from(pid).unwrap()).unwrap();
    let (client, stopped) = (of(term.pid()), of(jar.process.id()));
    kill_process(client, Signal::STOP).unwrap();
    let mut patience = patience::Patience::new("the jar to drop the stopped client");
    while jar.described("owner_left").as_deref() != Some("silent") {
        patience.tick(String::new);
        std::thread::sleep(Duration::from_millis(50));
    }
    kill_process(client, Signal::CONT).unwrap();
    let closed = pauses.reached("outbox-closing");
    kill_process(stopped, Signal::STOP).unwrap();
    drop(closed);
    drop(pauses.reached("describe-unanswered"));
    (jar, term, move || {
        kill_process(stopped, Signal::CONT).unwrap();
    })
}

/// #1925: a jar that answers nothing for longer than any park, as on a
/// computer just woken, still runs by its lock, so the client dropped for
/// silence waits for it, and attaches again once it answers.
#[test]
fn a_client_outwaits_a_jar_stopped_for_long() {
    let (jar, mut term, go_on) = asking_a_stopped_jar();
    let mut patience = patience::Patience::new("the client to say that it waits, or to end");
    while term.running() && !term.shown().contains("isn't answering; waiting") {
        patience.tick(|| term.shown());
        std::thread::sleep(Duration::from_millis(100));
    }
    go_on();
    assert!(
        term.running(),
        "the client gave up on a jar that runs: {:?}",
        term.shown()
    );
    term.wait_attached(&jar);
    term.type_until_shown("back");
}

/// #1925: `^\` leaves a client that waits for a jar that answers nothing.
#[test]
fn ctrl_backslash_leaves_the_wait_for_a_stopped_jar() {
    let (_jar, mut term, go_on) = asking_a_stopped_jar();
    term.detach();
    go_on();
    term.wait_shown("[detached]");
}

/// Keys the client read while it was dropped, still to go out as it attaches
/// again, were typed blind too, and never reach the new connection. A debug
/// client holds the terminal's keys until the file `SPYC_ATTACH_HOLD_INPUT` names
/// exists, made here once the jar has the new connection: the moment the race
/// needs, every time (#1459).
#[test]
fn keys_read_as_the_client_attaches_again_never_reach_the_new_connection() {
    use rustix::process::{Pid, Signal, kill_process};
    let jar = Jar::start_with(&["--deadline-ms", "3000"]);
    let go = jar.dir.path().join("go");
    std::fs::write(&go, "").unwrap();
    let mut term = Attached::start_env(&jar, &[("SPYC_ATTACH_HOLD_INPUT", go.as_os_str())]);
    std::fs::remove_file(&go).unwrap();
    let pid = Pid::from_raw(i32::try_from(term.pid()).unwrap()).unwrap();
    kill_process(pid, Signal::STOP).unwrap();
    let mut patience = patience::Patience::new(
        "the wait in keys_read_as_the_client_attaches_again_never_reach_the_new_connection",
    );
    while jar.described("owner_left").as_deref() != Some("silent") {
        patience.tick(|| "the jar never dropped the stopped client".to_string());
        std::thread::sleep(Duration::from_millis(50));
    }
    term.type_keys(b"blind\r");
    kill_process(pid, Signal::CONT).unwrap();
    let connected = |jar: &Jar| {
        jar.described("owner")
            .is_some_and(|o| o.starts_with("connected"))
    };
    while !connected(&jar) {
        patience.tick(|| "the client never attached again".to_string());
        std::thread::sleep(Duration::from_millis(20));
    }
    std::fs::write(&go, "").unwrap();
    term.type_until_shown("back");
    assert!(term.running(), "the client ended: {}", term.shown());
    assert!(
        !term.shown().contains("got=blind"),
        "keys read before the client attached again reached the program: {}",
        term.shown()
    );
}

/// A client that attached again, with keys it had seen waiting dropped as
/// typed blind, still relays: its input never blocks with the connection's
/// lock held, so a resize goes out and a second drop attaches again with
/// nothing typed (#1459). The debug hold keeps the keys seen until the jar
/// has the new connection and its new size, then says it has let them go. The
/// client sees keys, and holds them, before it is dropped: keys typed only
/// while it is stopped race the reconnect, which drops what waits before the
/// client's input can see it, and then nothing is held to let go (#1588).
#[test]
fn a_client_dropped_again_after_dropping_blind_keys_attaches_with_nothing_typed() {
    use rustix::process::{Pid, Signal, kill_process};
    let jar = Jar::start_with(&["--deadline-ms", "3000"]);
    let go = jar.dir.path().join("go");
    let passed = jar.dir.path().join("go-passed");
    std::fs::write(&go, "").unwrap();
    let mut term = Attached::start_env(&jar, &[("SPYC_ATTACH_HOLD_INPUT", go.as_os_str())]);
    std::fs::remove_file(&go).unwrap();
    let pid = Pid::from_raw(i32::try_from(term.pid()).unwrap()).unwrap();
    let connected = |jar: &Jar| {
        jar.described("owner")
            .is_some_and(|o| o.starts_with("connected"))
    };
    let dropped = |jar: &Jar| {
        let mut patience = patience::Patience::new(
            "the wait in a_client_dropped_again_after_dropping_blind_keys_attaches_with_nothing_typed",
        );
        while connected(jar) || jar.described("owner_left").as_deref() != Some("silent") {
            patience.tick(|| "the jar never dropped the stopped client".to_string());
            std::thread::sleep(Duration::from_millis(50));
        }
    };
    let held = jar.dir.path().join("go-held");
    let _ = std::fs::remove_file(&held);
    term.type_keys(b"seen\r");
    let mut patience = patience::Patience::new("the client to hold the keys it saw");
    while std::fs::symlink_metadata(&held).is_err() {
        patience.tick(String::new);
        std::thread::sleep(Duration::from_millis(20));
    }
    kill_process(pid, Signal::STOP).unwrap();
    dropped(&jar);
    term.type_keys(b"blind\r");
    kill_process(pid, Signal::CONT).unwrap();
    // The new connection set up: it carries the window's new size.
    term.resize(30, 90);
    let mut patience = patience::Patience::new(
        "the wait in a_client_dropped_again_after_dropping_blind_keys_attaches_with_nothing_typed",
    );
    while jar.described("size").as_deref() != Some("30x90") {
        patience.tick(|| {
            format!(
                "the client never attached again with its new size: {:?}",
                jar.described("size")
            )
        });
        std::thread::sleep(Duration::from_millis(20));
    }
    let _ = std::fs::remove_file(&passed);
    std::fs::write(&go, "").unwrap();
    while std::fs::symlink_metadata(&passed).is_err() {
        patience.tick(|| "the client never let its keys go".to_string());
        std::thread::sleep(Duration::from_millis(20));
    }
    // What the client held was typed under the connection it lost: once a
    // line typed now has come back, none of the held ones has.
    term.type_until_shown("after");
    assert!(
        !term.shown().contains("got=seen") && !term.shown().contains("got=blind"),
        "keys held across the drop reached the program: {}",
        term.shown()
    );
    // Dropped again, nothing typed.
    kill_process(pid, Signal::STOP).unwrap();
    dropped(&jar);
    kill_process(pid, Signal::CONT).unwrap();
    let mut patience = patience::Patience::new(
        "the wait in a_client_dropped_again_after_dropping_blind_keys_attaches_with_nothing_typed",
    );
    while !connected(&jar) {
        patience.tick(|| {
            format!(
                "the client never attached again with nothing typed: {}",
                term.shown()
            )
        });
        std::thread::sleep(Duration::from_millis(20));
    }
    term.resize(20, 70);
    while jar.described("size").as_deref() != Some("20x70") {
        patience.tick(|| {
            format!(
                "a resize never reached the jar: {:?}",
                jar.described("size")
            )
        });
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// A client dropped for silence attaches again, its window at `started` as it
/// sends the size, and at `resized` before the relay takes the new connection
/// into use: the jar hears `resized` (#2525). The client looks at its window
/// once in between, with no connection to send on.
fn a_resize_as_the_client_attaches_again_reaches_the_jar(started: (u16, u16), resized: (u16, u16)) {
    use rustix::process::{Pid, Signal, kill_process};
    let pauses = Pauses::new(&[]);
    let jar = Jar::start_with(&["--deadline-ms", "3000"]);
    let points = "attach-starting,attach-linking,attach-size-look,attach-size-looked";
    let term = Attached::start_env(&jar, &pauses.env(points));
    let pid = Pid::from_raw(i32::try_from(term.pid()).unwrap()).unwrap();
    kill_process(pid, Signal::STOP).unwrap();
    let mut patience = patience::Patience::new("the jar to drop the stopped client");
    while jar.described("owner_left").as_deref() != Some("silent") {
        patience.tick(String::new);
        std::thread::sleep(Duration::from_millis(50));
    }
    pauses.make("attach-starting");
    pauses.make("attach-linking");
    kill_process(pid, Signal::CONT).unwrap();
    let starting = pauses.reached("attach-starting");
    term.resize(started.0, started.1);
    drop(starting);
    let linking = pauses.reached("attach-linking");
    term.resize(resized.0, resized.1);
    // A whole look at the window, begun after the resize.
    pauses.make("attach-size-look");
    let look = pauses.reached("attach-size-look");
    pauses.make("attach-size-looked");
    drop(look);
    drop(pauses.reached("attach-size-looked"));
    drop(linking);
    term.wait_size_heard(&jar, resized);
}

#[test]
fn a_window_resized_as_the_client_attaches_again_reaches_the_jar() {
    a_resize_as_the_client_attaches_again_reaches_the_jar((24, 80), (30, 90));
}

/// Back at the size the client had before it was dropped, which the jar has
/// been told it left.
#[test]
fn a_window_resized_back_as_the_client_attaches_again_reaches_the_jar() {
    a_resize_as_the_client_attaches_again_reaches_the_jar((30, 90), (24, 80));
}

/// A jar whose program notes its terminal, and each size it is told of.
struct NotesSizes {
    jar: Jar,
    sizes: PathBuf,
    tty: PathBuf,
}

impl NotesSizes {
    /// Its program, ready to hear of a change, with its files in `dir`.
    fn ready_in(dir: &std::path::Path) -> Self {
        let (sizes, tty) = (dir.join("sizes"), dir.join("tty"));
        let notes = test_programs::notes_each_size_in(&sizes);
        let jar = Jar::start_running(&[], &format!("tty > {}; {notes}", tty.display()));
        // Printed before a client attaches, so it is never shown: the program
        // hears of a change from here on.
        let mut patience = patience::Patience::new("the program to be ready");
        while jar
            .described("log")
            .is_none_or(|log| log.contains(" 0 printed"))
        {
            patience.tick(|| format!("the jar's log: {:?}", jar.described("log")));
            std::thread::sleep(Duration::from_millis(20));
        }
        Self { jar, sizes, tty }
    }

    /// Each size it heard: one heard again is a signal the client took late,
    /// or the second of the two a window that came back is told by.
    fn told(&self) -> Vec<String> {
        let read = std::fs::read_to_string(&self.sizes).unwrap_or_default();
        let mut told: Vec<String> = read.lines().map(String::from).collect();
        told.dedup();
        told
    }

    fn wait_told(&self, want: &[&str]) {
        patience::until_seen(
            "the program to hear of the window",
            Duration::from_millis(20),
            || self.told().len() >= want.len(),
            || format!("it heard {:?}, not {want:?}", self.told()),
        );
        assert_eq!(self.told(), want);
    }

    /// The size in pixels its terminal reads as.
    fn pixels(&self) -> (u16, u16) {
        use std::os::unix::fs::OpenOptionsExt;
        let tty = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(rustix::fs::OFlags::NOCTTY.bits().cast_signed())
            .open(std::fs::read_to_string(&self.tty).unwrap().trim())
            .unwrap();
        let size = rustix::termios::tcgetwinsize(&tty).unwrap();
        (size.ws_xpixel, size.ws_ypixel)
    }
}

/// A window that goes to another size and back between two of the client's
/// looks has lost cells (#1885): the program is told to draw again, though it
/// has the size it had, and never hears the size in between. One that comes
/// back later is told each size. Either way its terminal has no size in
/// pixels, as before: a program that takes a width of 1 for one draws its
/// images by it.
#[test]
fn a_window_back_at_its_size_between_two_looks_is_told_to_the_program() {
    let pauses = Pauses::new(&[]);
    let program = NotesSizes::ready_in(pauses.dir.path());
    let mut term = Attached::owning(&program.jar, &pauses.env("attach-size-look"));
    assert_eq!(program.pixels(), (0, 0), "premise: it starts with none");
    pauses.make("attach-size-look");
    let look = pauses.reached("attach-size-look");
    term.resize(24, 40);
    term.resize(24, 80);
    drop(look);
    program.wait_told(&["24 80"]);
    // Its terminal echoes a key once the jar has acted on all the client sent
    // before it.
    term.type_keys(b"typed-after");
    term.wait_shown("typed-after");
    assert_eq!(program.pixels(), (0, 0), "after it came back");
    term.resize(30, 100);
    program.wait_told(&["24 80", "30 100"]);
    term.resize(24, 80);
    program.wait_told(&["24 80", "30 100", "24 80"]);
    assert_eq!(program.pixels(), (0, 0), "after each new size");
}

/// A window back at its size before a new connection is in use, once its size
/// was sent there, is told of by that connection: a look with none to send on
/// leaves the change for the next.
#[test]
fn a_window_back_at_its_size_before_its_connection_is_in_use_is_told_later() {
    let pauses = Pauses::new(&["attach-linking"]);
    let program = NotesSizes::ready_in(pauses.dir.path());
    let points = "attach-linking,attach-size-look,attach-size-looked";
    let term = Attached::owning(&program.jar, &pauses.env(points));
    let linking = pauses.reached("attach-linking");
    // It takes the change's signal while its next look waits here.
    pauses.make("attach-size-look");
    let look = pauses.reached("attach-size-look");
    term.resize(24, 40);
    term.resize(24, 80);
    pauses.make("attach-size-looked");
    drop(look);
    drop(pauses.reached("attach-size-looked"));
    drop(linking);
    program.wait_told(&["24 80"]);
}

/// Set to a jar's socket, [`becomes_a_client_that_blocks_window_changes`]
/// attaches to that jar.
const BLOCKED: &str = "SPYC_TEST_BLOCKED_CLIENT";

/// Run by [`a_client_started_with_window_changes_blocked_hears_them`]: a
/// process's blocked signals stay blocked in what it becomes.
#[test]
#[ignore = "run by a_client_started_with_window_changes_blocked_hears_them"]
fn becomes_a_client_that_blocks_window_changes() {
    use nix::sys::signal::{SigSet, SigmaskHow, Signal, pthread_sigmask};
    use std::os::unix::process::CommandExt;
    let Some(socket) = std::env::var_os(BLOCKED).map(PathBuf::from) else {
        return;
    };
    let mut change = SigSet::empty();
    change.add(Signal::SIGWINCH);
    pthread_sigmask(SigmaskHow::SIG_BLOCK, Some(&change), None).unwrap();
    let failed = Command::new(env!("CARGO_BIN_EXE_spyc-jar"))
        .arg("attach")
        .arg(&socket)
        .arg(token_file(&socket))
        .exec();
    panic!("no client: {failed}");
}

/// A client whose starter blocked `SIGWINCH`, as some do, hears of a window
/// back at its size all the same.
#[test]
fn a_client_started_with_window_changes_blocked_hears_them() {
    let pauses = Pauses::new(&[]);
    let program = NotesSizes::ready_in(pauses.dir.path());
    let mut cmd = pty_command(std::env::current_exe().unwrap());
    cmd.args([
        "--exact",
        "becomes_a_client_that_blocks_window_changes",
        "--ignored",
        "--nocapture",
    ]);
    cmd.env(BLOCKED, &program.jar.socket);
    let env = pauses.env("attach-size-look");
    let term = Attached::becoming(&program.jar, cmd, &env, (24, 80));
    #[cfg(target_os = "linux")]
    {
        let status = std::fs::read_to_string(format!("/proc/{}/status", term.pid())).unwrap();
        let set = status.lines().find_map(|l| l.strip_prefix("SigBlk:"));
        let set = u64::from_str_radix(set.unwrap().trim(), 16).unwrap();
        let change = nix::sys::signal::Signal::SIGWINCH as i32;
        assert_ne!(set & (1 << (change - 1)), 0, "premise: it blocks");
    }
    pauses.make("attach-size-look");
    let look = pauses.reached("attach-size-look");
    term.resize(24, 40);
    term.resize(24, 80);
    drop(look);
    program.wait_told(&["24 80"]);
}

/// A terminal that has never been given a size (a serial console, a
/// container's before its first resize) reads as 0 there: the jar hears 24
/// rows or 80 columns for that side, and the real size once the terminal has
/// one (#1866).
#[test]
fn an_attach_from_a_terminal_with_no_size_gets_a_usable_one() {
    let jar = Jar::start_running(&[], &test_programs::echoes_lines_and_size());
    let mut term = Attached::owning_sized(&jar, &[], (0, 0));
    term.type_until_shown("size");
    assert!(
        term.shown().contains("size=24 80"),
        "the program's terminal at an attach from one of 0x0: {}",
        term.shown()
    );
    term.resize(30, 100);
    term.wait_size_heard(&jar, (30, 100));
    drop(term);
    for (reads, heard) in [
        ((0, 100), (24, 100)),
        ((40, 0), (40, 80)),
        ((0, 0), (24, 80)),
    ] {
        let mut patience = patience::Patience::new("the last client to leave the jar");
        while !jar
            .described("owner")
            .is_some_and(|o| o.starts_with("none"))
        {
            patience.tick(|| format!("the jar's owner: {:?}", jar.described("owner")));
            std::thread::sleep(Duration::from_millis(20));
        }
        let term = Attached::owning_sized(&jar, &[], reads);
        term.wait_size_heard(&jar, heard);
    }
}

/// Text of `len` bytes in numbered lines, no two alike.
fn numbered(len: usize) -> Vec<u8> {
    (0u32..)
        .flat_map(|n| format!("{n:09}\n").into_bytes())
        .take(len)
        .collect()
}

/// A client that relays keys to a program that reads none until `go` exists,
/// prints `n` bytes then, and copies what it reads to the file returned.
fn typing_at_a_program_that_waits(go: &std::path::Path, n: u64) -> (Jar, Attached, PathBuf) {
    typing_in_a_jar_with(&[], go, n)
}

/// [`typing_at_a_program_that_waits`], in a jar with `flags`.
fn typing_in_a_jar_with(flags: &[&str], go: &std::path::Path, n: u64) -> (Jar, Attached, PathBuf) {
    let out = go.with_file_name("read");
    let jar = Jar::start_running(
        flags,
        &test_programs::waits_then_prints_and_copies_to(go, n, &out),
    );
    let term = Attached::owning(&jar, &[]);
    // A size goes only once keys do.
    term.resize(30, 90);
    term.wait_size_heard(&jar, (30, 90));
    (jar, term, out)
}

/// Type more than the jar holds for its program, all of it sent on: the size
/// goes after what was typed before it, but for what the terminal still held.
fn paste_past_the_inbox(jar: &Jar, term: &mut Attached) -> Vec<u8> {
    let typed = numbered(spyc_jar::limits::INBOX_CAP + (1 << 20));
    term.type_keys(&typed);
    term.resize(31, 91);
    term.wait_size_heard(jar, (31, 91));
    typed
}

/// #2118: a paste past what the jar holds, typed while the program reads
/// nothing, reaches it whole once it reads, and what is typed after it comes
/// after it: never a paste with a hole in it.
#[test]
fn a_paste_past_the_jars_inbox_reaches_the_program_whole() {
    let dir = tempfile::tempdir().unwrap();
    let go = dir.path().join("go");
    let (jar, mut term, out) = typing_at_a_program_that_waits(&go, 0);
    let mut typed = paste_past_the_inbox(&jar, &mut term);
    std::fs::write(&go, "").unwrap();
    let read = |what: &str, until: &dyn Fn(&[u8]) -> bool| {
        let mut patience = patience::Patience::new(format!("the program to read {what}"));
        loop {
            let read = std::fs::read(&out).unwrap_or_default();
            if until(&read) {
                return read;
            }
            patience.tick(|| format!("{} bytes read", read.len()));
            std::thread::sleep(Duration::from_millis(100));
        }
    };
    // Once it has read this much the jar takes input again.
    read("some of the paste", &|read| read.len() > 1 << 20);
    term.type_keys(b"after\n");
    typed.extend(b"after\n");
    let read = read("what came after", &|read| read.ends_with(b"after\n"));
    let same = read.iter().zip(&typed).take_while(|(r, t)| r == t).count();
    assert!(
        read == typed,
        "{} bytes typed, {} read, the first {same} of them as typed",
        typed.len(),
        read.len()
    );
}

/// #2118: `^\` detaches from a program that reads nothing, however much waits
/// for it, and the client says that what waited may not have been read.
#[test]
fn a_detach_with_a_paste_waiting_says_it_may_not_have_been_read() {
    let dir = tempfile::tempdir().unwrap();
    let (jar, mut term, _) = typing_at_a_program_that_waits(&dir.path().join("go"), 0);
    paste_past_the_inbox(&jar, &mut term);
    term.detach();
    term.wait_shown("[detached");
    term.wait_shown("]\r\n");
    assert!(
        term.shown()
            .contains(" bytes typed may not have been read]"),
        "the client didn't say what it left: {:?}",
        term.shown()
    );
}

/// How the client ends its line on what was typed and may not have been read.
const UNREAD: &str = " bytes typed may not have been read]";

/// How many bytes `term`'s client says, behind `before`, may not have been
/// read. It says so once.
fn said_unread(term: &Attached, before: &str) -> usize {
    term.wait_shown(UNREAD);
    let shown = term.shown();
    assert_eq!(shown.matches(UNREAD).count(), 1, "said again: {shown:?}");
    let said = shown.split(UNREAD).next().unwrap();
    let (_, count) = said
        .rsplit_once(before)
        .unwrap_or_else(|| panic!("not said behind {before:?}: {shown:?}"));
    count.parse().unwrap()
}

/// Send `signal` to the process `pid`, a child of the test's.
fn signal(pid: u32, signal: rustix::process::Signal) {
    let pid = rustix::process::Pid::from_raw(i32::try_from(pid).unwrap()).unwrap();
    rustix::process::kill_process(pid, signal).unwrap();
}

/// Wait for the jar to have dropped its stopped client.
fn wait_dropped_for_silence(jar: &Jar) {
    patience::until(
        "the jar to drop its stopped client",
        Duration::from_millis(50),
        || jar.described("owner_left").as_deref() == Some("silent"),
    );
}

/// #2602, #2617: what waits in the client as its connection ends goes with
/// that connection, and the client, attached again, says once how much of it
/// may not have been read. The program reads the start of the paste, then what
/// is typed after: never a paste with a hole in it, never a byte twice.
#[test]
fn a_paste_waiting_as_the_client_attaches_again_is_said_to_be_left() {
    use rustix::process::Signal;
    let dir = tempfile::tempdir().unwrap();
    let go = dir.path().join("go");
    let (jar, mut term, out) = typing_in_a_jar_with(&["--deadline-ms", "3000"], &go, 0);
    let typed = paste_past_the_inbox(&jar, &mut term);
    signal(term.pid(), Signal::STOP);
    wait_dropped_for_silence(&jar);
    signal(term.pid(), Signal::CONT);
    term.wait_attached(&jar);
    let left = said_unread(&term, "[attached again; ");
    assert!(left > 0, "a count of none is no news");
    // Sizes go once keys do, so what is typed from here on is the new
    // connection's.
    term.resize(32, 92);
    term.wait_size_heard(&jar, (32, 92));
    term.type_keys(b"after\n");
    std::fs::write(&go, "").unwrap();
    let read = || std::fs::read(&out).unwrap_or_default();
    patience::until_seen(
        "the program to read what was typed after",
        Duration::from_millis(50),
        || read().ends_with(b"after\n"),
        || format!("{} bytes read", read().len()),
    );
    let read = read();
    let before = &read[..read.len() - b"after\n".len()];
    assert!(typed.starts_with(before), "{} bytes read", before.len());
    assert!(
        before.len() + left <= typed.len(),
        "{left} said unread of {} typed, {} read",
        typed.len(),
        before.len()
    );
    assert_eq!(said_unread(&term, "[attached again; "), left, "said again");
}

/// The same where there is no jar to attach to again: the client's last line
/// says it, as a detach's does.
#[test]
fn a_paste_waiting_as_the_jar_goes_is_said_to_be_left() {
    let dir = tempfile::tempdir().unwrap();
    let (mut jar, mut term, _) = typing_at_a_program_that_waits(&dir.path().join("go"), 0);
    paste_past_the_inbox(&jar, &mut term);
    jar.process.kill().unwrap();
    assert!(said_unread(&term, "[the connection closed; ") > 0);
}

/// What was typed into the connection itself and never written to it, its jar
/// having stopped reading (#2087), is counted too, and said once: not a second
/// time as input the jar never took.
#[test]
fn a_paste_a_stopped_jar_never_took_is_said_to_be_left() {
    use rustix::process::Signal;
    let dir = tempfile::tempdir().unwrap();
    let (jar, mut term, _) = typing_at_a_program_that_waits(&dir.path().join("go"), 0);
    signal(jar.process.id(), Signal::STOP);
    // Little enough that none of it is held back for the jar's answers.
    term.type_keys(&numbered(spyc_jar::limits::INBOX_CAP / 2 - 4096));
    term.wait_shown("isn't answering; waiting");
    signal(jar.process.id(), Signal::CONT);
    term.wait_shown(UNREAD);
    let shown = term.shown();
    assert_eq!(shown.matches(UNREAD).count(), 1, "{shown:?}");
    assert!(!shown.contains("never took typed input"), "{shown:?}");
}

/// An owner's connection that breaks at each byte of what it sends, time after
/// time: the program gets each frame that came whole, once and in order, none of
/// one that didn't, and the end of a paste it was left in before the next owner's
/// keys.
#[test]
fn a_connection_cut_at_any_byte_gives_its_program_whole_frames_alone() {
    use spyc_jar::proto::{Msg, Role, encode, read_msg};
    let dir = tempfile::tempdir().unwrap();
    let (go, out) = (dir.path().join("go"), dir.path().join("read"));
    std::fs::write(&go, "").unwrap();
    let jar = Jar::start_running(
        &[],
        &test_programs::waits_then_prints_and_copies_to(&go, 0, &out),
    );
    patience::until("the program to read", Duration::from_millis(20), || {
        out.exists()
    });
    let mut want: Vec<u8> = Vec::new();
    for cut in 0.. {
        let typed = [
            format!("{cut:03}").into_bytes(),
            b"\x1b[200~a".to_vec(),
            b"b\x1b[201~".to_vec(),
        ];
        let frames = typed.clone().map(|bytes| encode(&Msg::Input { bytes }));
        let all = frames.concat();
        if cut > all.len() {
            break;
        }
        let mut conn = std::os::unix::net::UnixStream::connect(&jar.socket).unwrap();
        let hello = Msg::Hello {
            version: spyc_jar::proto::VERSION,
            role: Role::Owner,
            token: TOKEN.to_vec(),
        };
        conn.write_all(&encode(&hello)).unwrap();
        let welcome = read_msg(&mut conn).unwrap();
        assert!(matches!(welcome, Some(Msg::Welcome { .. })), "{welcome:?}");
        conn.write_all(&all[..cut]).unwrap();
        conn.shutdown(std::net::Shutdown::Write).unwrap();
        // The jar ends the connection once it has let its owner go.
        conn.read_to_end(&mut Vec::new()).unwrap();
        let whole = frames
            .iter()
            .scan(0, |end, frame| {
                *end += frame.len();
                Some(*end)
            })
            .take_while(|end| *end <= cut)
            .count();
        want.extend(typed[..whole].concat());
        if whole == 2 {
            want.extend(b"\x1b[201~");
        }
    }
    let read = || std::fs::read(&out).unwrap();
    patience::until_seen(
        "the program to read all of it",
        Duration::from_millis(20),
        || read().len() >= want.len(),
        || format!("{} of {} bytes read", read().len(), want.len()),
    );
    assert_eq!(
        String::from_utf8_lossy(&read()),
        String::from_utf8_lossy(&want)
    );
}

/// The first read of a client's input alone may end in the detach key behind
/// other keys (#2617). A client that attached again reads on as it did: no
/// second reader of the terminal, whose first read would leave.
#[test]
fn a_client_attached_again_has_no_new_first_read() {
    use rustix::process::Signal;
    let dir = tempfile::tempdir().unwrap();
    let at = |name: &str| dir.path().join(name);
    let (go, out, hold) = (at("go"), at("read"), at("hold"));
    std::fs::write(&go, "").unwrap();
    std::fs::write(&hold, "").unwrap();
    let program = test_programs::waits_then_prints_and_copies_to(&go, 1, &out);
    let jar = Jar::start_running(&["--deadline-ms", "3000"], &program);
    let mut term = Attached::owning(&jar, &[("SPYC_ATTACH_HOLD_INPUT", hold.as_os_str())]);
    let read_to = |term: &mut Attached, len: usize| {
        let read = || std::fs::read(&out).map_or(0, |read| read.len());
        let mut patience = patience::Patience::new("the program to read what was typed");
        while read() < len {
            assert!(term.running(), "the client left: {}", term.shown());
            patience.tick(|| format!("{} of {len} read", read()));
            std::thread::sleep(Duration::from_millis(5));
        }
    };
    term.resize(30, 90);
    term.wait_size_heard(&jar, (30, 90));
    // Its first read, over before its connection is.
    term.type_keys(b"j");
    read_to(&mut term, 1);
    signal(term.pid(), Signal::STOP);
    wait_dropped_for_silence(&jar);
    signal(term.pid(), Signal::CONT);
    term.wait_attached(&jar);
    term.resize(32, 92);
    term.wait_size_heard(&jar, (32, 92));
    // A second reader may lose the race for a read, not for all of them.
    let held = at("hold-held");
    for round in 0..60 {
        // Both keys wait in the terminal before a read: `^\` read alone leaves.
        std::fs::remove_file(&hold).unwrap();
        std::fs::remove_file(&held).unwrap();
        term.type_keys(b"k\x1c");
        patience::until(
            "the client to see the keys",
            Duration::from_millis(5),
            || held.exists(),
        );
        std::fs::write(&hold, "").unwrap();
        read_to(&mut term, 1 + 2 * (round + 1));
    }
    assert!(term.running(), "the client left: {}", term.shown());
}

/// Keys go to the program at once though the terminal has stopped reading what
/// it prints: none waits for the jar's answer to the one before, which comes
/// behind that output.
#[test]
fn keys_typed_at_a_flood_the_terminal_doesnt_read_reach_the_program() {
    let dir = tempfile::tempdir().unwrap();
    let go = dir.path().join("go");
    let (_jar, mut term, out) = typing_at_a_program_that_waits(&go, 1_000_000);
    term.pause(true);
    std::fs::write(&go, "").unwrap();
    let mut typed = String::new();
    for line in ["one\n", "two\n", "three\n"] {
        term.type_keys(line.as_bytes());
        typed.push_str(line);
        let mut patience = patience::Patience::new(format!("the program to read {line:?}"));
        while std::fs::read_to_string(&out).unwrap_or_default() != typed {
            patience.tick(|| format!("read: {:?}", std::fs::read_to_string(&out)));
            std::thread::sleep(Duration::from_millis(20));
        }
    }
    term.pause(false);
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
    attached_through(
        &jar.socket,
        jar.dir.path(),
        script,
        &[("SPYC_PANIC_AT", point)],
    )
}

/// `spyc-jar attach` to `socket` on a PTY of the test's own, with `env` set,
/// run through `sh -c script` with the binary as `$0`, the socket `$1` and a
/// token file in `dir` as `$2`. What the PTY showed, the shell and its keys.
fn attached_through(
    socket: &std::path::Path,
    dir: &std::path::Path,
    script: &str,
    env: &[(&str, &str)],
) -> Panicking {
    let token_file = dir.join("token");
    std::fs::write(&token_file, TOKEN).unwrap();
    let pair = openpty_unforked(PtySize {
        rows: 24,
        cols: 80,
        pixel_width: 0,
        pixel_height: 0,
    })
    .unwrap();
    let keys = pair.master.take_writer().unwrap();
    let mut cmd = pty_command("/bin/sh");
    cmd.args(["-c", script, env!("CARGO_BIN_EXE_spyc-jar")]);
    cmd.arg(socket);
    cmd.arg(&token_file);
    for (k, v) in env {
        cmd.env(k, v);
    }
    let child = spawn_on(&*pair.slave, cmd).unwrap();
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
    let mut waiting = patience::Patience::new(format!("the terminal to show {needle:?}"));
    while !shown().contains(needle) {
        waiting.tick(|| format!("the terminal showed: {}", shown()));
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

/// #1448: a panic in the attach client, its terminal raw, gives the terminal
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

/// #1448: the attach client's output thread panicking ends the client, saying
/// why, rather than leaving it waiting with nothing on the screen.
#[test]
fn an_attach_client_whose_output_relay_dies_ends_and_says_why() {
    let jar = Jar::start();
    let script = r#""$0" attach "$1" "$2"; echo "CLIENT-ENDED:$?""#;
    let (seen, mut child, mut keys) = attached_panicking(&jar, "attach.output", script);
    wait_for(&seen, "CLIENT-ENDED:", &mut keys, Some(b"x\r"));
    let shown = String::from_utf8_lossy(&seen.lock().unwrap()).into_owned();
    assert!(shown.contains("the output relay stopped"), "{shown}");
    let _ = child.kill();
}

/// A kind no version-1 jar sends, in the range kept for kinds no release knows.
const LATER_KIND: u8 = 250;

/// A frame of [`LATER_KIND`], flagged critical, as a later jar would send it.
fn later_critical_frame() -> Vec<u8> {
    let payload = b"a later order";
    let mut frame = u32::try_from(payload.len() + 2)
        .unwrap()
        .to_be_bytes()
        .to_vec();
    frame.extend([LATER_KIND, spyc_jar::proto::CRITICAL]);
    frame.extend(payload);
    frame
}

/// What a test listens with, which ends with its test. Dropped, it stops the
/// accept, wakes it with one connection and takes the socket away. A test
/// holds it after its directory, so it goes first, unwinding too.
struct Listening {
    socket: PathBuf,
    stop: Arc<std::sync::atomic::AtomicBool>,
}

impl Listening {
    fn at(socket: &std::path::Path) -> Self {
        Self {
            socket: socket.to_path_buf(),
            stop: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        }
    }

    /// The flag the accept looks at after each connection.
    fn stop(&self) -> Arc<std::sync::atomic::AtomicBool> {
        Arc::clone(&self.stop)
    }
}

impl Drop for Listening {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::SeqCst);
        let _ = std::os::unix::net::UnixStream::connect(&self.socket);
        let _ = std::fs::remove_file(&self.socket);
    }
}

/// A later jar a test speaks for, which ends with its test. Each owner's
/// connection is handed to the test with its `hello` read and nothing sent;
/// each lookup is counted, welcomed and its `describe` answered with
/// `lookup`'s pairs, or, for `None`, with [`later_critical_frame`].
struct LaterJar {
    /// First, so the accept ends before `dir` goes.
    _listening: Listening,
    dir: tempfile::TempDir,
    socket: PathBuf,
    owners: std::sync::mpsc::Receiver<std::os::unix::net::UnixStream>,
    lookups: Arc<std::sync::atomic::AtomicUsize>,
}

impl LaterJar {
    fn start(lookup: Option<Vec<(String, String)>>) -> Self {
        use spyc_jar::proto::{self, Msg, Role};
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::Builder::new()
            .prefix("jl")
            .permissions(std::fs::Permissions::from_mode(0o700))
            .tempdir_in("/tmp")
            .unwrap();
        let socket = dir.path().join("l.sock");
        let listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
        let listening = Listening::at(&socket);
        let stop = listening.stop();
        let (tx, owners) = std::sync::mpsc::channel();
        let lookups = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counted = Arc::clone(&lookups);
        std::thread::spawn(move || {
            for conn in listener.incoming() {
                if stop.load(std::sync::atomic::Ordering::SeqCst) {
                    return;
                }
                let Ok(mut conn) = conn else {
                    return;
                };
                // A client gone quiet doesn't keep the fake from its accept;
                // the test reads an owner's connection with no timeout.
                let _ = conn.set_read_timeout(Some(WAIT));
                let Ok(Some(Msg::Hello { role, .. })) = proto::read_msg(&mut conn) else {
                    continue;
                };
                if role == Role::Owner {
                    let _ = conn.set_read_timeout(None);
                    if tx.send(conn).is_err() {
                        return;
                    }
                    continue;
                }
                counted.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let _ = proto::write_msg(&mut conn, &later_welcome());
                if !matches!(proto::read_msg(&mut conn), Ok(Some(Msg::Describe))) {
                    continue;
                }
                let _ = match &lookup {
                    Some(fields) => proto::write_msg(
                        &mut conn,
                        &Msg::Description {
                            fields: fields.clone(),
                        },
                    ),
                    None => conn.write_all(&later_critical_frame()),
                };
            }
        });
        Self {
            _listening: listening,
            dir,
            socket,
            owners,
            lookups,
        }
    }

    /// How many lookups have come.
    fn lookups(&self) -> usize {
        self.lookups.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// The next owner's connection.
    fn next_owner(&self) -> std::os::unix::net::UnixStream {
        let mut patience = patience::Patience::new("an owner's connection to the later jar");
        loop {
            patience.tick(String::new);
            if let Ok(conn) = self.owners.recv_timeout(Duration::from_millis(100)) {
                return conn;
            }
        }
    }

    /// The next owner's connection from `client`: a client that ended first
    /// fails the test, saying what it showed.
    fn next_owner_of(&self, client: &Panicking) -> std::os::unix::net::UnixStream {
        let shown = || String::from_utf8_lossy(&client.0.lock().unwrap()).into_owned();
        let mut patience = patience::Patience::new("an owner's connection to the later jar");
        loop {
            if let Ok(conn) = self.owners.recv_timeout(Duration::from_millis(100)) {
                return conn;
            }
            let now = shown();
            assert!(
                !now.contains("CLIENT-ENDED:"),
                "the client ended without connecting to its jar: {now:?}"
            );
            patience.tick(|| format!("the client showed {now:?}"));
        }
    }

    /// `spyc-jar attach` to this jar, saying how it ended.
    fn attach(&self) -> Panicking {
        self.attach_env(&[])
    }

    /// [`Self::attach`], with `env` set.
    fn attach_env(&self, env: &[(&str, &str)]) -> Panicking {
        let script = r#""$0" attach "$1" "$2"; echo "CLIENT-ENDED:$?""#;
        attached_through(&self.socket, self.dir.path(), script, env)
    }
}

fn later_welcome() -> spyc_jar::proto::Msg {
    spyc_jar::proto::Msg::Welcome {
        version: 1,
        child_pid: 4242,
        head: 0,
        base: 0,
        rows: 24,
        cols: 80,
    }
}

/// The fake jar drops its client on `conn`, as a jar drops one gone silent:
/// once the client has sent what it sends as it starts (its terminal, the
/// replay it wants, its size), so the drop never meets those sends: one that
/// does ends the client with an error before it asks why.
fn drops(conn: std::os::unix::net::UnixStream) {
    heard_from(&conn).until("the client's size", |m| {
        matches!(m, spyc_jar::proto::Msg::Resize { .. })
    });
    let _ = conn.shutdown(std::net::Shutdown::Both);
}

/// Wait for the attach client to end; what its terminal showed.
fn ended(client: Panicking) -> String {
    let (seen, mut child, mut keys) = client;
    wait_for(&seen, "CLIENT-ENDED:", &mut keys, None);
    let _ = child.kill();
    let bytes = seen.lock().unwrap().clone();
    String::from_utf8_lossy(&bytes).into_owned()
}

/// #1796, the client rule: a client attaching again after its jar dropped it
/// for silence, whose new connection meets a critical kind it doesn't know
/// before its `welcome`, says which kind it met, and doesn't attach a third
/// time.
#[test]
fn a_client_attaching_again_names_the_unknown_critical_kind_it_met() {
    let jar = LaterJar::start(Some(vec![
        ("pid".into(), "4242".into()),
        ("owner_left".into(), "silent".into()),
    ]));
    let client = jar.attach();
    let mut first = jar.next_owner_of(&client);
    spyc_jar::proto::write_msg(&mut first, &later_welcome()).unwrap();
    drops(first);
    let mut again = jar.next_owner_of(&client);
    again.write_all(&later_critical_frame()).unwrap();
    let shown = ended(client);
    assert!(
        shown.contains(&format!("kind {LATER_KIND}")),
        "the client didn't say which kind ended it: {shown}"
    );
    assert!(
        jar.owners.try_recv().is_err(),
        "the client attached again after a kind it doesn't know"
    );
}

/// #1796, the client rule: a client whose connection closed, asking its jar
/// why, and meeting a critical kind it doesn't know in the answer, says which
/// kind it met, and asks no more.
#[test]
fn a_client_asking_why_names_the_unknown_critical_kind_it_met() {
    let jar = LaterJar::start(None);
    let client = jar.attach();
    let mut owner = jar.next_owner_of(&client);
    spyc_jar::proto::write_msg(&mut owner, &later_welcome()).unwrap();
    drops(owner);
    let shown = ended(client);
    assert!(
        shown.contains(&format!("kind {LATER_KIND}")),
        "the client didn't say which kind ended it: {shown}"
    );
    assert_eq!(
        jar.lookups(),
        1,
        "the client asked again after a kind it doesn't know"
    );
}

/// #1796, the client rule: a jar that sends a critical kind the attach
/// client doesn't know right after its `welcome`, and closes at once. The
/// close fails the sends the client makes as it starts, and the client still
/// names the kind, attaching no more and asking no lookup. The client is held
/// at `attach-starting`, its terminal sent and its replay not, until its
/// outbox's writer has met the close and ended (`outbox-ended`), so its next
/// send fails every time: unheld, that comes 1 run in 20 under load. A
/// client that ends before it reaches a pause is judged on what it showed.
#[test]
fn a_client_whose_jar_sends_an_unknown_critical_kind_and_closes_at_once_names_it() {
    let pauses = Pauses::new(&["attach-starting", "outbox-ended"]);
    let jar = LaterJar::start(Some(vec![("pid".into(), "4242".into())]));
    let client = jar.attach_env(&[
        ("SPYC_JAR_PAUSE", "attach-starting,outbox-ended"),
        ("SPYC_JAR_PAUSE_DIR", pauses.dir.path().to_str().unwrap()),
    ]);
    let mut conn = jar.next_owner_of(&client);
    // One write, so the client reads the kind with its welcome.
    let mut sent = spyc_jar::proto::encode(&later_welcome());
    sent.extend(later_critical_frame());
    conn.write_all(&sent).unwrap();
    drop(conn);
    let starting = pauses.reached_unless_ended("attach-starting", &client);
    drop(pauses.reached_unless_ended("outbox-ended", &client));
    drop(starting);
    let shown = ended(client);
    assert!(
        shown.contains(&format!("kind {LATER_KIND}")),
        "the client didn't say which kind ended it: {shown}"
    );
    assert!(
        jar.owners.try_recv().is_err(),
        "the client attached again after a kind it doesn't know"
    );
    assert_eq!(
        jar.lookups(),
        0,
        "the client asked its jar why after a kind it doesn't know"
    );
}

/// #1796, the client rule, its other side: a jar that sends its `welcome`
/// and one ordinary frame, an `output`, and closes at once. Under the same
/// pauses as the test above the client's start-up send fails, and it reads
/// what the jar sent to its end, meeting no critical kind: it ends on the
/// send's error and names no kind.
#[test]
fn a_client_whose_jar_sends_only_known_frames_and_closes_at_once_names_no_kind() {
    let pauses = Pauses::new(&["attach-starting", "outbox-ended"]);
    let jar = LaterJar::start(Some(vec![("pid".into(), "4242".into())]));
    let client = jar.attach_env(&[
        ("SPYC_JAR_PAUSE", "attach-starting,outbox-ended"),
        ("SPYC_JAR_PAUSE_DIR", pauses.dir.path().to_str().unwrap()),
    ]);
    let mut conn = jar.next_owner_of(&client);
    let mut sent = spyc_jar::proto::encode(&later_welcome());
    sent.extend(spyc_jar::proto::encode(&spyc_jar::proto::Msg::Output {
        offset: 0,
        bytes: b"known-line\r\n".to_vec(),
    }));
    conn.write_all(&sent).unwrap();
    drop(conn);
    let starting = pauses.reached_unless_ended("attach-starting", &client);
    drop(pauses.reached_unless_ended("outbox-ended", &client));
    drop(starting);
    let shown = ended(client);
    assert!(
        !shown.contains("critical frame"),
        "the client said its jar sent a critical frame, which it didn't: {shown}"
    );
    let named = (0..=u8::MAX).find(|k| shown.contains(&format!("kind {k}")));
    assert_eq!(
        named, None,
        "the client named a kind its jar never sent: {shown}"
    );
    assert!(
        !shown.contains("CLIENT-ENDED:0"),
        "the client ended well, where its start-up send failed: {shown}"
    );
}

/// #1935: the jar of the test above but one that sends its kind with its
/// `welcome` and closes, on a socket that refuses a timeout once its peer has
/// closed, as macOS's does (a debug build's `SPYC_JAR_TIMEOUT_FAULT`). The
/// client is held at `attach-welcomed`, before it starts, until the jar has
/// closed, so every timeout it sets from then on is refused. It still reads
/// what the jar sent and names the kind, attaching no more and asking no
/// lookup.
#[test]
fn a_client_whose_jar_closed_before_its_start_up_names_the_unknown_critical_kind() {
    let pauses = Pauses::new(&["attach-welcomed"]);
    let jar = LaterJar::start(Some(vec![("pid".into(), "4242".into())]));
    let client = jar.attach_env(&[
        ("SPYC_JAR_PAUSE", "attach-welcomed"),
        ("SPYC_JAR_PAUSE_DIR", pauses.dir.path().to_str().unwrap()),
        ("SPYC_JAR_TIMEOUT_FAULT", "peer-closed"),
    ]);
    let mut conn = jar.next_owner_of(&client);
    let mut sent = spyc_jar::proto::encode(&later_welcome());
    sent.extend(later_critical_frame());
    conn.write_all(&sent).unwrap();
    let welcomed = pauses.reached_unless_ended("attach-welcomed", &client);
    fork_lock::hang_up(conn);
    drop(welcomed);
    let shown = ended(client);
    assert!(
        shown.contains(&format!("kind {LATER_KIND}")),
        "the client didn't say which kind ended it: {shown}"
    );
    assert!(
        jar.owners.try_recv().is_err(),
        "the client attached again after a kind it doesn't know"
    );
    assert_eq!(
        jar.lookups(),
        0,
        "the client asked its jar why after a kind it doesn't know"
    );
}

/// #1935, its other side: the jar sends its `welcome` and one ordinary frame,
/// an `output`, and closes before the client starts, on a socket that refuses
/// a timeout once its peer has closed, as macOS's does. The client reads what
/// the jar sent to its end, meets no critical kind, and ends on the
/// connection's end, naming no kind.
#[test]
fn a_client_whose_jar_closed_before_its_start_up_after_known_frames_ends_on_the_close() {
    let pauses = Pauses::new(&["attach-welcomed"]);
    let jar = LaterJar::start(Some(vec![("pid".into(), "4242".into())]));
    let client = jar.attach_env(&[
        ("SPYC_JAR_PAUSE", "attach-welcomed"),
        ("SPYC_JAR_PAUSE_DIR", pauses.dir.path().to_str().unwrap()),
        ("SPYC_JAR_TIMEOUT_FAULT", "peer-closed"),
    ]);
    let mut conn = jar.next_owner_of(&client);
    let mut sent = spyc_jar::proto::encode(&later_welcome());
    sent.extend(spyc_jar::proto::encode(&spyc_jar::proto::Msg::Output {
        offset: 0,
        bytes: b"known-line\r\n".to_vec(),
    }));
    conn.write_all(&sent).unwrap();
    let welcomed = pauses.reached_unless_ended("attach-welcomed", &client);
    fork_lock::hang_up(conn);
    drop(welcomed);
    let shown = ended(client);
    assert!(
        !shown.contains("critical frame"),
        "the client said its jar sent a critical frame, which it didn't: {shown}"
    );
    let named = (0..=u8::MAX).find(|k| shown.contains(&format!("kind {k}")));
    assert_eq!(
        named, None,
        "the client named a kind its jar never sent: {shown}"
    );
    assert!(
        shown.contains("the connection to the jar ended"),
        "the client didn't end on its connection's end: {shown}"
    );
    assert!(
        !shown.contains("CLIENT-ENDED:0"),
        "the client ended well, where its jar closed before it started: {shown}"
    );
}

/// #1935, on a jar that stays open: a client whose set-up fails while its
/// jar is still connected and sends nothing after its `welcome` ends on the
/// set-up's own error, with a non-zero exit. The failure is its outbox's
/// thread refused (a debug build's `SPYC_JAR_THREAD_FAULT`), with
/// `SPYC_JAR_TIMEOUT_FAULT` on as in the tests above: this jar closes only
/// after the client has ended, so the client's timeouts are never refused.
/// The client is held at `attach-welcomed` until the jar has sent its
/// `welcome`. The jar then stays open and silent, and the test waits for the
/// client's own end, bounded only by the hang guard: a client that never ends
/// on its open, silent jar fails there.
#[test]
fn a_client_whose_set_up_fails_on_an_open_silent_jar_ends_on_its_error() {
    let pauses = Pauses::new(&["attach-welcomed"]);
    let jar = LaterJar::start(Some(vec![("pid".into(), "4242".into())]));
    let client = jar.attach_env(&[
        ("SPYC_JAR_PAUSE", "attach-welcomed"),
        ("SPYC_JAR_PAUSE_DIR", pauses.dir.path().to_str().unwrap()),
        ("SPYC_JAR_TIMEOUT_FAULT", "peer-closed"),
        ("SPYC_JAR_THREAD_FAULT", "jar-outbox"),
    ]);
    let mut conn = jar.next_owner_of(&client);
    conn.write_all(&spyc_jar::proto::encode(&later_welcome()))
        .unwrap();
    let welcomed = pauses.reached_unless_ended("attach-welcomed", &client);
    assert!(
        welcomed.is_some(),
        "the client ended before its set-up: {}",
        String::from_utf8_lossy(&client.0.lock().unwrap())
    );
    drop(welcomed);
    let shown = ended(client);
    drop(conn);
    assert!(
        shown.contains("the jar-outbox thread refused"),
        "the client didn't end on its set-up's error: {shown}"
    );
    assert!(
        !shown.contains("CLIENT-ENDED:0"),
        "the client ended well, where its set-up failed: {shown}"
    );
}

/// #1796, the client rule, on macOS: a jar that sends a critical kind the
/// attach client doesn't know after the client has read its `welcome`, and
/// closes. The kind waits unread in the client's socket while the outbox's
/// writer meets the close on its next write (a ping) and shuts the
/// connection. On macOS that shutdown discards what the socket holds unread,
/// so the client's start-up read finds only the end; on Linux the kind is
/// still there. The client is held at `attach-starting`, its terminal sent
/// and its replay not, until the writer has ended (`outbox-ended`).
#[test]
fn a_client_whose_jar_sends_an_unknown_critical_kind_after_its_welcome_and_closes_names_it() {
    let pauses = Pauses::new(&["attach-starting", "outbox-ended"]);
    let jar = LaterJar::start(Some(vec![("pid".into(), "4242".into())]));
    let client = jar.attach_env(&[
        ("SPYC_JAR_PAUSE", "attach-starting,outbox-ended"),
        ("SPYC_JAR_PAUSE_DIR", pauses.dir.path().to_str().unwrap()),
    ]);
    let mut conn = jar.next_owner_of(&client);
    spyc_jar::proto::write_msg(&mut conn, &later_welcome()).unwrap();
    // The client is past its welcome: what comes now waits in its socket. A
    // client that ends before a pause is judged on what it showed.
    let starting = pauses.reached_unless_ended("attach-starting", &client);
    if starting.is_some() {
        // Read what it sent, so the close below leaves nothing unread here.
        heard_from(&conn).until("the client's terminal", |m| {
            matches!(m, spyc_jar::proto::Msg::SetInfo { .. })
        });
        conn.write_all(&later_critical_frame()).unwrap();
        let _ = conn.shutdown(std::net::Shutdown::Both);
        drop(conn);
        // The writer's next ping fails, and it shuts the connection and ends.
        drop(pauses.reached_unless_ended("outbox-ended", &client));
    }
    drop(starting);
    let shown = ended(client);
    assert!(
        shown.contains(&format!("kind {LATER_KIND}")),
        "the client didn't say which kind ended it: {shown}"
    );
    assert!(
        jar.owners.try_recv().is_err(),
        "the client attached again after a kind it doesn't know"
    );
    assert_eq!(
        jar.lookups(),
        0,
        "the client asked its jar why after a kind it doesn't know"
    );
}

/// How long a fake jar waits for a client that says nothing before it goes
/// back to its accept: the fake's pace, never a verdict.
const WAIT: Duration = Duration::from_secs(10);
/// How long one look for a frame waits before the wait's bound is checked.
const POLL: Duration = Duration::from_millis(200);

/// One frame as a later side would build it.
fn frame(kind: u8, flags: u8, payload: &[u8]) -> Vec<u8> {
    let len = u32::try_from(payload.len() + 2).expect("a small frame");
    let mut f = len.to_be_bytes().to_vec();
    f.extend([kind, flags]);
    f.extend(payload);
    f
}

/// A later jar's `welcome`: an ancillary frame of a kind version 1 doesn't
/// know before it and after it, and its payload grown at its end.
fn grown_later_welcome(conn: &mut std::os::unix::net::UnixStream) {
    let mut welcome = spyc_jar::proto::encode(&later_welcome());
    welcome.extend(b"\x00\x03\x01later-field");
    let len = u32::try_from(welcome.len() - 4).expect("a small frame");
    welcome[..4].copy_from_slice(&len.to_be_bytes());
    conn.write_all(&frame(LATER_KIND, 0, b"before the welcome"))
        .expect("an ancillary frame");
    conn.write_all(&welcome).expect("the welcome");
    conn.write_all(&frame(LATER_KIND, 0, b"after the welcome"))
        .expect("an ancillary frame");
}

/// What a raw connection's reader heard.
enum Heard {
    Frame(spyc_jar::proto::Msg),
    /// An ancillary frame of a kind version 1 doesn't know, skipped.
    Skipped,
    Ended(String),
}

/// What a fake jar hears from its client, read on a thread of its own, so a
/// wait never cuts a frame.
struct Raw {
    rx: std::sync::mpsc::Receiver<Heard>,
    heard: Vec<String>,
}

impl Raw {
    /// Read until `want` takes a frame; the connection's end fails the test.
    fn until(&mut self, what: &str, want: impl Fn(&spyc_jar::proto::Msg) -> bool) {
        let mut patience = patience::Patience::new(what);
        loop {
            patience.tick(|| format!("heard {:?}", self.heard));
            match self.rx.recv_timeout(POLL) {
                Ok(Heard::Frame(m)) => {
                    self.heard
                        .push(format!("{m:?}").chars().take(100).collect());
                    if want(&m) {
                        return;
                    }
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
    fn has_ended(&self) -> bool {
        while let Ok(h) = self.rx.try_recv() {
            if matches!(h, Heard::Ended(_)) {
                return true;
            }
        }
        false
    }
}

/// What the fake jar hears from its client on `conn`.
fn heard_from(conn: &std::os::unix::net::UnixStream) -> Raw {
    let mut r = conn.try_clone().expect("clone");
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        loop {
            let heard = match spyc_jar::proto::read_msg(&mut r) {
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
    Raw {
        rx,
        heard: Vec::new(),
    }
}

/// A critical kind the attach client doesn't know, from a later jar. Version
/// 1 says only what a jar does with one; under the client rule the attach
/// client closes its connection, so its lease goes as at any close, says
/// which kind it met as it ends, and never keeps a connection it has stopped
/// reading, which holds the jar's lease with nothing behind it. Nothing
/// after the kind is shown, and it doesn't connect again on its own: no
/// attach, and no lookup asking why (#1796).
#[test]
fn the_attach_client_meeting_an_unknown_critical_kind_closes_its_connection_and_names_it() {
    use spyc_jar::proto::{self, Msg};
    // A lookup asking why the connection went is answered, naming no reason.
    let jar = LaterJar::start(Some(vec![("pid".into(), "4242".into())]));
    let (seen, child, mut keys) = jar.attach();
    let mut conn = jar.next_owner();
    grown_later_welcome(&mut conn);
    let mut heard = heard_from(&conn);
    heard.until("the attach client's replay", |m| {
        matches!(m, Msg::Replay { .. })
    });
    let before = b"before-line\r\n";
    proto::write_msg(
        &mut conn,
        &Msg::Output {
            offset: 0,
            bytes: before.to_vec(),
        },
    )
    .unwrap();
    wait_for(&seen, "before-line", &mut keys, None);
    conn.write_all(&later_critical_frame()).unwrap();
    let _ = proto::write_msg(
        &mut conn,
        &Msg::Output {
            offset: before.len() as u64,
            bytes: b"after-line\r\n".to_vec(),
        },
    );
    let shown = || String::from_utf8_lossy(&seen.lock().unwrap()).into_owned();
    let mut patience = patience::Patience::new("the attach client to let its connection go");
    while !heard.has_ended() {
        let now = shown();
        assert!(
            !now.contains("after-line"),
            "the client carried on past the critical kind, its connection kept: {now:?}"
        );
        patience.tick(|| format!("it kept its connection; it showed {:?}", shown()));
        std::thread::sleep(POLL);
    }
    let shown = ended((seen, child, keys));
    assert!(
        shown.contains(&format!("kind {LATER_KIND}")),
        "the client didn't say which kind ended it: {shown}"
    );
    assert!(
        !shown.contains("after-line"),
        "the client carried on past the critical kind: {shown}"
    );
    assert!(
        jar.owners.try_recv().is_err(),
        "the client attached again after a kind it doesn't know"
    );
    assert_eq!(
        jar.lookups(),
        0,
        "the client asked its jar why after a kind it doesn't know"
    );
}
