#![cfg(unix)]
//! spyc in its own jar (S4): a session's jar lives in the sessions directory,
//! and spyc running in one sets each terminal that attaches up again, probes
//! it and repaints, while a spyc that is a pane jar's program does none of it.
//! Driven through the binaries: a real `spyc-jar` running spyc, and the test
//! as the terminal that attaches, answering spyc's queries as a terminal would.
// Helpers outside `#[test]` fns, where `.config/clippy.toml`'s test allowance stops.
#![allow(clippy::unwrap_used)]

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use spyc_jar::client::{Client, Sender};
use spyc_jar::proto::{Msg, Role};

#[path = "../src/patience.rs"]
mod patience;
#[path = "../src/running.rs"]
mod running;
#[path = "../src/test_jars.rs"]
mod test_jars;
#[path = "../src/test_programs.rs"]
mod test_programs;

#[path = "common/saved_sessions.rs"]
mod saved_sessions;

#[path = "../src/fork_lock.rs"]
mod fork_lock;
use fork_lock::{Fork, pty_command, spawn_on};

/// How long one look for an event waits before the wait's patience is told.
const READ_POLL: Duration = Duration::from_millis(200);

/// Connect to the jar at `socket` as `role`, as long as it takes to reach it
/// and be welcomed: only the hang guard bounds it, never a verdict (#1594).
/// Reaching it and its welcome each get half of `HANG_GUARD`, so the whole
/// wait is the hang guard's. A refusal is the jar's answer, and fails at once.
fn connect_jar(socket: &Path, role: Role, token: &[u8]) -> (Client, Msg) {
    spyc_jar::patience::install_hang_sampler();
    Client::connect(socket, role, patience::HANG_GUARD / 2, token).unwrap_or_else(|e| {
        let refused = e.downcast_ref::<spyc_jar::client::Refusal>().is_some();
        assert!(!refused, "the jar at {} refused: {e:#}", socket.display());
        panic!(
            "no welcome from the jar at {} (a hang guard, not a verdict, bounds reaching it \
             and its welcome at {:?} together): {e:#}",
            socket.display(),
            patience::HANG_GUARD
        )
    })
}

const TOKEN: &[u8] = b"session-jar-test-token-0123";
/// What `:q` asks while quitting would end something.
const QUIT_ASKS: &str = "quit anyway? [y/N]";
const NAME: &str = "PAPRIKA_TEST";

/// The queries spyc makes of its terminal: what a terminal with the kitty
/// keyboard protocol answers, and one without it.
const KITTY: &[(&[u8], &[u8])] = &[
    (b"\x1b[?u", b"\x1b[?0u"),
    (b"\x1b[16t", b"\x1b[6;16;8t"),
    (b"\x1b[c", b"\x1b[?62;22c"),
    (b"\x1b[5n", b"\x1b[0n"),
    (b"\x1b[6n", b"\x1b[1;1R"),
    (
        b"\x1b_Gi=31,s=1,v=1,a=q,t=d,f=24;AAAA\x1b\\",
        b"\x1b_Gi=31;OK\x1b\\",
    ),
    // The same, passed on by tmux.
    (
        b"\x1b\x1b_Gi=31,s=1,v=1,a=q,t=d,f=24;AAAA\x1b\x1b\\",
        b"\x1b_Gi=31;OK\x1b\\",
    ),
];
const PLAIN: &[(&[u8], &[u8])] = &[
    (b"\x1b[16t", b"\x1b[6;16;8t"),
    (b"\x1b[c", b"\x1b[?62;22c"),
    (b"\x1b[5n", b"\x1b[0n"),
    (b"\x1b[6n", b"\x1b[1;1R"),
];

const ALT_SCREEN: &str = "\x1b[?1049h";
const BRACKETED_PASTE: &str = "\x1b[?2004h";
const KEYBOARD_PROBE: &str = "\x1b[?u";
const IMAGE_PROBE: &str = "\x1b[16t";
const KITTY_PUSH: &str = "\x1b[>1u";

/// The instrumented build's `LLVM_PROFILE_FILE`, kept through each spawned
/// process's cleared environment: without it an instrumented spyc writes its
/// coverage data into the directory it runs in, the test's project among them.
fn profile_file() -> Option<&'static std::ffi::OsStr> {
    static FILE: std::sync::OnceLock<Option<std::ffi::OsString>> = std::sync::OnceLock::new();
    FILE.get_or_init(|| std::env::var_os("LLVM_PROFILE_FILE"))
        .as_deref()
}

struct Dirs {
    root: tempfile::TempDir,
    home: PathBuf,
    state: PathBuf,
    config: PathBuf,
    runtime: PathBuf,
    project: PathBuf,
}

impl Dirs {
    fn new() -> Self {
        use std::os::unix::fs::PermissionsExt;
        let root = tempfile::Builder::new()
            .prefix("sj")
            .permissions(std::fs::Permissions::from_mode(0o700))
            .tempdir_in("/tmp")
            .unwrap();
        let at = |name: &str| {
            let d = root.path().join(name);
            std::fs::create_dir(&d).unwrap();
            d
        };
        let d = Self {
            home: at("h"),
            state: at("s"),
            config: at("c"),
            runtime: at("r"),
            project: at("p"),
            root,
        };
        for dir in ["spyc", "spyc/sessions", "spyc/jars"] {
            let dir = d.runtime.join(dir);
            std::fs::create_dir(&dir).unwrap();
            std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        d
    }

    fn env(&self) -> Vec<(&'static str, &std::ffi::OsStr)> {
        let mut env = vec![
            ("HOME", self.home.as_os_str()),
            ("XDG_STATE_HOME", self.state.as_os_str()),
            ("XDG_CONFIG_HOME", self.config.as_os_str()),
            ("XDG_RUNTIME_DIR", self.runtime.as_os_str()),
            ("TMPDIR", self.runtime.as_os_str()),
            ("PATH", "/usr/bin:/bin".as_ref()),
            ("SHELL", "/bin/sh".as_ref()),
            ("TERM", "xterm-256color".as_ref()),
        ];
        env.extend(profile_file().map(|file| ("LLVM_PROFILE_FILE", file)));
        env
    }

    /// Whether spyc's context file, which it writes for its MCP tools, has
    /// its cursor on `name`.
    fn context_shows(&self, name: &str) -> bool {
        let needle = format!("\"cursor_file\": \"{name}\"");
        std::fs::read_dir(self.state.join("spyc"))
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| {
                e.file_name()
                    .to_string_lossy()
                    .starts_with(".spyc-context-")
            })
            .any(|e| std::fs::read_to_string(e.path()).is_ok_and(|t| t.contains(&needle)))
    }

    /// The test's own directory's name, which every path spyc shows holds.
    fn mark(&self) -> String {
        self.root
            .path()
            .file_name()
            .unwrap()
            .to_string_lossy()
            .into_owned()
    }
}

/// The command of a session's spyc given `args`, its pause points from `extra`:
/// the jar passes none of its environment's knobs on to its program.
fn spyc_argv(extra: &[(&str, &Path)], args: &[&str]) -> Vec<String> {
    let pauses = (extra.iter())
        .filter(|(k, _)| k.starts_with("SPYC_PAUSE"))
        .map(|(k, v)| format!("--spyc-debug-knob={k}={}", v.display()));
    std::iter::once(env!("CARGO_BIN_EXE_spyc").to_string())
        .chain(pauses)
        .chain(args.iter().map(ToString::to_string))
        .collect()
}

/// A jar at `socket` running spyc, started as spyc starts one. Its program
/// and the jar are ended when it drops, however the test ended.
struct Jar {
    socket: PathBuf,
    process: std::process::Child,
}

impl Jar {
    fn start(dirs: &Dirs, socket: PathBuf) -> Self {
        Self::start_with(dirs, socket, &[])
    }

    /// [`Self::start`], with the jar's flags after `--wire`.
    fn start_with(dirs: &Dirs, socket: PathBuf, flags: &[&str]) -> Self {
        Self::start_with_env(dirs, socket, flags, &[])
    }

    /// [`Self::start`], with `extra` added to the jar's environment, which
    /// spyc in it inherits.
    fn start_env(dirs: &Dirs, socket: PathBuf, extra: &[(&str, &Path)]) -> Self {
        Self::start_with_env(dirs, socket, &[], extra)
    }

    fn start_with_env(
        dirs: &Dirs,
        socket: PathBuf,
        flags: &[&str],
        extra: &[(&str, &Path)],
    ) -> Self {
        Self::start_spyc(dirs, socket, flags, extra, &[])
    }

    /// [`Self::start`], the jar keeping its spyc's exit `exit_linger` for an
    /// owner, its own default when `None`.
    fn start_lingering(
        dirs: &Dirs,
        socket: PathBuf,
        flags: &[&str],
        extra: &[(&str, &Path)],
        exit_linger: Option<Duration>,
    ) -> Self {
        Self::start_argv(dirs, socket, flags, extra, spyc_argv(extra, &[]), exit_linger)
    }

    /// [`Self::start_with_env`], spyc in it given `args`.
    fn start_spyc(
        dirs: &Dirs,
        socket: PathBuf,
        flags: &[&str],
        extra: &[(&str, &Path)],
        args: &[&str],
    ) -> Self {
        Self::start_argv(dirs, socket, flags, extra, spyc_argv(extra, args), None)
    }

    /// [`Self::start_lingering`], its program `argv`.
    fn start_argv(
        dirs: &Dirs,
        socket: PathBuf,
        flags: &[&str],
        extra: &[(&str, &Path)],
        argv: Vec<String>,
        exit_linger: Option<Duration>,
    ) -> Self {
        let binary = Path::new(env!("CARGO_BIN_EXE_spyc")).with_file_name("spyc-jar");
        let mut process = Command::new(&binary)
            .args(["--wire", &spyc_jar::proto::VERSION.to_string()])
            .args(flags)
            .env_clear()
            .env(test_jars::LIFELINE, test_jars::lifeline())
            .envs(dirs.env())
            .envs(extra.iter().copied())
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .fork_spawn()
            .unwrap();
        let start = spyc_jar::cli::Start {
            token: TOKEN.to_vec(),
            socket: socket.clone(),
            cwd: Some(dirs.project.clone()),
            rows: 24,
            cols: 80,
            hold: None,
            exit_linger,
            argv,
        };
        let mut stdin = process.stdin.take().unwrap();
        stdin.write_all(&start.encode()).unwrap();
        drop(stdin);
        let jar = Self { socket, process };
        eventually("the jar answers", || {
            spyc_jar::client::answers_now(&jar.socket)
        });
        jar
    }

    fn described(&self, key: &str) -> Option<String> {
        spyc_jar::client::describe(&self.socket)
            .ok()?
            .into_iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v)
    }

    /// How much its program has printed.
    fn printed(&self) -> u64 {
        let log = self.described("log").unwrap();
        let head = log.split(" printed").next().unwrap();
        head.rsplit(' ').next().unwrap().parse().unwrap()
    }

    /// Wait for spyc to have written to its terminal: it links to its own
    /// jar before it touches the terminal, so it has linked by then.
    fn wait_for_spyc(&self) {
        eventually("spyc writes to its terminal", || {
            self.described("log")
                .is_some_and(|log| !log.contains(" 0 printed"))
        });
    }

    /// What spyc has printed so far: the jar's log from its start to its head,
    /// read as a reader.
    fn log_text(&self) -> String {
        let (mut client, welcome) = connect_jar(&self.socket, Role::Reader, TOKEN);
        let Msg::Welcome { head, .. } = welcome else {
            panic!("expected a welcome, got {welcome:?}");
        };
        client.send(&Msg::Replay { from: 0 }).unwrap();
        let mut seen = Vec::new();
        let mut end = 0;
        let mut patience = patience::Patience::new("the jar's log up to its head");
        while end < head {
            patience.tick(|| format!("read to {end} of {head}"));
            if let Some(Msg::Output { offset, bytes }) =
                client.recv(Duration::from_millis(200)).unwrap()
            {
                end = offset + bytes.len() as u64;
                seen.extend(bytes);
            }
        }
        String::from_utf8_lossy(&seen).into_owned()
    }
}

impl Drop for Jar {
    fn drop(&mut self) {
        let program = self.described("program_pid").and_then(|p| p.parse().ok());
        test_jars::end_jar(&mut self.process, program);
    }
}

/// A terminal attached to a jar: what it was sent since it attached, and
/// spyc's queries answered as `answers` says.
struct Terminal {
    seen: Arc<Mutex<Vec<u8>>>,
    exited: Arc<Mutex<bool>>,
    tx: Sender,
    /// Each query answered, with the jar offset of the frame it ended in, for
    /// a failure to say (#1457).
    answered: Arc<Mutex<Vec<String>>>,
}

impl Terminal {
    fn attach(
        jar: &Jar,
        size: (u16, u16),
        answers: &'static [(&'static [u8], &'static [u8])],
    ) -> Self {
        Self::attach_from(jar, None, size, answers)
    }

    /// [`Self::attach`], sent what spyc printed from `from` on rather than
    /// only what it prints next.
    fn attach_from(
        jar: &Jar,
        from: Option<u64>,
        (rows, cols): (u16, u16),
        answers: &'static [(&'static [u8], &'static [u8])],
    ) -> Self {
        let (client, welcome) = connect_jar(&jar.socket, Role::Owner, TOKEN);
        let Msg::Welcome { head, .. } = welcome else {
            panic!("expected a welcome, got {welcome:?}");
        };
        let (mut rx, tx) = client.split();
        tx.send(&Msg::Replay {
            from: from.unwrap_or(head),
        })
        .unwrap();
        tx.send(&Msg::Resize {
            rows,
            cols,
            px_w: 0,
            px_h: 0,
        })
        .unwrap();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let exited = Arc::new(Mutex::new(false));
        let answered = Arc::new(Mutex::new(Vec::new()));
        {
            let (seen, exited, tx) = (Arc::clone(&seen), Arc::clone(&exited), tx.clone());
            let answered = Arc::clone(&answered);
            let mut carry: Vec<u8> = Vec::new();
            std::thread::spawn(move || {
                while let Ok(msg) = rx.recv(Duration::from_millis(200)) {
                    match msg {
                        Some(Msg::Output { offset, bytes }) => {
                            for (query, answer) in asked_in(&mut carry, &bytes, answers) {
                                let _ = tx.send(&Msg::Input {
                                    bytes: answer.to_vec(),
                                });
                                answered.lock().unwrap().push(format!(
                                    "{:?} in the frame at {offset}",
                                    String::from_utf8_lossy(query)
                                ));
                            }
                            seen.lock().unwrap().extend_from_slice(&bytes);
                            let _ = tx.send(&Msg::Ack {
                                offset: offset + bytes.len() as u64,
                            });
                        }
                        Some(Msg::Exited { .. }) => {
                            *exited.lock().unwrap() = true;
                            let _ = tx.send(&Msg::AckExit);
                        }
                        _ => {}
                    }
                }
            });
        }
        Self {
            seen,
            exited,
            tx,
            answered,
        }
    }

    /// The queries answered so far, and in which frame.
    fn answered(&self) -> Vec<String> {
        self.answered.lock().unwrap().clone()
    }

    fn text(&self) -> String {
        String::from_utf8_lossy(&self.seen.lock().unwrap()).into_owned()
    }

    fn type_keys(&self, keys: &[u8]) {
        self.tx
            .send(&Msg::Input {
                bytes: keys.to_vec(),
            })
            .unwrap();
    }

    /// Wait until the terminal was sent `needle`; a clock never decides that it won't
    /// ([`patience`]).
    fn wait_for(&self, what: &str, needle: &str) {
        patience::until_seen(
            what,
            Duration::from_millis(50),
            || self.text().contains(needle),
            || format!("the terminal was sent:\n{:?}", self.text()),
        );
    }

    /// Ping the jar, as a terminal's client does, until what this returns
    /// drops: from then on the terminal says nothing the jar didn't ask for.
    fn pinging(&self) -> Pinging {
        let on = Arc::new(std::sync::atomic::AtomicBool::new(true));
        let (tx, pinging) = (self.tx.clone(), Arc::clone(&on));
        let pinger = std::thread::spawn(move || {
            let mut n = 0;
            while pinging.load(std::sync::atomic::Ordering::Relaxed) {
                n += 1;
                // A jar that has gone is the test's to see.
                let _ = tx.send(&Msg::Ping { n });
                std::thread::sleep(Duration::from_millis(100));
            }
        });
        Pinging(on, Some(pinger))
    }

    /// The terminal leaves: the jar's connection drops, as when a terminal
    /// is closed.
    fn close(self) {
        self.tx.close();
    }
}

/// A terminal's pings, which stop as this drops ([`Terminal::pinging`]).
struct Pinging(
    Arc<std::sync::atomic::AtomicBool>,
    Option<std::thread::JoinHandle<()>>,
);

impl Drop for Pinging {
    fn drop(&mut self) {
        self.0.store(false, std::sync::atomic::Ordering::Relaxed);
        let _ = self.1.take().map(std::thread::JoinHandle::join);
    }
}

/// The queries in `bytes`, a terminal's next frame, each with its answer,
/// in order: one that began in the frame before, whose end `carry` keeps,
/// is found too, and none is found twice.
fn asked_in(
    carry: &mut Vec<u8>,
    bytes: &[u8],
    answers: &'static [(&'static [u8], &'static [u8])],
) -> Vec<(&'static [u8], &'static [u8])> {
    let longest = answers.iter().map(|(q, _)| q.len()).max().unwrap_or(1);
    let mut scan = std::mem::take(carry);
    let new_from = scan.len();
    scan.extend_from_slice(bytes);
    let mut found: Vec<(usize, &'static [u8], &'static [u8])> = answers
        .iter()
        .flat_map(|&(query, answer)| {
            scan.windows(query.len())
                .enumerate()
                .filter(move |(at, w)| *w == query && at + query.len() > new_from)
                .map(move |(at, _)| (at, query, answer))
        })
        .collect();
    found.sort_by_key(|(at, _, _)| *at);
    *carry = scan[scan.len().saturating_sub(longest - 1)..].to_vec();
    found.into_iter().map(|(_, q, a)| (q, a)).collect()
}

/// #1457: a query cut across frames is answered once, as one in a single
/// frame is, and the queries in a frame in the order they came.
#[test]
fn a_query_split_across_frames_is_answered_once() {
    let none: [(&[u8], &[u8]); 0] = [];
    let mut carry = Vec::new();
    assert_eq!(asked_in(&mut carry, b"drawn \x1b[?", KITTY), none);
    assert_eq!(
        asked_in(&mut carry, b"u\x1b[c more", KITTY),
        [KITTY[0], KITTY[2]],
        "the keyboard probe cut in two, then device attributes"
    );
    assert_eq!(asked_in(&mut carry, b" nothing", KITTY), none);

    let mut carry = Vec::new();
    assert_eq!(asked_in(&mut carry, b"x\x1b[c", KITTY), [KITTY[2]]);
    assert_eq!(
        asked_in(&mut carry, b"y", KITTY),
        none,
        "a query the frame before ended in, answered again"
    );
    assert_eq!(
        asked_in(&mut carry, b"\x1b[c\x1b[?u", KITTY),
        [KITTY[2], KITTY[0]],
        "in the order they came"
    );
    assert_eq!(asked_in(&mut carry, b"\x1b[16", KITTY), none);
    assert_eq!(
        asked_in(&mut carry, b"t", KITTY),
        [KITTY[1]],
        "the longest query, cut before its last byte"
    );
}

/// Poll until `done` holds; a clock never decides that it won't
/// ([`patience`]).
fn eventually(what: &str, done: impl FnMut() -> bool) {
    patience::until(what, Duration::from_millis(50), done);
}

/// Quit with `:q`, as the user would: spyc quits at once with nothing to
/// lose, and otherwise asks once, which a `y` answers. `quit` says it has
/// gone.
fn quit_with_q(
    what: &str,
    mut type_keys: impl FnMut(&[u8]),
    mut asked: impl FnMut() -> bool,
    mut quit: impl FnMut() -> bool,
) {
    type_keys(b":q\r");
    let mut patience = patience::Patience::new(what);
    let mut answered = false;
    while !quit() {
        if !answered && asked() {
            type_keys(b"y");
            answered = true;
        }
        patience.tick(|| format!("never: {what}"));
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// What came before `needle`'s first appearance in `text`.
fn before<'a>(text: &'a str, needle: &str) -> &'a str {
    text.find(needle).map_or(text, |at| &text[..at])
}

/// The second session the tests that need two run.
const OTHER: &str = "SAFFRON_TEST";

/// Where a session's own jar listens.
fn session_socket(dirs: &Dirs, name: &str) -> PathBuf {
    dirs.runtime
        .join("spyc/sessions")
        .join(format!("{name}.sock"))
}

/// The token `spyc attach` presents, kept where spyc keeps a session jar's.
fn keep_token(dirs: &Dirs, name: &str) {
    let tokens = dirs.state.join("spyc/jar-tokens");
    std::fs::create_dir_all(&tokens).unwrap();
    std::fs::write(tokens.join(name), TOKEN).unwrap();
}

/// A running session's own jar, its token kept for `spyc attach`.
fn session(dirs: &Dirs, name: &str) -> Jar {
    let jar = Jar::start(dirs, session_socket(dirs, name));
    keep_token(dirs, name);
    jar.wait_for_spyc();
    jar
}

/// Who has the PTY `tty` open, as evidence when its reader never reaches
/// its end: read from `/proc` where there is one, from `lsof` elsewhere.
fn holding(tty: Option<&Path>) -> String {
    let Some(tty) = tty else {
        return "its PTY's name unknown".to_string();
    };
    let pids: Vec<String> = if Path::new("/proc").is_dir() {
        std::fs::read_dir("/proc")
            .into_iter()
            .flatten()
            .flatten()
            .filter(|p| {
                std::fs::read_dir(p.path().join("fd"))
                    .into_iter()
                    .flatten()
                    .flatten()
                    .any(|fd| std::fs::read_link(fd.path()).is_ok_and(|to| to == tty))
            })
            .map(|p| p.file_name().to_string_lossy().into_owned())
            .collect()
    } else {
        std::process::Command::new(crate::fork_lock::tool("lsof"))
            .arg("-t")
            .arg(tty)
            .fork_output()
            .map_or_default(|o| {
                String::from_utf8_lossy(&o.stdout)
                    .split_whitespace()
                    .map(str::to_string)
                    .collect()
            })
    };
    format!("{} is open in pids {pids:?}", tty.display())
}

/// `spyc ARGS` on a PTY of the test's own: the user's terminal, answering
/// spyc's queries through the jar as a terminal would.
struct Attached {
    child: Box<dyn portable_pty::Child + Send + Sync>,
    seen: Arc<Mutex<Vec<u8>>>,
    keys: Arc<Mutex<Box<dyn Write + Send>>>,
    /// Ends when its terminal's reader has read the PTY to its end.
    read_out: mpsc::Receiver<()>,
    /// Its PTY's name, to say who has it open.
    tty: Option<PathBuf>,
    /// Its PTY's controlling end, to resize its terminal.
    master: Arc<Mutex<Box<dyn portable_pty::MasterPty + Send>>>,
    /// Held by its reader before each read: a test that holds it is a
    /// terminal that has stopped reading.
    reading: Arc<Mutex<()>>,
}

impl Attached {
    fn start(dirs: &Dirs, args: &[&str]) -> Self {
        Self::start_env(dirs, args, &[])
    }

    /// [`Self::start`], with `extra` added to spyc's environment, which the
    /// jars it starts inherit.
    fn start_env(dirs: &Dirs, args: &[&str], extra: &[(&str, &Path)]) -> Self {
        Self::start_program(dirs, Path::new(env!("CARGO_BIN_EXE_spyc")), args, extra)
    }

    /// `program ARGS` on a PTY of the test's own, as [`Self::start_env`]
    /// starts spyc.
    fn start_program(dirs: &Dirs, program: &Path, args: &[&str], extra: &[(&str, &Path)]) -> Self {
        Self::start_answering(dirs, program, args, extra, KITTY)
    }

    /// [`Self::start_program`], its terminal giving `answers` to spyc's
    /// queries.
    fn start_answering(
        dirs: &Dirs,
        program: &Path,
        args: &[&str],
        extra: &[(&str, &Path)],
        answers: &'static [(&'static [u8], &'static [u8])],
    ) -> Self {
        use portable_pty::{PtySize, native_pty_system};
        use std::io::Read;
        let pair = native_pty_system()
            .openpty(PtySize {
                rows: 30,
                cols: 100,
                pixel_width: 0,
                pixel_height: 0,
            })
            .unwrap();
        let mut cmd = pty_command(program);
        cmd.args(args);
        cmd.cwd(&dirs.project);
        cmd.env_clear();
        cmd.env(test_jars::LIFELINE, test_jars::lifeline());
        for (k, v) in dirs.env() {
            cmd.env(k, v);
        }
        for (k, v) in extra {
            cmd.env(k, v);
        }
        let child = spawn_on(&*pair.slave, cmd).unwrap();
        drop(pair.slave);
        let keys: Arc<Mutex<Box<dyn Write + Send>>> =
            Arc::new(Mutex::new(pair.master.take_writer().unwrap()));
        let seen = Arc::new(Mutex::new(Vec::new()));
        let (reading, read_out) = mpsc::channel::<()>();
        let tty = pair.master.tty_name();
        let mut reader = pair.master.try_clone_reader().unwrap();
        let master = Arc::new(Mutex::new(pair.master));
        let gate = Arc::new(Mutex::new(()));
        {
            let (seen, keys) = (Arc::clone(&seen), Arc::clone(&keys));
            let held = Arc::clone(&master);
            let gate = Arc::clone(&gate);
            std::thread::spawn(move || {
                let _master = held;
                let _reading = reading;
                let mut buf = [0u8; 8192];
                let mut carry = Vec::new();
                loop {
                    drop(
                        gate.lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner),
                    );
                    let Ok(n) = reader.read(&mut buf) else {
                        break;
                    };
                    if n == 0 {
                        break;
                    }
                    let chunk = &buf[..n];
                    for (_, answer) in asked_in(&mut carry, chunk, answers) {
                        let _ = keys.lock().unwrap().write_all(answer);
                    }
                    seen.lock().unwrap().extend_from_slice(chunk);
                }
            });
        }
        Self {
            child,
            seen,
            keys,
            read_out,
            tty,
            master,
            reading: gate,
        }
    }

    /// Stop reading its terminal, as an SSH client stopped or a computer
    /// asleep stops, until what this returns is dropped. What its program
    /// writes waits in its PTY, then in the program's write.
    fn stop_reading(&self) -> std::sync::MutexGuard<'_, ()> {
        self.reading.lock().unwrap()
    }

    /// Resize its terminal, as a window resized.
    fn resize(&self, rows: u16, cols: u16) {
        let size = portable_pty::PtySize {
            rows,
            cols,
            pixel_width: 0,
            pixel_height: 0,
        };
        self.master.lock().unwrap().resize(size).unwrap();
    }

    fn text(&self) -> String {
        String::from_utf8_lossy(&self.seen.lock().unwrap()).into_owned()
    }

    /// Once it has exited, wait for its terminal's reader to read the PTY to
    /// its end (EOF, or EIO on Linux): a process can exit with what it wrote
    /// still in its PTY, unread (#1493).
    fn read_to_the_end(&self) {
        let mut patience = patience::Patience::new("spyc's terminal's reader to reach its end");
        while self.read_out.recv_timeout(READ_POLL) == Err(mpsc::RecvTimeoutError::Timeout) {
            patience.tick(|| holding(self.tty.as_deref()));
        }
    }

    /// Wait until the terminal showed `needle`; a clock never decides that it won't
    /// ([`patience`]).
    fn wait_for(&self, what: &str, needle: &str) {
        patience::until_seen(
            what,
            Duration::from_millis(50),
            || self.text().contains(needle),
            || format!("the terminal showed:\n{:?}", self.text()),
        );
    }

    /// Wait for spyc to have drawn `name` on its screen: after the
    /// alternate screen, so a mention before it (a list, a message) isn't
    /// taken for the frame.
    fn wait_drawn(&self, name: &str) {
        let mut patience = patience::Patience::new(format!("spyc to draw {name}"));
        loop {
            let text = self.text();
            if text
                .rfind(ALT_SCREEN)
                .is_some_and(|at| text[at..].contains(name))
            {
                return;
            }
            patience.tick(|| format!("never drew {name}; the terminal showed:\n{text:?}"));
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    fn type_keys(&self, keys: &[u8]) {
        let mut w = self.keys.lock().unwrap();
        w.write_all(keys).unwrap();
        w.flush().unwrap();
    }

    /// Wait for it to exit, and say how.
    fn exit(&mut self) -> portable_pty::ExitStatus {
        let mut patience = patience::Patience::new("spyc to exit");
        loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                self.read_to_the_end();
                return status;
            }
            patience.tick(|| format!("never exited; the terminal showed:\n{:?}", self.text()));
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// Quit the spyc it shows, as the user would.
    fn quit_spyc(&mut self) {
        let keys = Arc::clone(&self.keys);
        let seen = Arc::clone(&self.seen);
        let child = &mut self.child;
        let mut status = None;
        quit_with_q(
            "spyc quits when told to",
            |typed| {
                let mut w = keys.lock().unwrap();
                // A key racing the exit meets a closed pty: nothing to tell.
                let _ = w.write_all(typed).and_then(|()| w.flush());
            },
            || String::from_utf8_lossy(&seen.lock().unwrap()).contains(QUIT_ASKS),
            || {
                status = child.try_wait().unwrap();
                status.is_some()
            },
        );
        self.read_to_the_end();
        assert!(status.is_some_and(|s| s.success()), "{:?}", self.text());
    }
}

impl Drop for Attached {
    fn drop(&mut self) {
        let _ = self.child.kill();
    }
}

/// Whether the session's spyc is still running.
fn spyc_runs(jar: &Jar) -> bool {
    jar.described("program_pid")
        .and_then(|p| p.parse::<i32>().ok())
        .is_some_and(running::runs)
}

/// #1874: an attached terminal squeezed to every size from 0x0 to 4x12, one
/// at a time, past the 3x10 floor on both sides. The session's spyc hears
/// each size, draws for it and lives through it, and draws its frame again
/// once the terminal grows back.
#[test]
fn an_attached_session_lives_through_every_size_up_to_4x12() {
    let dirs = Dirs::new();
    let jar = session(&dirs, NAME);
    let mut term = Attached::start(&dirs, &["attach", NAME]);
    term.wait_drawn(NAME);
    let mut heard = 0;
    for rows in 0..=4u16 {
        for cols in 0..=12u16 {
            let printed = jar.printed();
            term.resize(rows, cols);
            let size = format!("{rows}x{cols}");
            eventually(&format!("the session to hear {size} and draw"), || {
                assert!(
                    spyc_runs(&jar),
                    "the session's spyc ended at {size}; the terminal showed:\n{:?}",
                    term.text()
                );
                jar.described("size").as_deref() == Some(size.as_str()) && jar.printed() > printed
            });
            heard += 1;
        }
    }
    assert_eq!(heard, 5 * 13, "every size from 0x0 to 4x12 was heard");
    let mark = term.text().len();
    term.resize(30, 100);
    patience::until_seen(
        "the frame drawn again at 30x100",
        Duration::from_millis(50),
        || term.text().get(mark..).is_some_and(|t| t.contains(NAME)),
        || format!("the terminal showed:\n{:?}", term.text().get(mark..)),
    );
    term.quit_spyc();
}

/// #1874: an attached session below the floor takes no key but detach. `Q Q`
/// and `:q` typed there quit nothing, and `^d` detaches, the session's spyc
/// running on.
#[test]
fn an_attached_session_below_the_floor_takes_only_detach() {
    let dirs = Dirs::new();
    let jar = session(&dirs, NAME);
    let mut term = Attached::start(&dirs, &["attach", NAME]);
    term.wait_drawn(NAME);
    let printed = jar.printed();
    term.resize(2, 9);
    eventually("the session to hear 2x9 and draw", || {
        jar.described("size").as_deref() == Some("2x9") && jar.printed() > printed
    });
    term.type_keys(b"QQ:q\ry\r\x04");
    let _ = term.exit();
    assert!(
        spyc_runs(&jar),
        "the keys typed below the floor ended the session's spyc: {:?}",
        term.text()
    );
}

#[test]
fn spyc_attach_shows_the_session_and_a_second_attach_takes_it_over() {
    let dirs = Dirs::new();
    let _jar = session(&dirs, NAME);

    let mut first = Attached::start(&dirs, &["attach", NAME]);
    first.wait_drawn(NAME);

    // Attached at a desk, then again from elsewhere: the second takes it.
    let mut second = Attached::start(&dirs, &["attach"]);
    second.wait_for("the takeover said", "taking it over");
    second.wait_drawn(NAME);
    let ended = first.exit();
    assert_eq!(ended.exit_code(), 128 + 15, "the first ended by SIGTERM");
    let shown = first.text();
    let last_frame = shown.rfind(NAME).unwrap();
    assert!(
        shown[last_frame..].contains("\x1b[?1049l"),
        "the first terminal left on spyc's screen: {:?}",
        &shown[last_frame..]
    );

    second.quit_spyc();
}

/// D3 of the 3.0 review: `spyc attach` looks at the session again after its
/// question and takes it over from the terminal attached then, not the one
/// attached when it asked, which may have gone and its pid with it.
#[test]
fn a_takeover_after_the_question_ends_the_client_attached_then() {
    let dirs = Dirs::new();
    let jar = session(&dirs, NAME);
    let _other = session(&dirs, OTHER);
    let mut desk = Attached::start(&dirs, &["attach", NAME]);
    desk.wait_drawn(NAME);
    let mut asking = Attached::start(&dirs, &["attach"]);
    asking.wait_for("the choice", "Attach to which?");
    let listed = asking.text();
    assert!(
        listed.contains(&format!("  1  {NAME}  (attached elsewhere)")),
        "{listed:?}"
    );

    // While it asks, another terminal takes the session from the desk.
    let mut elsewhere = Attached::start(&dirs, &["attach", NAME]);
    let _ = desk.exit();
    let pid = elsewhere.child.process_id().unwrap().to_string();
    eventually("the session's client is the one from elsewhere", || {
        jar.described("owner_pid").as_deref() == Some(pid.as_str())
    });

    asking.type_keys(b"1\r");
    asking.wait_drawn(NAME);
    let ended = elsewhere.exit();
    assert_eq!(
        ended.exit_code(),
        128 + 15,
        "the client attached then wasn't ended by SIGTERM"
    );
    asking.quit_spyc();
}

/// `^d` in a session reached by `spyc attach` ends the client: it attaches
/// again only to a jar that dropped it for silence, never one spyc detached.
#[test]
fn a_detach_in_spyc_ends_spyc_attach() {
    let dirs = Dirs::new();
    let _jar = session(&dirs, NAME);
    let mut term = Attached::start(&dirs, &["attach", NAME]);
    term.wait_drawn(NAME);
    term.type_keys(b"\x04");
    let status = term.exit();
    assert!(status.success(), "{:?}", term.text());
    assert!(
        term.text().ends_with("[detached]\r\n"),
        "the client didn't say it was detached: {:?}",
        term.text()
    );
}

/// Every session jar under `Dirs`, shut down when the test ends however it
/// ended: one a test made by detaching has no handle of its own.
struct EndSessions<'a>(&'a Dirs);

impl Drop for EndSessions<'_> {
    fn drop(&mut self) {
        let Ok(entries) = std::fs::read_dir(self.0.runtime.join("spyc/sessions")) else {
            return;
        };
        for path in entries.flatten().map(|e| e.path()) {
            if path.extension().is_some_and(|x| x == "sock") {
                let name = path.file_stem().unwrap().to_string_lossy().into_owned();
                let _ = Command::new(env!("CARGO_BIN_EXE_spyc"))
                    .args(["shutdown", "-y", &name])
                    .env_clear()
                    .env(test_jars::LIFELINE, test_jars::lifeline())
                    .envs(self.0.env())
                    .stdin(Stdio::null())
                    .fork_output();
            }
        }
    }
}

/// The first `^d` in a plain spyc frees the terminal as any other does: the
/// spyc it hands the session to runs on in its own jar with no terminal, and
/// `spyc attach` brings it back.
#[test]
fn the_first_detach_in_a_plain_spyc_frees_the_terminal() {
    let dirs = Dirs::new();
    let _sessions = EndSessions(&dirs);
    let mut plain = Attached::start(&dirs, &[]);
    plain.wait_drawn(&dirs.mark());
    plain.type_keys(b"\x04");
    let status = plain.exit();
    assert!(status.success(), "{:?}", plain.text());
    let sessions: Vec<PathBuf> = std::fs::read_dir(dirs.runtime.join("spyc/sessions"))
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "sock"))
        .collect();
    assert_eq!(sessions.len(), 1, "one session jar: {sessions:?}");
    let name = sessions[0]
        .file_stem()
        .unwrap()
        .to_string_lossy()
        .into_owned();
    assert!(
        plain.text().contains(&format!("spyc attach {name}")),
        "the terminal wasn't told how to come back: {:?}",
        plain.text()
    );

    let mut back = Attached::start(&dirs, &["attach", &name]);
    back.wait_drawn(&dirs.mark());
    back.quit_spyc();
}

/// The session jars' sockets in `dirs`.
fn session_sockets(dirs: &Dirs) -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = std::fs::read_dir(dirs.runtime.join("spyc/sessions"))
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "sock"))
        .collect();
    found.sort();
    found
}

/// Wait until `spyc` has exited or said `said`; whether it exited.
fn exited_or_said(spyc: &mut Attached, said: &str) -> bool {
    let seen = Arc::clone(&spyc.seen);
    let text = move || String::from_utf8_lossy(&seen.lock().unwrap()).into_owned();
    let child = &mut spyc.child;
    let mut exited = false;
    patience::until_seen(
        &format!("spyc to exit or say {said:?}"),
        Duration::from_millis(50),
        || {
            exited = child.try_wait().unwrap().is_some();
            exited || text().contains(said)
        },
        || format!("the terminal showed:\n{:?}", text()),
    );
    exited
}

/// #1742: two plain spycs going by one name, neither with a socket yet: the
/// first `^d` binds the name, and the second, refused that bind, detaches
/// under a name of its own rather than staying or sharing it.
#[test]
fn a_detach_whose_name_another_session_bound_detaches_under_another_name() {
    let dirs = Dirs::new();
    let _sessions = EndSessions(&dirs);
    let mut first = Attached::start(&dirs, &[]);
    let mut second = Attached::start(&dirs, &[]);
    first.wait_drawn(&dirs.mark());
    second.wait_drawn(&dirs.mark());
    for spyc in [&first, &second] {
        spyc.type_keys(b":name SAME_NAME\r");
        spyc.wait_for("the session to take the name", "session name: SAME_NAME");
    }
    first.type_keys(b"\x04");
    assert!(first.exit().success(), "{:?}", first.text());
    second.type_keys(b"\x04");
    let exited = exited_or_said(&mut second, "can't detach");
    assert!(exited, "the second spyc stayed: {:?}", second.text());
    assert!(second.exit().success(), "{:?}", second.text());
    let sockets = session_sockets(&dirs);
    assert_eq!(sockets.len(), 2, "a session jar each: {sockets:?}");
    let other = sockets
        .iter()
        .map(|s| s.file_stem().unwrap().to_string_lossy().into_owned())
        .find(|n| n != "SAME_NAME")
        .expect("the second session under a name of its own");
    assert!(
        second.text().contains(&format!("spyc attach {other}")),
        "the terminal wasn't told how to come back: {:?}",
        second.text()
    );
}

/// #1742, the refuter's second round: a `^d` that takes another name, its
/// own going by another running session, leaves that name's event log to
/// that session, and writes its own under the name it takes.
#[test]
fn a_detach_that_takes_another_name_leaves_the_names_log_to_its_session() {
    let dirs = Dirs::new();
    let _sessions = EndSessions(&dirs);
    let mut first = Attached::start(&dirs, &[]);
    let mut second = Attached::start(&dirs, &[]);
    first.wait_drawn(&dirs.mark());
    second.wait_drawn(&dirs.mark());
    let log = |name: &str| {
        std::fs::read_to_string(dirs.state.join(format!("spyc/events/{name}.log")))
            .unwrap_or_default()
    };
    // The second takes the name first. A session's log writer reads the
    // name's log back before it appends there, so once the second's note of
    // the name is in that log, what it read back holds none of the first's
    // lines: the first takes the name only then (#2150).
    second.type_keys(b":name SAME_NAME\r");
    second.wait_for(
        "the second session to take the name",
        "session name: SAME_NAME",
    );
    eventually("the second session's note of the name in its log", || {
        log("SAME_NAME").contains("session name: SAME_NAME")
    });
    first.type_keys(b":name SAME_NAME\r");
    first.wait_for(
        "the first session to take the name",
        "session name: SAME_NAME",
    );
    first.type_keys(b"\x04");
    assert!(first.exit().success(), "{:?}", first.text());
    second.type_keys(b"\x04");
    assert!(second.exit().success(), "{:?}", second.text());
    let other = session_sockets(&dirs)
        .iter()
        .map(|s| s.file_stem().unwrap().to_string_lossy().into_owned())
        .find(|n| n != "SAME_NAME")
        .expect("the second session under a name of its own");
    let first_said = "starting SAME_NAME's own jar";
    let second_said = format!("starting {other}'s own jar");
    assert!(
        log("SAME_NAME").contains(first_said),
        "the first session's log was taken: {:?}",
        log("SAME_NAME")
    );
    assert!(
        !log("SAME_NAME").contains(&second_said) && log(&other).contains(&second_said),
        "the second session's handover isn't in its own log: {:?}",
        log(&other)
    );
    assert!(
        !log(&other).contains(first_said),
        "the first session's lines carried into the second's: {:?}",
        log(&other)
    );
}

/// #2158: of two plain spycs that both took one name by `:name`, the one
/// that then takes another leaves the name's log to the one that stays, and
/// takes its own lines along, whichever of them went by the name first.
#[test]
fn a_session_leaving_a_shared_name_takes_only_its_own_events() {
    for first_leaves in [true, false] {
        let dirs = Dirs::new();
        let spycs = [Attached::start(&dirs, &[]), Attached::start(&dirs, &[])];
        let log = |name: &str| {
            std::fs::read_to_string(dirs.state.join(format!("spyc/events/{name}.log")))
                .unwrap_or_default()
        };
        for (n, spyc) in spycs.iter().enumerate() {
            spyc.wait_drawn(&dirs.mark());
            spyc.type_keys(b":name SAME_NAME\r");
            // Its note of the name is written once its writer has read the
            // name's log and brought its own lines there (#2150).
            eventually("the session's note of the name in its log", || {
                log("SAME_NAME").matches("session name: SAME_NAME").count() == n + 1
            });
        }
        // Each spyc's first event names its pid.
        let started = spycs.each_ref().map(|s| {
            let pid = s.child.process_id().expect("spyc's pid");
            format!("started, pid {pid}")
        });
        let both = log("SAME_NAME");
        assert!(
            started.iter().all(|s| both.contains(s.as_str())),
            "premise: both sessions' events are in the name's log: {both:?}"
        );
        let (leaver, stayer) = if first_leaves { (0, 1) } else { (1, 0) };
        spycs[leaver].type_keys(b":name OTHER_NAME\r");
        eventually("the leaving session's note of its new name", || {
            log("OTHER_NAME").contains("session name: OTHER_NAME")
        });
        let (same, other) = (log("SAME_NAME"), log("OTHER_NAME"));
        assert!(
            same.contains(&started[stayer]),
            "the session that stayed lost its log (first leaves: {first_leaves}): {same:?}"
        );
        assert!(
            other.contains(&started[leaver]) && !other.contains(&started[stayer]),
            "the leaving session's log isn't its own events alone: {other:?}"
        );
    }
}

/// #2158: a plain spyc never draws, at its launch, a name another running
/// spyc goes by, whether that one drew it too or took it by `:name`: when it
/// then takes a name by `:name`, the other's log stays the other's. A name
/// whose spyc was killed is drawn again.
#[test]
fn a_launch_draws_no_name_a_running_spyc_goes_by() {
    const FIRST: &str = "DRAWN_ONE";
    for by_name in [false, true] {
        let dirs = Dirs::new();
        let launched = |names: &str| {
            let spyc = Attached::start_env(&dirs, &[], &[("SPYC_DRAWN_NAMES", Path::new(names))]);
            spyc.wait_drawn(&dirs.mark());
            let pid = spyc.child.process_id().expect("spyc's pid");
            (spyc, format!("started, pid {pid}"))
        };
        let log = |name: &str| {
            std::fs::read_to_string(dirs.state.join(format!("spyc/events/{name}.log")))
                .unwrap_or_default()
        };
        let (mut first, first_started) = if by_name {
            let (spyc, started) = launched("DRAWN_ZERO");
            spyc.type_keys(b":name DRAWN_ONE\r");
            eventually("the first session's note of its name", || {
                log(FIRST).contains("session name: DRAWN_ONE")
            });
            (spyc, started)
        } else {
            launched(FIRST)
        };
        eventually("the first spyc's start in its log", || {
            log(FIRST).contains(&first_started)
        });

        let (second, second_started) = launched("DRAWN_ONE,DRAWN_TWO");
        second.type_keys(b":name LEFT_NAME\r");
        eventually("the second session's note of its new name", || {
            log("LEFT_NAME").contains("session name: LEFT_NAME")
        });
        let (one, left) = (log(FIRST), log("LEFT_NAME"));
        assert!(
            one.contains(&first_started) && !one.contains(&second_started),
            "the first session's log isn't its own (by :name: {by_name}): {one:?}"
        );
        assert!(
            left.contains(&second_started) && !left.contains(&first_started),
            "the second session's log isn't its own (by :name: {by_name}): {left:?}"
        );

        first.child.kill().expect("kill the first spyc");
        first.child.wait().expect("the first spyc's end");
        let (_third, third_started) = launched("DRAWN_ONE,DRAWN_THREE");
        eventually("a killed spyc's name drawn again", || {
            log(FIRST).contains(&third_started)
        });
    }
}

/// D2, as #1742 relies on it: a `^d` whose session jar can't be bound (the
/// sessions directory here takes no new socket) leaves spyc running, its
/// tab's program with it, and says why.
#[test]
fn a_detach_that_cant_bind_its_session_leaves_spyc_running_with_its_tabs() {
    use std::os::unix::fs::PermissionsExt;
    let dirs = Dirs::new();
    let _sessions = EndSessions(&dirs);
    std::fs::write(
        dirs.home.join(".spycrc.toml"),
        "[pane]\njars = true\ntabs = [\"cat\"]\n",
    )
    .unwrap();
    let mut plain = Attached::start(&dirs, &[]);
    plain.wait_drawn(&dirs.mark());
    let jars = dirs.runtime.join("spyc/jars");
    let tab_jars = || {
        std::fs::read_dir(&jars)
            .unwrap()
            .flatten()
            .filter(|e| e.path().extension().is_some_and(|x| x == "sock"))
            .count()
    };
    eventually("the tab's jar to run", || tab_jars() == 1);
    let sessions = dirs.runtime.join("spyc/sessions");
    std::fs::set_permissions(&sessions, std::fs::Permissions::from_mode(0o500)).unwrap();
    plain.type_keys(b"\x04");
    let exited = exited_or_said(&mut plain, "can't detach");
    std::fs::set_permissions(&sessions, std::fs::Permissions::from_mode(0o700)).unwrap();
    assert!(
        !exited,
        "spyc left with no session jar to hold its tabs: {:?}",
        plain.text()
    );
    assert_eq!(tab_jars(), 1, "the tab's jar went with the refused detach");
    assert!(session_sockets(&dirs).is_empty(), "a session jar runs");
    plain.quit_spyc();
}

#[test]
fn a_bare_spyc_attach_asks_which_of_several_sessions() {
    let dirs = Dirs::new();
    let _first = session(&dirs, NAME);
    let _second = session(&dirs, OTHER);

    let mut terminal = Attached::start(&dirs, &["attach"]);
    terminal.wait_for("the choice", "Attach to which?");
    let listed = terminal.text();
    assert!(
        listed.contains(&format!("  1  {NAME}")) && listed.contains(&format!("  2  {OTHER}")),
        "{listed:?}"
    );
    terminal.type_keys(b"2\r");
    terminal.wait_drawn(OTHER);
    terminal.quit_spyc();
}

/// #2286: with nothing to attach to and nothing saved, `spyc attach` says so
/// in plain words and how to get a session it could attach to.
#[test]
fn spyc_attach_says_what_runs_when_no_session_matches() {
    let dirs = Dirs::new();
    let attach = |args: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_spyc"))
            .args(args)
            .env_clear()
            .env(test_jars::LIFELINE, test_jars::lifeline())
            .envs(dirs.env())
            .stdin(Stdio::null())
            .fork_output()
            .unwrap();
        assert!(!out.status.success(), "{out:?}");
        String::from_utf8_lossy(&out.stderr).into_owned()
    };
    let said = attach(&["attach"]);
    assert!(
        said.contains("no session runs in the background")
            && said.contains("`spyc` starts one")
            && said.contains("`^d`")
            && !said.contains("spyc -r")
            && !said.contains("jar"),
        "{said}"
    );

    let _jar = session(&dirs, NAME);
    let said = attach(&["attach", "SAGE"]);
    assert!(
        said.contains("no session named SAGE") && said.contains(NAME),
        "{said}"
    );
}

/// #2273: a spyc that quits leaves no word that it restarts, which would
/// have `spyc attach` wait for it.
#[test]
fn a_spyc_that_quits_doesnt_say_it_restarts() {
    let dirs = Dirs::new();
    let mut plain = Attached::start(&dirs, &[]);
    let state = dirs.state.join("spyc");
    let own = plain.child.process_id().unwrap();
    eventually("spyc answers at its MCP socket", || {
        state.join(format!("mcp-{own}.sock")).exists()
    });
    plain.quit_spyc();
    let left: Vec<_> = std::fs::read_dir(&state)
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert!(!left.is_empty(), "premise: spyc's state is there");
    assert!(
        !left
            .iter()
            .any(|n| n.to_string_lossy().ends_with(".restarting")),
        "a spyc that quit says it restarts: {left:?}"
    );
}

/// What the jar at `socket` says of itself, for `key`.
fn described(socket: &Path, key: &str) -> Option<String> {
    spyc_jar::client::describe(socket)
        .ok()?
        .into_iter()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v)
}

/// A tab's jar, ended with its program however the test ended: a pane's jar
/// waits for an owner for ever, holding a PTY.
struct EndTabJar(PathBuf);

impl EndTabJar {
    fn end(&self) {
        let pid = |key| described(&self.0, key).and_then(|p| p.parse().ok());
        // By its pid as well as its group: a program its `pty-child` hasn't
        // yet made lead a group is in the jar's (#2201).
        if let Some(p) = pid("program_pid").and_then(rustix::process::Pid::from_raw) {
            let _ = rustix::process::kill_process_group(p, rustix::process::Signal::KILL);
            let _ = rustix::process::kill_process(p, rustix::process::Signal::KILL);
        }
        if let Some(jar) = pid("pid").and_then(rustix::process::Pid::from_raw) {
            let _ = rustix::process::kill_process(jar, rustix::process::Signal::KILL);
        }
    }
}

impl Drop for EndTabJar {
    fn drop(&mut self) {
        self.end();
    }
}

/// #1846: a spyc that wasn't in a jar of its own, gone while its tab's
/// program runs on in the tab's jar (its terminal quit), is brought back by
/// `spyc -r`, not `spyc attach`: a bare `spyc attach` says so. While that
/// spyc is only stopped, without the jar's token, and while another spyc owns
/// the jar, it names no `spyc -r`. Once the program has ended (its jar
/// lingering with the exit), and once the jar has ended too, as a reboot
/// leaves it, it names the session `spyc -r` restores (#2286), never saying
/// that its programs start afresh: the one whose exit its jar holds doesn't.
#[test]
fn spyc_attach_names_spyc_r_while_a_saved_sessions_tab_still_runs() {
    let dirs = Dirs::new();
    std::fs::write(
        dirs.home.join(".spycrc.toml"),
        "[pane]\njars = true\ntabs = [\"sh -c 'printf ready-mark; exec cat'\"]\n",
    )
    .unwrap();
    let mut plain = Attached::start(&dirs, &[]);
    let mut socket = None;
    eventually("the session records the tab's jar", || {
        socket = saved_sessions::saved_jar_socket(&dirs.state);
        socket.is_some()
    });
    let tab = EndTabJar(socket.expect("the wait saw it"));
    eventually("the tab's program runs in its jar", || {
        described(&tab.0, "program_pid").is_some()
    });
    let name = saved_sessions::saved_names(&dirs.state).remove(0);
    let attach = || {
        let out = Command::new(env!("CARGO_BIN_EXE_spyc"))
            .arg("attach")
            .env_clear()
            .env(test_jars::LIFELINE, test_jars::lifeline())
            .envs(dirs.env())
            .stdin(Stdio::null())
            .fork_output()
            .unwrap();
        assert!(!out.status.success(), "{out:?}");
        String::from_utf8_lossy(&out.stderr).into_owned()
    };
    // While its spyc runs, the session is that spyc's: `spyc -r` would only
    // copy it.
    let said = attach();
    assert!(
        said.contains("no session runs in the background") && !said.contains("spyc -r"),
        "it named `spyc -r` for a session whose spyc runs: {said}"
    );
    let spyc = plain
        .child
        .process_id()
        .and_then(|pid| rustix::process::Pid::from_raw(pid.try_into().unwrap()))
        .expect("the plain spyc's pid");
    // Stopped past its jar's deadline, the spyc no longer owns the jar, but
    // it still runs: the session is still that spyc's.
    rustix::process::kill_process(spyc, rustix::process::Signal::STOP).unwrap();
    eventually("the stopped spyc's jar has no owner", || {
        described(&tab.0, "owner").is_some_and(|o| o != "connected")
    });
    let said = attach();
    rustix::process::kill_process(spyc, rustix::process::Signal::CONT).unwrap();
    assert!(
        said.contains("no session runs in the background") && !said.contains("spyc -r"),
        "it named `spyc -r` for a session whose spyc is stopped, not gone: {said}"
    );
    rustix::process::kill_process(spyc, rustix::process::Signal::KILL).unwrap();
    plain.exit();
    assert!(
        described(&tab.0, "program_pid").is_some(),
        "premise: the tab's program outlived its spyc"
    );
    eventually("the jar's owner has gone", || {
        described(&tab.0, "owner").is_some_and(|o| o != "connected")
    });
    let said = attach();
    assert!(
        said.contains("no session runs in the background") && said.contains("spyc -r"),
        "it didn't say `spyc -r` brings the session back: {said}"
    );

    // Without the jar's token kept here, `spyc -r` couldn't take it back.
    let token = dirs
        .state
        .join("spyc/jar-tokens")
        .join(tab.0.file_stem().unwrap());
    let aside = token.with_extension("aside");
    std::fs::rename(&token, &aside).unwrap();
    let said = attach();
    std::fs::rename(&aside, &token).unwrap();
    assert!(
        said.contains("no session runs in the background") && !said.contains("spyc -r"),
        "it named `spyc -r` for a jar whose token isn't kept: {said}"
    );

    // Another spyc owns the jar (taken back from the jars no spyc owns):
    // `spyc -r` would leave the tab detached.
    let (owner, _) = connect_jar(&tab.0, Role::Owner, &std::fs::read(&token).unwrap());
    eventually("the jar has an owner", || {
        described(&tab.0, "owner").as_deref() == Some("connected")
    });
    let said = attach();
    drop(owner);
    assert!(
        said.contains("no session runs in the background") && !said.contains("spyc -r"),
        "it named `spyc -r` for a jar another spyc owns: {said}"
    );
    eventually("the jar's owner has gone", || {
        described(&tab.0, "owner").is_some_and(|o| o != "connected")
    });

    // Its program ended, the jar lingers with the exit: nothing runs.
    // By its pid, which reaches it however far its start has come, and its
    // group, which holds what it started once it leads one (#2264).
    let program: i32 = described(&tab.0, "program_pid").unwrap().parse().unwrap();
    let program = rustix::process::Pid::from_raw(program).unwrap();
    rustix::process::kill_process(program, rustix::process::Signal::KILL).unwrap();
    let _ = rustix::process::kill_process_group(program, rustix::process::Signal::KILL);
    eventually("the jar has its program's exit", || {
        described(&tab.0, "exit").is_some()
    });
    let restores = |said: &str| {
        said.contains("no session runs in the background")
            && said.contains(&format!("`spyc -r` restores the saved session {name}"))
            && !said.contains("afresh")
            && !said.contains("still")
    };
    let said = attach();
    assert!(
        restores(&said),
        "with the program ended it didn't say `spyc -r` restores the session: {said}"
    );

    tab.end();
    eventually("the tab's jar has ended", || {
        !spyc_jar::client::answers_now(&tab.0)
            && spyc_jar::lock::state(&tab.0) != spyc_jar::lock::LockState::Held
    });
    let said = attach();
    assert!(
        restores(&said),
        "with the tab's jar gone it didn't say `spyc -r` restores the session: {said}"
    );
}

/// A session whose token is gone while it runs, as one that quits deletes it
/// before it ends: `spyc attach` says it may be quitting and what to do.
#[test]
fn spyc_attach_says_a_session_without_a_token_may_be_quitting() {
    let dirs = Dirs::new();
    let _jar = session(&dirs, NAME);
    let socket = session_socket(&dirs, NAME);
    let token = (dirs.state.join("spyc/jar-tokens")).join(socket.file_stem().unwrap());
    std::fs::remove_file(&token).expect("premise: the session's token is kept there");
    let out = Command::new(env!("CARGO_BIN_EXE_spyc"))
        .arg("attach")
        .env_clear()
        .env(test_jars::LIFELINE, test_jars::lifeline())
        .envs(dirs.env())
        .stdin(Stdio::null())
        .fork_output()
        .unwrap();
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success(), "{out:?}");
    assert!(
        said.contains("is quitting, or its token was deleted")
            && said.contains("again in a moment"),
        "{said}"
    );
}

/// `spyc attach` from inside spyc, a pane or a shell a spyc started, would
/// show the session inside itself: it refuses, unless forced. A jar long gone
/// says nothing.
#[test]
fn spyc_attach_from_inside_spyc_is_refused_unless_forced() {
    let dirs = Dirs::new();
    let _jar = session(&dirs, NAME);
    let live = session_socket(&dirs, NAME);
    let gone = dirs.runtime.join("spyc/jars/gone.sock");
    let attach = |inside: (&str, &std::ffi::OsStr), args: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_spyc"))
            .args(args)
            .env_clear()
            .env(test_jars::LIFELINE, test_jars::lifeline())
            .envs(dirs.env())
            .env(inside.0, inside.1)
            .stdin(Stdio::null())
            .fork_output()
            .unwrap();
        assert!(!out.status.success(), "{out:?}");
        String::from_utf8_lossy(&out.stderr).into_owned()
    };
    let pane = ("SPYC_PANE_ID", std::ffi::OsStr::new("a-pane"));
    let said = attach(pane, &["attach", NAME]);
    assert!(
        said.contains("runs in a spyc pane") && said.contains("--force"),
        "{said}"
    );
    let said = attach(("SPYC_JAR_SOCKET", live.as_os_str()), &["attach", NAME]);
    assert!(said.contains("runs in a spyc jar"), "{said}");
    // Past the check, to a session that doesn't run.
    let said = attach(pane, &["attach", "--force", "SAGE"]);
    assert!(said.contains("no session named SAGE"), "{said}");
    let said = attach(("SPYC_JAR_SOCKET", gone.as_os_str()), &["attach", "SAGE"]);
    assert!(said.contains("no session named SAGE"), "{said}");
}

#[test]
fn each_terminal_that_attaches_to_spycs_own_jar_is_set_up_probed_and_drawn_on() {
    let dirs = Dirs::new();
    let jar = Jar::start(
        &dirs,
        dirs.runtime
            .join("spyc/sessions")
            .join(format!("{NAME}.sock")),
    );
    jar.wait_for_spyc();

    // A terminal with the kitty keyboard protocol.
    let first = Terminal::attach(&jar, (30, 100), KITTY);
    first.wait_for("the session's name drawn", NAME);
    let drawn = before(&first.text(), NAME).to_string();
    for (what, sequence) in [
        ("the alternate screen", ALT_SCREEN),
        ("bracketed paste", BRACKETED_PASTE),
        ("the keyboard probe", KEYBOARD_PROBE),
        ("the image probe", IMAGE_PROBE),
        ("the kitty keyboard flag", KITTY_PUSH),
    ] {
        assert!(
            drawn.contains(sequence),
            "{what} not set before the first frame: {drawn:?}; queries answered: {:?}",
            first.answered()
        );
    }
    first.close();
    // Spyc says the terminal has gone once it knows: what it drew until then
    // went to that terminal, and the offset below is after all of it.
    let log = dirs.state.join(format!("spyc/events/{NAME}.log"));
    eventually("spyc notes the first terminal gone", || {
        std::fs::read_to_string(&log).is_ok_and(|l| l.contains("terminal detached"))
    });

    // With no terminal attached, spyc has something new to show and draws
    // none of it: what it printed meanwhile is sent to the next terminal,
    // and none of that is the new file.
    let detached_at = jar.printed();
    std::fs::write(dirs.project.join("detached-marker"), "").unwrap();
    eventually("spyc sees the new file", || {
        dirs.context_shows("detached-marker")
    });

    // Another, smaller, without it.
    let second = Terminal::attach_from(&jar, Some(detached_at), (20, 70), PLAIN);
    second.wait_for("the session's name drawn again", NAME);
    let drawn = before(&second.text(), NAME).to_string();
    for (what, sequence) in [
        ("the alternate screen", ALT_SCREEN),
        ("bracketed paste", BRACKETED_PASTE),
        ("the keyboard probe", KEYBOARD_PROBE),
        ("the image probe", IMAGE_PROBE),
    ] {
        assert!(
            drawn.contains(sequence),
            "{what} not set again before the frame: {drawn:?}"
        );
    }
    assert!(
        !drawn.contains(KITTY_PUSH),
        "the kitty keyboard flag pushed on a terminal without it: {drawn:?}"
    );
    assert!(
        before(&second.text(), "detached-marker").contains(ALT_SCREEN),
        "drawn with no terminal attached: {:?}",
        second.text()
    );

    // Keys reach spyc after the probe: none were taken by it.
    quit_with_q(
        "spyc quits when told to",
        |typed| second.type_keys(typed),
        || second.text().contains(QUIT_ASKS),
        || *second.exited.lock().unwrap(),
    );
}

/// D1 of the 3.0 review, in the session's own jar (#1328's rename): `:name`
/// refuses a name whose socket couldn't be bound, though this jar keeps its
/// own socket, since the name is the next jar's address after `spyc -r`.
#[test]
fn a_name_too_long_for_a_socket_is_refused_in_the_sessions_own_jar() {
    let dirs = Dirs::new();
    let jar = session(&dirs, NAME);
    let term = Terminal::attach(&jar, (30, 100), KITTY);
    term.wait_for("the session's name drawn", NAME);
    let log = dirs.state.join(format!("spyc/events/{NAME}.log"));
    let logged = |needle: &str| std::fs::read_to_string(&log).is_ok_and(|l| l.contains(needle));
    term.type_keys(format!(":name {}\r", "A".repeat(120)).as_bytes());
    eventually("spyc refuses the name", || logged("too long"));
    assert!(
        !session_socket(&dirs, NAME).with_extension("name").exists(),
        "the name was written beside the socket"
    );
    assert!(
        !dirs.state.join("spyc/session-names").join(NAME).exists(),
        "the name was kept under spyc's state"
    );
    quit_with_q(
        "spyc quits when told to",
        |typed| term.type_keys(typed),
        || term.text().contains(QUIT_ASKS),
        || *term.exited.lock().unwrap(),
    );
}

/// The session's event log says why each terminal left spyc's own jar: one
/// whose connection closed, one that went silent past the jar's deadline, and
/// one spyc detached, which says nothing more.
#[test]
fn the_event_log_says_why_a_terminal_left() {
    /// How long a terminal may be silent before the jar drops it.
    const DEADLINE: Duration = Duration::from_secs(2);
    let dirs = Dirs::new();
    let jar = Jar::start_with(
        &dirs,
        dirs.runtime
            .join("spyc/sessions")
            .join(format!("{NAME}.sock")),
        &["--deadline-ms", &DEADLINE.as_millis().to_string()],
    );
    jar.wait_for_spyc();
    let log = dirs.state.join(format!("spyc/events/{NAME}.log"));
    let detaches = || {
        std::fs::read_to_string(&log)
            .unwrap_or_default()
            .lines()
            // What happened, before the tab that leads its place and ids.
            .map(|l| l.split('\t').next().unwrap_or(l))
            .filter(|l| l.contains("terminal detached"))
            .map(|l| l.split_once("terminal detached").unwrap().1.to_string())
            .collect::<Vec<_>>()
    };
    let next_detach = |seen: usize| {
        let mut patience =
            patience::Patience::new("the wait in the_event_log_says_why_a_terminal_left");
        loop {
            if let Some(line) = detaches().get(seen) {
                return line.clone();
            }
            patience.tick(|| {
                format!(
                    "no detach noted after {seen}: {:?}",
                    std::fs::read_to_string(&log)
                )
            });
            std::thread::sleep(Duration::from_millis(50));
        }
    };

    let closing = Terminal::attach(&jar, (30, 100), PLAIN);
    let pings = closing.pinging();
    // It stays past the jar's deadline, as on a loaded machine.
    std::thread::sleep(DEADLINE + Duration::from_secs(1));
    closing.wait_for("the session drawn", NAME);
    closing.close();
    drop(pings);
    assert_eq!(next_detach(0), ", its connection closed: spyc runs on");

    // Drawn on, then nothing from it.
    let silent = Terminal::attach(&jar, (30, 100), PLAIN);
    let pings = silent.pinging();
    silent.wait_for("the session drawn again", NAME);
    drop(pings);
    assert_eq!(
        next_detach(1),
        ", silent past the jar's deadline: spyc runs on"
    );
    assert_eq!(jar.described("owner_left").as_deref(), Some("silent"));

    let detached = Terminal::attach(&jar, (30, 100), PLAIN);
    let _pings = detached.pinging();
    detached.wait_for("the session drawn a third time", NAME);
    detached.type_keys(b"\x04");
    assert_eq!(next_detach(2), ": spyc runs on");
    eventually("the jar says spyc detached it", || {
        jar.described("owner_left").as_deref() == Some("detached")
    });
}

/// Wait until a pane jar's spyc is ready for a terminal to attach: its first
/// frame, which shows the test's directory, is in the jar's log.
fn ready_to_attach(jar: &Jar, dirs: &Dirs) {
    patience::until_seen(
        "spyc's first frame",
        Duration::from_millis(50),
        || jar.log_text().contains(&dirs.mark()),
        || format!("spyc printed {:?}", jar.log_text()),
    );
}

/// Issue #1563: a pane jar's spyc has drawn its first frame before a test's
/// terminal attaches, so its setup (its probes, the keyboard push) went to the
/// jar's log, not to that terminal. A plain spyc prints its alternate screen,
/// then probes and waits for answers, then draws: printing anything isn't
/// being ready.
#[test]
fn a_pane_jars_spyc_has_drawn_before_a_terminal_attaches() {
    let dirs = Dirs::new();
    let jar = Jar::start(&dirs, dirs.runtime.join("spyc/jars/0123456789abcdef.sock"));
    ready_to_attach(&jar, &dirs);
    let printed = jar.log_text();
    assert!(
        printed.contains(&dirs.mark()),
        "a terminal would attach before spyc drew: {printed:?}"
    );
}

#[test]
fn a_spyc_in_a_panes_jar_takes_it_for_a_panes_not_its_own() {
    let dirs = Dirs::new();
    let jar = Jar::start(&dirs, dirs.runtime.join("spyc/jars/0123456789abcdef.sock"));
    ready_to_attach(&jar, &dirs);

    let terminal = Terminal::attach(&jar, (30, 100), KITTY);
    // A plain spyc redraws for the new size, setting nothing up again.
    terminal.wait_for("spyc drawn at the new size", &dirs.mark());
    let drawn = before(&terminal.text(), &dirs.mark()).to_string();
    assert!(
        !drawn.contains(ALT_SCREEN) && !drawn.contains(KEYBOARD_PROBE),
        "a pane's jar taken for spyc's own: {drawn:?}"
    );
    assert!(
        !terminal.text().contains(NAME),
        "named after a jar that isn't its own"
    );
}

/// Where `spyc attach` finds a session's token (`keep_token`).
fn token_file(dirs: &Dirs, name: &str) -> PathBuf {
    dirs.state.join("spyc/jar-tokens").join(name)
}

/// A session shut down forgets its token (the 3.0 review, E7): once
/// `spyc shutdown` has seen it end, no token file is left for it.
#[test]
fn a_session_shut_down_forgets_its_token() {
    let dirs = Dirs::new();
    let jar = session(&dirs, NAME);
    assert!(
        token_file(&dirs, NAME).exists(),
        "premise: the session's token is kept"
    );
    // The socket file is there before spyc listens on it, and `spyc shutdown`
    // connects once: wait until it accepts.
    let spyc = jar.described("program_pid").expect("the session's spyc");
    let mcp = dirs.state.join(format!("spyc/mcp-{spyc}.sock"));
    eventually("spyc's MCP socket accepts", || {
        std::os::unix::net::UnixStream::connect(&mcp).is_ok()
    });
    let out = Command::new(env!("CARGO_BIN_EXE_spyc"))
        .args(["shutdown", NAME, "-y"])
        .env_clear()
        .env(test_jars::LIFELINE, test_jars::lifeline())
        .envs(dirs.env())
        .stdin(Stdio::null())
        .fork_output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    assert!(
        !token_file(&dirs, NAME).exists(),
        "the ended session's token is still kept"
    );
}

/// A running session whose jar keeps its spyc's exit until an owner collects
/// it, however long that takes: such a jar ends only once someone does.
/// `extra` is added to the jar's environment.
fn session_kept_until_collected(dirs: &Dirs, extra: &[(&str, &Path)]) -> Jar {
    let socket = session_socket(dirs, NAME);
    let linger = Some(spyc_jar::cli::UNTIL_READ);
    let jar = Jar::start_lingering(dirs, socket, &[], extra, linger);
    keep_token(dirs, NAME);
    jar.wait_for_spyc();
    let spyc = spyc_of(&jar);
    let mcp = dirs.state.join(format!("spyc/mcp-{spyc}.sock"));
    eventually("spyc's MCP socket accepts", || {
        std::os::unix::net::UnixStream::connect(&mcp).is_ok()
    });
    jar
}

/// `spyc shutdown NAME -y`, which must succeed: what it said.
fn shut_down(dirs: &Dirs) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_spyc"))
        .args(["shutdown", NAME, "-y"])
        .env_clear()
        .env(test_jars::LIFELINE, test_jars::lifeline())
        .envs(dirs.env())
        .stdin(Stdio::null())
        .fork_output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    String::from_utf8_lossy(&out.stderr).into_owned()
}

/// Whether no jar holds the session's name: a jar that ends removes its lock
/// file, and one killed leaves it free.
fn name_is_free(jar: &Jar) -> bool {
    spyc_jar::lock::state(&jar.socket) != spyc_jar::lock::LockState::Held
}

/// #2195: a session shut down leaves its name free. Its jar ends with it,
/// rather than hold the name for as long as it keeps an exit no one comes
/// for, which would send the next session of that name to another. When
/// `spyc shutdown` returns the name is free, or it says the jar holds it
/// yet.
#[test]
fn a_session_shut_down_lets_its_name_go() {
    let dirs = Dirs::new();
    let jar = session_kept_until_collected(&dirs, &[]);
    assert!(!name_is_free(&jar), "premise: its jar holds the name");
    let said = shut_down(&dirs);
    assert!(
        name_is_free(&jar) || said.contains("still holds the name"),
        "the session's jar holds its name past the shutdown, and nothing says so: {said}"
    );
    eventually("the ended session's jar lets its name go", || {
        name_is_free(&jar)
    });
}

/// #2195: `spyc shutdown` never says the name is free while the jar holds it.
/// The jar here has heard that its exit was collected, and stands before it
/// acts on that (a debug build's `exit-ack-heard` pause point).
#[test]
fn a_shutdown_whose_jar_hasnt_ended_says_it_holds_the_name() {
    let dirs = Dirs::new();
    let pause = dirs.root.path().join("pause");
    std::fs::create_dir(&pause).unwrap();
    let fifo = pause.join("exit-ack-heard");
    let made = Command::new("mkfifo").arg(&fifo).fork_status().unwrap();
    assert!(made.success(), "mkfifo");
    let jar = session_kept_until_collected(
        &dirs,
        &[
            ("SPYC_JAR_PAUSE", Path::new("exit-ack-heard")),
            ("SPYC_JAR_PAUSE_DIR", &pause),
        ],
    );
    let said = shut_down(&dirs);
    assert!(!name_is_free(&jar), "premise: its jar stands at the point");
    assert!(
        said.contains("still holds the name"),
        "its jar holds the name, and nothing says so: {said}"
    );
    let gate = spyc_jar::pause::Gate::open_now(&fifo).expect("the jar at the point");
    drop(gate);
    eventually("the ended session's jar lets its name go", || {
        name_is_free(&jar)
    });
}

/// #2195: a session shut down with a terminal attached lets its name go too:
/// that terminal owns the jar, and collects the exit itself.
#[test]
fn a_session_shut_down_under_a_terminal_lets_its_name_go() {
    let dirs = Dirs::new();
    let jar = session_kept_until_collected(&dirs, &[]);
    let mut term = Attached::start(&dirs, &["attach", NAME]);
    term.wait_drawn(NAME);
    let said = shut_down(&dirs);
    assert!(said.contains("has shut down"), "{said}");
    let status = term.exit();
    assert!(
        status.success(),
        "the terminal didn't end with its session: {status:?}, {:?}",
        term.text()
    );
    patience::until_seen(
        "the ended session's jar lets its name go",
        Duration::from_millis(50),
        || name_is_free(&jar),
        || {
            let jar = spyc_jar::client::describe(&jar.socket);
            format!(
                "the jar says {jar:?}; the terminal showed {:?}",
                term.text()
            )
        },
    );
}

/// A session quit from the terminal attached to it forgets its token.
#[test]
fn a_session_quit_from_its_terminal_forgets_its_token() {
    let dirs = Dirs::new();
    let _jar = session(&dirs, NAME);
    let mut term = Attached::start(&dirs, &["attach", NAME]);
    term.wait_drawn(NAME);
    term.quit_spyc();
    assert!(
        !token_file(&dirs, NAME).exists(),
        "the ended session's token is still kept"
    );
}

/// A session quit from a terminal that isn't `spyc attach` (a raw client of
/// its jar) forgets its token by its own spyc, as it quits for good.
#[test]
fn a_session_quit_by_its_own_spyc_forgets_its_token() {
    let dirs = Dirs::new();
    let jar = session(&dirs, NAME);
    let terminal = Terminal::attach(&jar, (30, 100), PLAIN);
    terminal.wait_for("the session drawn", NAME);
    quit_with_q(
        "spyc quits when told to",
        |keys| terminal.type_keys(keys),
        || terminal.text().contains(QUIT_ASKS),
        || jar.described("exit").is_some() || !jar.socket.exists(),
    );
    assert!(
        !token_file(&dirs, NAME).exists(),
        "the ended session's token is still kept"
    );
}

/// A session whose spyc died while a terminal was attached forgets its token
/// once that terminal's `spyc attach` learns its jar holds only the exit.
#[test]
fn a_session_whose_spyc_died_forgets_its_token_through_its_terminal() {
    let dirs = Dirs::new();
    let jar = session(&dirs, NAME);
    let mut term = Attached::start(&dirs, &["attach", NAME]);
    term.wait_drawn(NAME);
    let spyc = jar
        .described("program_pid")
        .and_then(|p| p.parse().ok())
        .and_then(rustix::process::Pid::from_raw)
        .expect("the session's spyc");
    rustix::process::kill_process(spyc, rustix::process::Signal::KILL).unwrap();
    term.exit();
    assert!(
        !token_file(&dirs, NAME).exists(),
        "the ended session's token is still kept"
    );
}

/// Make `dir` open to everyone, as a directory another user made first
/// under `/tmp/spyc-<uid>` would be.
fn open_to_others(dir: &Path) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o777)).unwrap();
}

/// `spyc attach` trusts no sessions directory another user could have made
/// or can write in (the 3.0 review, E2, and its addendum's P3-9): it says
/// why and attaches to nothing, so no token and no key leaves this user, and
/// it signals no pid it read there. The session here has a client attached,
/// whose pid its jar names, as a planted socket names a pid of its choosing:
/// that client must not be ended.
#[test]
fn spyc_attach_refuses_a_sessions_directory_open_to_others() {
    let dirs = Dirs::new();
    let _jar = session(&dirs, NAME);
    let mut first = Attached::start(&dirs, &["attach", NAME]);
    first.wait_drawn(NAME);
    open_to_others(&dirs.runtime.join("spyc/sessions"));
    let mut term = Attached::start(&dirs, &["attach", NAME]);
    let mut patience = patience::Patience::new(
        "the wait in spyc_attach_refuses_a_sessions_directory_open_to_others",
    );
    let status = loop {
        if let Some(ended) = first.child.try_wait().unwrap() {
            panic!(
                "the client named by a socket in a directory open to others was ended: {ended:?}; \
                 the second attach showed {:?}",
                term.text()
            );
        }
        if let Some(status) = term.child.try_wait().unwrap() {
            term.read_to_the_end();
            break status;
        }
        patience.tick(|| format!("the second attach never ended: {:?}", term.text()));
        std::thread::sleep(Duration::from_millis(50));
    };
    assert!(!status.success(), "{:?}", term.text());
    assert!(term.text().contains("open to others"), "{:?}", term.text());
    assert!(
        first.child.try_wait().unwrap().is_none(),
        "the client attached before was ended"
    );
}

/// `spyc shutdown` asks no spyc named by a socket in a sessions directory
/// open to others (the 3.0 review, E2).
#[test]
fn spyc_shutdown_refuses_a_sessions_directory_open_to_others() {
    let dirs = Dirs::new();
    let jar = session(&dirs, NAME);
    open_to_others(&dirs.runtime.join("spyc/sessions"));
    let out = Command::new(env!("CARGO_BIN_EXE_spyc"))
        .args(["shutdown", NAME, "-y"])
        .env_clear()
        .env(test_jars::LIFELINE, test_jars::lifeline())
        .envs(dirs.env())
        .stdin(Stdio::null())
        .fork_output()
        .unwrap();
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success(), "{out:?}");
    assert!(said.contains("open to others"), "{said}");
    assert_eq!(jar.described("exit"), None, "the session ended");
}

/// `spyc --jars` lists no jar from a directory open to others, and says
/// why (the 3.0 review, E2).
#[test]
fn spyc_jars_refuses_a_directory_open_to_others() {
    let dirs = Dirs::new();
    let jar = Jar::start(&dirs, dirs.runtime.join("spyc/jars/0123456789abcdef.sock"));
    jar.wait_for_spyc();
    open_to_others(&dirs.runtime.join("spyc/jars"));
    let out = Command::new(env!("CARGO_BIN_EXE_spyc"))
        .arg("--jars")
        .env_clear()
        .env(test_jars::LIFELINE, test_jars::lifeline())
        .envs(dirs.env())
        .stdin(Stdio::null())
        .fork_output()
        .unwrap();
    let said = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(said.contains("open to others"), "{said}");
    assert!(!said.contains("0123456789abcdef"), "a jar listed: {said}");
}

/// Send the spyc of `pid` `method` with `params` on its MCP socket, as
/// another process of this user's can: its reply, for a request.
fn ask_spyc(
    dirs: &Dirs,
    pid: u32,
    method: &str,
    params: serde_json::Value,
    request: bool,
) -> Option<serde_json::Value> {
    use std::io::{BufRead, Read};
    let sock = dirs.state.join(format!("spyc/mcp-{pid}.sock"));
    // The socket file is there before spyc listens on it: connect until it
    // accepts.
    let mut stream = None;
    eventually("spyc's MCP socket accepts", || {
        stream = std::os::unix::net::UnixStream::connect(&sock).ok();
        stream.is_some()
    });
    let mut stream = stream.expect("connected");
    stream.set_read_timeout(Some(patience::HANG_GUARD)).unwrap();
    spyc_jar::patience::install_hang_sampler();
    let mut msg = serde_json::json!({ "jsonrpc": "2.0", "method": method, "params": params });
    if request {
        msg["id"] = serde_json::json!(1);
    }
    let body = msg.to_string();
    write!(stream, "Content-Length: {}\r\n\r\n{body}", body.len()).unwrap();
    if !request {
        return None;
    }
    let mut reader = std::io::BufReader::new(stream);
    let mut len = 0;
    loop {
        let mut line = String::new();
        reader.read_line(&mut line).unwrap_or_else(|e| {
            panic!(
                "hang guard, not a verdict: spyc's reply, read under it ({:?}): {e}",
                patience::HANG_GUARD
            )
        });
        let line = line.trim();
        if line.is_empty() {
            break;
        }
        if let Some(n) = line.strip_prefix("Content-Length:") {
            len = n.trim().parse().unwrap();
        }
    }
    let mut reply = vec![0; len];
    reader.read_exact(&mut reply).unwrap_or_else(|e| {
        panic!(
            "hang guard, not a verdict: spyc's reply, read under it ({:?}): {e}",
            patience::HANG_GUARD
        )
    });
    Some(serde_json::from_slice(&reply).unwrap())
}

/// The pid of the spyc a session's jar runs.
fn spyc_of(jar: &Jar) -> u32 {
    jar.described("program_pid")
        .and_then(|p| p.parse().ok())
        .expect("the session's spyc")
}

/// The session's token, as `spyc attach` and `spyc shutdown` read it.
fn token_text() -> String {
    String::from_utf8(TOKEN.to_vec()).unwrap()
}

/// `spyc/shutdown` ends a session only with the session's token (the 3.0
/// review, E1): any process of this user's reaches spyc's MCP socket, and
/// one request would otherwise end spyc and every tab.
#[test]
fn a_shutdown_without_the_sessions_token_is_refused() {
    let dirs = Dirs::new();
    let jar = session(&dirs, NAME);
    let spyc = spyc_of(&jar);
    for params in [
        serde_json::json!({}),
        serde_json::json!({ "token": "not-the-token" }),
    ] {
        let reply = ask_spyc(&dirs, spyc, "spyc/shutdown", params.clone(), true).unwrap();
        assert!(
            reply["error"]["message"]
                .as_str()
                .is_some_and(|m| m.contains("token")),
            "{params}: {reply}"
        );
    }
    assert_eq!(jar.described("exit"), None, "the session ended");
    let reply = ask_spyc(
        &dirs,
        spyc,
        "spyc/shutdown",
        serde_json::json!({ "token": token_text() }),
        true,
    )
    .unwrap();
    assert_eq!(reply["result"], serde_json::json!({}), "{reply}");
    eventually("the session ends", || jar.described("exit").is_some());
}

/// `spyc/release` lets a session go only with the session's token (E1).
#[test]
fn a_release_without_the_sessions_token_is_refused() {
    let dirs = Dirs::new();
    let jar = session(&dirs, NAME);
    let reply = ask_spyc(
        &dirs,
        spyc_of(&jar),
        "spyc/release",
        serde_json::json!({}),
        true,
    )
    .unwrap();
    assert!(
        reply["error"]["message"]
            .as_str()
            .is_some_and(|m| m.contains("token")),
        "{reply}"
    );
    assert_eq!(jar.described("exit"), None, "the session ended");
}

/// `spyc/upgrade` is acted on only with the session's token (E1), and is
/// answered either way (H7): without the token, refused for it; with it, by
/// what `:upgrade` needs, here a newer spyc this test never installs.
#[test]
fn an_upgrade_without_the_sessions_token_is_refused() {
    let dirs = Dirs::new();
    let jar = session(&dirs, NAME);
    let reply = ask_spyc(
        &dirs,
        spyc_of(&jar),
        "spyc/upgrade",
        serde_json::json!({}),
        true,
    )
    .unwrap();
    let why = reply["error"]["message"].as_str().unwrap_or("");
    assert!(
        why.contains("token") && !why.contains("no newer spyc"),
        "{reply}"
    );
    let reply = ask_spyc(
        &dirs,
        spyc_of(&jar),
        "spyc/upgrade",
        serde_json::json!({ "token": token_text() }),
        true,
    )
    .unwrap();
    let why = reply["error"]["message"].as_str().unwrap_or("");
    assert!(why.contains("no newer spyc"), "{reply}");
}

/// A spyc that runs in no session jar of its own takes no control request,
/// whatever it carries (E1).
#[test]
fn a_spyc_outside_a_session_jar_takes_no_control_request() {
    let dirs = Dirs::new();
    let mut plain = Attached::start(&dirs, &[]);
    plain.wait_drawn(&dirs.mark());
    let pid = plain.child.process_id().expect("spyc's pid");
    let reply = ask_spyc(
        &dirs,
        pid,
        "spyc/shutdown",
        serde_json::json!({ "token": token_text() }),
        true,
    )
    .unwrap();
    assert!(
        reply["error"]["message"]
            .as_str()
            .is_some_and(|m| m.contains("no session jar")),
        "{reply}"
    );
    plain.quit_spyc();
}

/// A control request is checked against the session jar's own token, never
/// the token file (the 3.0 review's refuter on E1): a token written into the
/// file by another process of the user's opens nothing. The file is
/// `spyc attach`'s only copy, so it locks the user out of attaching
/// (SECURITY.md says how to get back in); the session runs on.
#[test]
fn a_token_written_into_the_token_file_is_refused() {
    let dirs = Dirs::new();
    let jar = session(&dirs, NAME);
    let file = dirs.state.join("spyc/jar-tokens").join(NAME);
    std::fs::write(&file, "forged-token-written-by-another-process").unwrap();
    let reply = ask_spyc(
        &dirs,
        spyc_of(&jar),
        "spyc/shutdown",
        serde_json::json!({ "token": "forged-token-written-by-another-process" }),
        true,
    )
    .unwrap();
    assert!(
        reply["error"]["message"]
            .as_str()
            .is_some_and(|m| m.contains("token")),
        "a forged token was accepted: {reply}"
    );
    assert_eq!(jar.described("exit"), None, "the session ended");
    let mut term = Attached::start(&dirs, &["attach", NAME]);
    let status = term.exit();
    assert!(!status.success(), "attached with the rewritten file");
    assert!(term.text().contains("wrong token"), "{:?}", term.text());
    assert_eq!(jar.described("exit"), None, "the session ended");
}

/// The session jar is asked as a reader, which a terminal attached as its
/// owner doesn't keep out: a control request with the right token is taken
/// while a terminal is attached, and the terminal stays (the refuter on E1,
/// whose mutation asking as the owner passed every other test).
#[test]
fn a_control_request_with_the_token_is_taken_while_a_terminal_is_attached() {
    let dirs = Dirs::new();
    let jar = session(&dirs, NAME);
    let mut term = Attached::start(&dirs, &["attach", NAME]);
    term.wait_drawn(NAME);
    let reply = ask_spyc(
        &dirs,
        spyc_of(&jar),
        "spyc/upgrade",
        serde_json::json!({ "token": token_text() }),
        true,
    )
    .unwrap();
    let why = reply["error"]["message"].as_str().unwrap_or("");
    assert!(why.contains("no newer spyc"), "{reply}");
    assert!(
        term.child.try_wait().unwrap().is_none(),
        "the attached terminal was let go: {:?}",
        term.text()
    );
    term.quit_spyc();
}

/// An empty token and a part of the right one are refused, as the jar
/// refuses them: the comparison checks the length.
#[test]
fn an_empty_or_partial_token_is_refused() {
    let dirs = Dirs::new();
    let jar = session(&dirs, NAME);
    let partial = String::from_utf8(TOKEN[..TOKEN.len() / 2].to_vec()).unwrap();
    for token in [String::new(), partial] {
        let reply = ask_spyc(
            &dirs,
            spyc_of(&jar),
            "spyc/shutdown",
            serde_json::json!({ "token": token }),
            true,
        )
        .unwrap();
        assert!(
            reply["error"]["message"]
                .as_str()
                .is_some_and(|m| m.contains("token")),
            "{token:?} accepted: {reply}"
        );
    }
    assert_eq!(jar.described("exit"), None, "the session ended");
}

/// `spyc shutdown` from inside spyc, a pane or a shell a spyc started,
/// refuses as `spyc attach` does (the owner's word on the refuter's E1
/// finding): it says why, and that a terminal outside spyc can run it. The
/// session runs on.
#[test]
fn spyc_shutdown_from_inside_spyc_is_refused() {
    let dirs = Dirs::new();
    let jar = session(&dirs, NAME);
    let out = Command::new(env!("CARGO_BIN_EXE_spyc"))
        .args(["shutdown", NAME, "-y"])
        .env_clear()
        .env(test_jars::LIFELINE, test_jars::lifeline())
        .envs(dirs.env())
        .env("SPYC_PANE_ID", "a-pane")
        .stdin(Stdio::null())
        .fork_output()
        .unwrap();
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success(), "{out:?}");
    assert!(
        said.contains("runs in a spyc pane") && said.contains("outside spyc"),
        "{said}"
    );
    assert_eq!(jar.described("exit"), None, "the session ended");
}

/// `spyc shutdown` refuses in a shell a spyc tab started, known by
/// `SPYC_JAR_SOCKET` naming a live jar though `SPYC_PANE_ID` is unset: the
/// check is `spyc attach`'s own, not a copy reading one variable (the
/// refuter on the owner's decision).
#[test]
fn spyc_shutdown_refuses_with_only_a_live_jar_socket_in_its_env() {
    let dirs = Dirs::new();
    let jar = session(&dirs, NAME);
    let out = Command::new(env!("CARGO_BIN_EXE_spyc"))
        .args(["shutdown", NAME, "-y"])
        .env_clear()
        .env(test_jars::LIFELINE, test_jars::lifeline())
        .envs(dirs.env())
        .env("SPYC_JAR_SOCKET", jar.socket.as_os_str())
        .stdin(Stdio::null())
        .fork_output()
        .unwrap();
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success(), "{out:?}");
    assert!(said.contains("outside spyc"), "{said}");
    assert_eq!(jar.described("exit"), None, "the session ended");
}

/// A session left running keeps its token when `spyc attach` detaches from
/// it (the refuter on E7: a forget on every return passed every test).
#[test]
fn a_session_left_running_keeps_its_token() {
    let dirs = Dirs::new();
    let jar = session(&dirs, NAME);
    let mut term = Attached::start(&dirs, &["attach", NAME]);
    term.wait_drawn(NAME);
    term.type_keys(b"\x1c");
    term.exit();
    assert_eq!(jar.described("exit"), None, "premise: the session runs on");
    assert!(
        token_file(&dirs, NAME).exists(),
        "a running session's token was forgotten"
    );
}

/// How long #1923's test holds a session jar at its first description:
/// past the 20 s spyc once waited to link to its own jar. A lower bound on
/// the hold, which load only lengthens; what spyc does after decides.
const PAST_THE_LINK_WAIT: Duration = Duration::from_secs(40);

/// The lines of `path`, a program's record of its starts.
fn started_times(path: &Path) -> usize {
    std::fs::read_to_string(path).map_or(0, |t| t.lines().count())
}

/// #1923: a plain spyc with a startup tab detaches, and the session jar its
/// `^d` starts is held at its first description, which the spyc there asks
/// as it links to it, past the 20 s that spyc once waited. By then that spyc
/// has said on its terminal that it waits for the jar. Once the jar goes on,
/// that spyc carries on: it takes the session's tab back from its jar, and
/// the tab's program has started once. A spyc that took itself for a plain
/// one started the startup tab again beside it.
#[test]
fn a_session_jar_slow_past_spycs_link_wait_starts_no_program_twice() {
    let dirs = Dirs::new();
    let _sessions = EndSessions(&dirs);
    let (tab, held, starts, session) = detached_and_held(&dirs);
    let name = session.file_stem().unwrap().to_string_lossy().into_owned();
    let jar = jar_pid(&session);
    let spyc = program_of(jar);
    let token = std::fs::read(token_file(&dirs, &name)).expect("the session's token");
    std::thread::sleep(PAST_THE_LINK_WAIT);
    let printed = printed_by(&session, &token);
    assert!(
        printed.contains(&format!("waiting for its session jar {name} (pid {jar})")),
        "spyc held past its link wait didn't say it waits, before its jar went on: {printed:?}"
    );
    drop(held);
    let owned = || described(&tab.0, "owner").as_deref() == Some("connected");
    eventually("the tab taken back, or its program started again", || {
        owned() || started_times(&starts) > 1
    });
    let times = started_times(&starts);
    assert_eq!(
        times,
        1,
        "the tab's program started {times} times; its jar's owner: {:?}",
        described(&tab.0, "owner")
    );
    assert!(
        runs(spyc),
        "the session's spyc didn't carry on once its jar went on: {:?}",
        printed_by(&session, &token)
    );
}

/// What the session jar at `socket` has printed from its start, read as a
/// reader with `token`: its spyc's terminal, from the first byte to the
/// jar's head as it welcomed the reader.
fn printed_by(socket: &Path, token: &[u8]) -> String {
    let (mut client, welcome) = connect_jar(socket, Role::Reader, token);
    let Msg::Welcome { head, .. } = welcome else {
        panic!("expected a welcome, got {welcome:?}");
    };
    client.send(&Msg::Replay { from: 0 }).unwrap();
    let mut seen = Vec::new();
    let mut end = 0;
    let mut patience = patience::Patience::new("the session jar's log up to its head");
    while end < head {
        patience.tick(|| format!("read to {end} of {head}"));
        if let Some(Msg::Output { offset, bytes }) = client.recv(READ_POLL).unwrap() {
            end = offset + bytes.len() as u64;
            seen.extend(bytes);
        }
    }
    String::from_utf8_lossy(&seen).into_owned()
}

/// The jar at the pause point whose FIFO is `fifo`, held there: the FIFO
/// opened to write, which returns once the jar has opened it to read.
/// Dropping the file lets the jar go on.
fn held_at(fifo: PathBuf) -> spyc_jar::pause::Gate {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(spyc_jar::pause::Gate::open(&fifo));
    });
    let mut patience = patience::Patience::new("the jar at its pause point");
    loop {
        if let Ok(opened) = rx.recv_timeout(READ_POLL) {
            break opened.unwrap();
        }
        patience.tick(String::new);
    }
}

/// Whether process `pid` runs: a zombie doesn't.
fn runs(pid: u32) -> bool {
    running::runs(pid)
}

/// The pid of the jar serving `socket`, as the kernel recorded it.
fn jar_pid(socket: &Path) -> u32 {
    let (client, _) = connect_jar(socket, Role::Lookup, b"");
    client.peer_pid().expect("the jar's pid")
}

/// The program of the jar `jar`: the group its child leads.
fn program_of(jar: u32) -> u32 {
    let mut found = None;
    eventually("the jar's program", || {
        found = test_jars::groups_its_children_lead(jar).first().copied();
        found.is_some()
    });
    u32::try_from(found.expect("the wait saw it").as_raw_nonzero().get()).expect("a pid")
}

/// Send `signal` to process `pid`.
fn send_signal(pid: u32, signal: rustix::process::Signal) {
    let pid = rustix::process::Pid::from_raw(i32::try_from(pid).expect("a pid")).expect("a pid");
    let _ = rustix::process::kill_process(pid, signal);
}

/// Past the 20 s spyc once waited to link to its own jar: a lower bound on
/// a hold, which load only lengthens.
const PAST_ONE_LINK_WAIT: Duration = Duration::from_secs(25);

/// A spyc waiting on its own session jar, wedged at its first description
/// past the 20 s spyc once gave up at, is ended by its user: a `^C` typed
/// by a terminal that attaches reaches it, and it goes.
#[test]
fn ctrl_c_from_an_attached_terminal_ends_a_spyc_waiting_on_its_wedged_session_jar() {
    let dirs = Dirs::new();
    let pause = dirs.root.path().join("pause");
    std::fs::create_dir(&pause).unwrap();
    let fifo = pause.join("describe-reads");
    let made = Command::new(crate::fork_lock::tool("mkfifo"))
        .arg(&fifo)
        .fork_status()
        .unwrap();
    assert!(made.success(), "mkfifo");
    let socket = session_socket(&dirs, "WEDGED_SESSION");
    let jar = Jar::start_env(
        &dirs,
        socket.clone(),
        &[
            ("SPYC_JAR_PAUSE", Path::new("describe-reads")),
            ("SPYC_JAR_PAUSE_DIR", &pause),
        ],
    );
    let held = held_at(fifo);
    let spyc = program_of(jar.process.id());
    std::thread::sleep(PAST_ONE_LINK_WAIT);
    assert!(runs(spyc), "premise: spyc still waits on its jar");
    let (terminal, _) = connect_jar(&socket, Role::Owner, TOKEN);
    terminal
        .send(&Msg::Input { bytes: vec![3] })
        .expect("the ^C");
    let mut patience = patience::Patience::new("the waiting spyc to end on a ^C");
    while runs(spyc) {
        patience.tick(String::new);
        std::thread::sleep(READ_POLL);
    }
    drop(held);
    drop(terminal);
}

/// The record of a startup tab's program's starts, and the session jar a
/// plain spyc running that tab hands its session to with `^d`, held at its
/// first description, which the spyc in it asks as it links: the tab's jar,
/// the hold, that record, and the session jar's socket.
fn detached_and_held(dirs: &Dirs) -> (EndTabJar, spyc_jar::pause::Gate, PathBuf, PathBuf) {
    detached_and_held_at(dirs, "describe-reads")
}

/// [`detached_and_held`], the session jar held at `point`, which the tab's
/// jar passed before.
fn detached_and_held_at(
    dirs: &Dirs,
    point: &str,
) -> (EndTabJar, spyc_jar::pause::Gate, PathBuf, PathBuf) {
    let starts = dirs.root.path().join("starts");
    std::fs::write(
        dirs.home.join(".spycrc.toml"),
        format!(
            "[pane]\njars = true\ntabs = [\"sh -c 'echo started >> {}; exec cat'\"]\n",
            starts.display()
        ),
    )
    .unwrap();
    let pause = dirs.root.path().join("pause");
    std::fs::create_dir(&pause).unwrap();
    let mut plain = Attached::start_env(
        dirs,
        &[],
        &[
            ("SPYC_JAR_PAUSE", Path::new(point)),
            ("SPYC_JAR_PAUSE_DIR", &pause),
        ],
    );
    let mut socket = None;
    eventually("the session records the tab's jar", || {
        socket = saved_sessions::saved_jar_socket(&dirs.state);
        socket.is_some()
    });
    let tab = EndTabJar(socket.expect("the wait saw it"));
    // Described before the pause's FIFO is made, the tab's jar passes its
    // first description freely: only the session's jar stops there.
    eventually("the tab's program runs in its jar", || {
        described(&tab.0, "program_pid").is_some()
    });
    eventually("the tab's program has started", || {
        started_times(&starts) == 1
    });
    let fifo = pause.join(point);
    let made = Command::new(crate::fork_lock::tool("mkfifo"))
        .arg(&fifo)
        .fork_status()
        .unwrap();
    assert!(made.success(), "mkfifo");
    plain.type_keys(b"\x04");
    let status = plain.exit();
    assert!(status.success(), "{:?}", plain.text());
    let held = held_at(fifo);
    let session = sockets_in(&dirs.runtime.join("spyc/sessions"))
        .pop()
        .expect("the session jar's socket");
    (tab, held, starts, session)
}

/// The jars' sockets in `dir`.
fn sockets_in(dir: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(dir)
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "sock"))
        .collect()
}

/// What a session's test counts so it can say nothing was started: the
/// session jars and the tabs' jars by their sockets, the startup tab's
/// program by its starts, and the session jar's children.
#[derive(Debug, PartialEq, Eq)]
struct Census {
    session_jars: usize,
    tab_jars: usize,
    tab_starts: usize,
    session_jar_children: Vec<u32>,
}

impl Census {
    fn of(dirs: &Dirs, starts: &Path, session_jar: u32) -> Self {
        Self {
            session_jars: sockets_in(&dirs.runtime.join("spyc/sessions")).len(),
            tab_jars: sockets_in(&dirs.runtime.join("spyc/jars")).len(),
            tab_starts: started_times(starts),
            session_jar_children: test_jars::children_of(session_jar),
        }
    }
}

/// An owner attached to a session's jar that never reads its program's exit,
/// so the jar keeps it: everything its program printed from the start, and
/// how it exited. It pings while nothing comes, as an owner does, so the jar
/// keeps its lease past its deadline.
struct Watching {
    seen: Arc<Mutex<Vec<u8>>>,
    exit: Arc<Mutex<Option<(i32, bool)>>>,
    tx: Sender,
}

impl Watching {
    fn attach(socket: &Path, token: &[u8]) -> Self {
        let (client, _) = connect_jar(socket, Role::Owner, token);
        let (mut rx, tx) = client.split();
        tx.send(&Msg::Replay { from: 0 }).unwrap();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let exit = Arc::new(Mutex::new(None));
        {
            let (seen, exit, tx) = (Arc::clone(&seen), Arc::clone(&exit), tx.clone());
            std::thread::spawn(move || {
                let mut pings = 0;
                while let Ok(msg) = rx.recv(READ_POLL) {
                    match msg {
                        Some(Msg::Output { offset, bytes }) => {
                            seen.lock().unwrap().extend_from_slice(&bytes);
                            let _ = tx.send(&Msg::Ack {
                                offset: offset + bytes.len() as u64,
                            });
                        }
                        Some(Msg::Exited { code, signaled }) => {
                            *exit.lock().unwrap() = Some((code, signaled));
                        }
                        None => {
                            pings += 1;
                            let _ = tx.send(&Msg::Ping { n: pings });
                        }
                        Some(_) => {}
                    }
                }
            });
        }
        Self { seen, exit, tx }
    }

    fn text(&self) -> String {
        String::from_utf8_lossy(&self.seen.lock().unwrap()).into_owned()
    }

    fn wait_for(&self, what: &str, needle: &str) {
        patience::until_seen(
            what,
            Duration::from_millis(50),
            || self.text().contains(needle),
            || format!("the terminal was sent:\n{:?}", self.text()),
        );
    }

    /// How the jar's program exited, once the jar has said.
    fn exited(&self) -> (i32, bool) {
        let mut exit = None;
        eventually("the jar says its program exited", || {
            exit = *self.exit.lock().unwrap();
            exit.is_some()
        });
        exit.expect("the wait saw it")
    }

    /// Read the exit at last, so the jar ends.
    fn let_the_jar_end(&self) {
        let _ = self.tx.send(&Msg::AckExit);
        self.tx.close();
    }
}

/// How a test stops the wait of a spyc on its own session jar.
#[derive(Clone, Copy, Debug)]
enum Stop {
    /// A `^C` typed on the terminal attached to the jar.
    CtrlC,
    /// A terminate signal sent to that spyc.
    Terminate,
}

/// #1923 (A), the owner's test: a plain spyc with a startup tab detaches, and
/// the session jar its `^d` starts is stopped at its first description, which
/// the spyc there asks as it links. That spyc says on its terminal that it
/// waits for its session jar, naming the jar and its pid, and that `^C` stops
/// waiting. Stopped by `stop`, it says the jar still runs and how to reach
/// it, and exits non-zero having started nothing: the jar is the same
/// process, and no program, tab's jar or session jar is new.
fn a_stopped_wait_leaves_the_session_jar_as_it_was(stop: Stop) {
    let dirs = Dirs::new();
    let _sessions = EndSessions(&dirs);
    let (tab, held, starts, session) = detached_and_held(&dirs);
    let name = session.file_stem().unwrap().to_string_lossy().into_owned();
    let jar = jar_pid(&session);
    let jar_started = test_jars::started_at(jar).expect("the session jar runs");
    let spyc = program_of(jar);
    let token = std::fs::read(token_file(&dirs, &name)).expect("the session's token");
    let terminal = Watching::attach(&session, &token);
    terminal.wait_for(
        "spyc to say it waits for its session jar",
        &format!("waiting for its session jar {name} (pid {jar})"),
    );
    assert!(
        terminal.text().contains("^C stops waiting"),
        "the notice doesn't say how to stop waiting: {:?}",
        terminal.text()
    );
    let before = Census::of(&dirs, &starts, jar);
    assert_eq!(
        before.session_jar_children,
        vec![spyc],
        "premise: {before:?}"
    );
    match stop {
        Stop::CtrlC => {
            terminal.tx.send(&Msg::Input { bytes: vec![3] }).unwrap();
        }
        Stop::Terminate => send_signal(spyc, rustix::process::Signal::TERM),
    }
    eventually(
        "the waiting spyc to end, or the tab's program to start again",
        || test_jars::children_of(jar).is_empty() || started_times(&starts) > 1,
    );
    let after = Census::of(&dirs, &starts, jar);
    assert_eq!(
        after,
        Census {
            session_jar_children: Vec::new(),
            ..before
        },
        "{stop:?} started something, or left spyc running; the terminal was sent {:?}",
        terminal.text()
    );
    terminal.wait_for(
        "spyc to say its session jar still runs",
        &format!("session jar {name} (pid {jar}) still runs"),
    );
    assert!(
        terminal.text().contains(&format!("spyc attach {name}")),
        "the line doesn't say how to reach the jar: {:?}",
        terminal.text()
    );
    let (code, signaled) = terminal.exited();
    assert!(
        code != 0 && !signaled,
        "spyc exited {code} (signaled: {signaled}) after {stop:?}"
    );
    assert_eq!(
        test_jars::started_at(jar).as_deref(),
        Some(jar_started.as_str()),
        "the session jar isn't the process it was"
    );
    drop(held);
    terminal.let_the_jar_end();
    drop(tab);
}

#[test]
fn ctrl_c_stops_a_wait_on_a_stopped_session_jar_and_leaves_the_jar_as_it_was() {
    a_stopped_wait_leaves_the_session_jar_as_it_was(Stop::CtrlC);
}

#[test]
fn a_terminate_signal_stops_a_wait_on_a_stopped_session_jar_and_leaves_the_jar_as_it_was() {
    a_stopped_wait_leaves_the_session_jar_as_it_was(Stop::Terminate);
}

/// #1923, the jar's end mid-wait: a plain spyc with a startup tab detaches,
/// and the session jar its `^d` starts stops at its first description, which
/// the spyc there asks as it links. That spyc says on its terminal, which a
/// terminal attached to the jar shows, that it waits. The jar is then
/// killed, and the spyc that waited ends with it: its terminal was the
/// jar's, which the kernel hangs up, and its hangup handler exits. Nothing is
/// started twice: no session jar runs, and the tab's program has started
/// once, its jar running on.
#[test]
fn a_session_jar_killed_while_its_spyc_waits_starts_nothing_twice() {
    let dirs = Dirs::new();
    let _sessions = EndSessions(&dirs);
    let (tab, held, starts, session) = detached_and_held(&dirs);
    let name = session.file_stem().unwrap().to_string_lossy().into_owned();
    let jar = jar_pid(&session);
    let spyc = program_of(jar);
    let token = std::fs::read(token_file(&dirs, &name)).expect("the session's token");
    let terminal = Watching::attach(&session, &token);
    terminal.wait_for(
        "spyc to say it waits for its session jar",
        &format!("waiting for its session jar {name} (pid {jar})"),
    );
    let before = Census::of(&dirs, &starts, jar);
    assert_eq!(
        before.session_jar_children,
        vec![spyc],
        "premise: {before:?}"
    );
    send_signal(jar, rustix::process::Signal::KILL);
    let mut patience = patience::Patience::new("the waiting spyc to end with its jar");
    while runs(spyc) {
        patience.tick(String::new);
        std::thread::sleep(READ_POLL);
    }
    let after = Census::of(&dirs, &starts, jar);
    let live: Vec<PathBuf> = sockets_in(&dirs.runtime.join("spyc/sessions"))
        .into_iter()
        .filter(|s| spyc_jar::lock::state(s) == spyc_jar::lock::LockState::Held)
        .collect();
    assert!(
        live.is_empty(),
        "a session jar runs after the one spyc waited on was killed: {live:?}"
    );
    assert_eq!(
        (after.tab_starts, after.tab_jars),
        (1, before.tab_jars),
        "a session jar killed mid-wait started something: before {before:?}, after {after:?}; \
         the terminal was sent {:?}",
        terminal.text()
    );
    assert!(
        described(&tab.0, "program_pid").is_some(),
        "the tab's jar ended with the session's"
    );
    drop(held);
}

/// #2488: spycs started at one moment, as by a terminal that restores its
/// windows, each save their session in a file of its own. Each is held just
/// before it builds its state, and all are let go together.
#[test]
fn spycs_started_together_each_save_a_session_of_their_own() {
    const TOGETHER: usize = 8;
    let dirs = Dirs::new();
    std::fs::write(
        dirs.home.join(".spycrc.toml"),
        "[pane]\njars = false\ntabs = [\"cat\"]\n",
    )
    .unwrap();
    let (mut spycs, gates): (Vec<_>, Vec<_>) = (0..TOGETHER)
        .map(|n| {
            let pause = dirs.root.path().join(format!("pause-{n}"));
            std::fs::create_dir(&pause).unwrap();
            let fifo = pause.join("app.new");
            let made = Command::new(crate::fork_lock::tool("mkfifo"))
                .arg(&fifo)
                .fork_status()
                .unwrap();
            assert!(made.success(), "mkfifo");
            let spyc = Attached::start_env(
                &dirs,
                &[],
                &[
                    ("SPYC_PAUSE", Path::new("app.new")),
                    ("SPYC_PAUSE_DIR", &pause),
                ],
            );
            (spyc, held_at(fifo))
        })
        .unzip();
    let mut pids: Vec<_> = (spycs.iter())
        .map(|s| s.child.process_id().map(i64::from))
        .collect();
    drop(gates);
    for spyc in &mut spycs {
        spyc.wait_drawn(&dirs.mark());
        spyc.quit_spyc();
    }
    let mut saved = saved_sessions::saved_pids(&dirs.state);
    saved.sort_unstable();
    pids.sort_unstable();
    assert_eq!(saved, pids, "a spyc's session is in no saved file");
}

#[path = "session_jar/archives.rs"]
mod archives;
#[path = "session_jar/late_reply.rs"]
mod late_reply;
#[path = "session_jar/other_terminal.rs"]
mod other_terminal;
#[path = "session_jar/own_jar.rs"]
mod own_jar;
#[path = "session_jar/own_refused.rs"]
mod own_refused;
#[path = "session_jar/read_back.rs"]
mod read_back;
#[path = "session_jar/read_back_saves.rs"]
mod read_back_saves;
#[path = "session_jar/read_back_unread.rs"]
mod read_back_unread;
#[path = "session_jar/rebuilt.rs"]
mod rebuilt;
#[path = "session_jar/shut_down.rs"]
mod shut_down;
#[path = "session_jar/stalled.rs"]
mod stalled;

#[path = "session_jar/came_back.rs"]
mod came_back;
