//! Rule 2: a released spyc beside this build. Its `spyc -r` takes back a tab
//! whose jar this build's spyc started; its MCP proxy (`spyc --mcp`) reaches
//! this build's spyc and follows the tab's jar to the next one; its `spyc
//! attach` brings back a session this build's spyc handed to its jar. Each
//! spyc runs on a PTY of the test's own, with every directory the test's own.
//! The released spyc is `SPYC_OLD_BIN` when it is set, else this build's.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use portable_pty::{CommandBuilder, PtySize, native_pty_system};
use spyc_jar::proto::{self, Msg, Role, reason};

use super::{OLD_SPYC, OldJar, patience};

#[path = "../common/saved_sessions.rs"]
mod saved_sessions;
use crate::fork_lock::{Fork, forking};

/// How long one look for an event waits before the wait's patience is told.
const POLL: Duration = Duration::from_millis(50);

/// The released spyc, `SPYC_OLD_BIN`, else this build's.
fn released_spyc() -> PathBuf {
    std::env::var_os(OLD_SPYC).map_or_else(this_spyc, PathBuf::from)
}

fn this_spyc() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_spyc"))
}

/// The queries spyc makes of its terminal, and what this one answers.
const ANSWERS: &[(&[u8], &[u8])] = &[
    (b"\x1b[6n", b"\x1b[1;1R"),
    (b"\x1b[5n", b"\x1b[0n"),
    (b"\x1b[16t", b"\x1b[6;16;8t"),
    (b"\x1b[?u", b"\x1b[?0u"),
    (b"\x1b[c", b"\x1b[?62;22c"),
    (b"\x1b[0c", b"\x1b[?62;22c"),
];

/// One spyc on a PTY: what it prints, kept, and its queries answered as a
/// terminal answers them.
struct Spyc {
    child: Box<dyn portable_pty::Child + Send + Sync>,
    seen: Arc<Mutex<Vec<u8>>>,
    keys: Arc<Mutex<Box<dyn Write + Send>>>,
    stderr: PathBuf,
}

impl Spyc {
    fn start(binary: &Path, dirs: &Dirs, args: &[&str]) -> Self {
        warm(binary);
        let pair = native_pty_system()
            .openpty(PtySize {
                rows: 30,
                cols: 100,
                pixel_width: 0,
                pixel_height: 0,
            })
            .expect("a PTY");
        let mut cmd = CommandBuilder::new(binary);
        cmd.args(args);
        cmd.cwd(&dirs.project);
        cmd.env_clear();
        cmd.env(crate::test_jars::LIFELINE, crate::test_jars::lifeline());
        for (k, v) in dirs.env() {
            cmd.env(k, v);
        }
        let child = forking(|| pair.slave.spawn_command(cmd)).expect("start spyc");
        drop(pair.slave);
        let keys: Arc<Mutex<Box<dyn Write + Send>>> = Arc::new(Mutex::new(
            pair.master.take_writer().expect("the PTY's writer"),
        ));
        let seen = Arc::new(Mutex::new(Vec::new()));
        let mut reader = pair.master.try_clone_reader().expect("the PTY's reader");
        let (seen_by, keys_by) = (Arc::clone(&seen), Arc::clone(&keys));
        // Read until the PTY ends: a killed spyc's exit waits on its terminal
        // being drained.
        std::thread::spawn(move || {
            let _master = pair.master;
            let mut buf = [0u8; 8192];
            while let Ok(n) = reader.read(&mut buf) {
                if n == 0 {
                    break;
                }
                let chunk = &buf[..n];
                for (query, answer) in ANSWERS {
                    for _ in chunk.windows(query.len()).filter(|w| w == query) {
                        let _ = lock(&keys_by).write_all(answer);
                    }
                }
                lock(&seen_by).extend_from_slice(chunk);
            }
        });
        Self {
            child,
            seen,
            keys,
            stderr: dirs.state.join("spyc").join("stderr"),
        }
    }

    fn pid(&self) -> i32 {
        i32::try_from(self.child.process_id().expect("spyc's pid")).expect("a pid")
    }

    fn shows(&self, needle: &str) -> bool {
        String::from_utf8_lossy(&lock(&self.seen)).contains(needle)
    }

    fn type_keys(&self, keys: &[u8]) {
        let mut w = lock(&self.keys);
        w.write_all(keys).expect("type");
        w.flush().expect("type");
    }

    /// Poll until `done` holds, saying what spyc last drew and logged if the
    /// hang guard ends the wait: a clock never decides that it won't.
    fn eventually(&self, what: &str, done: impl FnMut() -> bool) {
        patience::until_seen(what, POLL, done, || {
            let seen = String::from_utf8_lossy(&lock(&self.seen)).into_owned();
            let from = seen.char_indices().rev().nth(3000).map_or(0, |(at, _)| at);
            let tail = &seen[from..];
            let logs: String = std::fs::read_dir(&self.stderr)
                .into_iter()
                .flatten()
                .flatten()
                .map(|e| std::fs::read_to_string(e.path()).unwrap_or_default())
                .collect();
            format!("spyc's standard error:\n{logs}\nspyc last drew:\n{tail}")
        });
    }

    fn exited(&mut self) -> bool {
        self.child.try_wait().expect("try_wait").is_some()
    }

    /// `kill -9`, then reap it.
    fn crash(mut self) {
        kill(self.pid());
        let _ = self.child.wait();
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// macOS scans an executable on its first run, which takes seconds for a
/// large one: run `binary` once, untimed, so the waits below are spyc's.
fn warm(binary: &Path) {
    static WARMED: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());
    let mut warmed = lock(&WARMED);
    if !warmed.iter().any(|b| b == binary) {
        let _ = std::process::Command::new(binary)
            .arg("--version")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .fork_status();
        warmed.push(binary.to_path_buf());
    }
}

fn kill(pid: i32) {
    if let Some(p) = rustix::process::Pid::from_raw(pid) {
        let _ = rustix::process::kill_process(p, rustix::process::Signal::KILL);
    }
}

fn alive(pid: i32) -> bool {
    rustix::process::Pid::from_raw(pid)
        .is_some_and(|p| rustix::process::test_kill_process(p).is_ok())
}

/// Poll until `find` finds something; a clock never decides it won't.
fn found<T>(what: &str, mut find: impl FnMut() -> Option<T>) -> T {
    let mut got = None;
    patience::until(what, POLL, || {
        got = find();
        got.is_some()
    });
    got.expect("found")
}

/// Every directory of the spycs under test, and the file the tab's program
/// writes its pid to, a line each time it starts.
struct Dirs {
    root: tempfile::TempDir,
    home: PathBuf,
    state: PathBuf,
    config: PathBuf,
    runtime: PathBuf,
    project: PathBuf,
    pidfile: PathBuf,
}

impl Dirs {
    /// Directories for a spyc whose one jarred tab notes its pid, then runs
    /// `rest`.
    fn running(rest: &str) -> Self {
        use std::os::unix::fs::PermissionsExt;
        let root = tempfile::Builder::new()
            .prefix("jcs")
            .permissions(std::fs::Permissions::from_mode(0o700))
            .tempdir_in("/tmp")
            .expect("a directory");
        let at = |name: &str| {
            let d = root.path().join(name);
            std::fs::create_dir(&d).expect("a directory");
            d
        };
        let d = Self {
            home: at("h"),
            state: at("s"),
            config: at("c"),
            runtime: at("r"),
            project: at("p"),
            pidfile: root.path().join("agent.pid"),
            root,
        };
        std::fs::write(
            d.home.join(".spycrc.toml"),
            format!(
                "[pane]\njars = true\ntabs = [\"sh -c 'echo $$ >> {}; {rest}'\"]\n",
                d.pidfile.display()
            ),
        )
        .expect("the config");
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
        if let Some(file) = profile_file() {
            env.push(("LLVM_PROFILE_FILE", file));
        }
        env
    }

    /// Every pid the tab's program noted, one each time it started.
    fn started(&self) -> Vec<i32> {
        std::fs::read_to_string(&self.pidfile)
            .unwrap_or_default()
            .lines()
            .filter_map(|l| l.trim().parse().ok())
            .collect()
    }

    /// The tab's program, once it has started, and only once.
    fn program(&self) -> i32 {
        let pids = found("the tab's program starts", || {
            Some(self.started()).filter(|p| !p.is_empty())
        });
        assert_eq!(
            pids.len(),
            1,
            "the tab's program started more than once: {pids:?}"
        );
        pids[0]
    }

    /// The tab's jar, once the session records it.
    fn tab_jar(&self) -> PathBuf {
        found("the session records the tab's jar", || {
            saved_sessions::saved_session_files(&self.state)
                .into_iter()
                .filter_map(|path| std::fs::read_to_string(path).ok())
                .find_map(|text| {
                    let at = text.find("\"jar_socket\"")?;
                    let rest = &text[at + "\"jar_socket\"".len()..];
                    let start = rest.find('"')? + 1;
                    let end = start + rest[start..].find('"')?;
                    Some(PathBuf::from(&rest[start..end]))
                })
        })
    }

    /// The session jar a `^d` started, once one answers: its name and socket.
    fn session_jar(&self) -> (String, PathBuf) {
        found("a session jar", || {
            std::fs::read_dir(self.runtime.join("spyc/sessions"))
                .ok()?
                .filter_map(Result::ok)
                .map(|e| e.path())
                .find(|p| {
                    p.extension().is_some_and(|x| x == "sock") && described(p, "pid").is_some()
                })
                .map(|p| {
                    (
                        p.file_stem()
                            .expect("a name")
                            .to_string_lossy()
                            .into_owned(),
                        p,
                    )
                })
        })
    }
}

/// Every jar still answering under the test's directories is ended with its
/// program, however the test ended: a pane's jar waits for an owner for
/// ever, holding a PTY.
impl Drop for Dirs {
    fn drop(&mut self) {
        use std::os::unix::fs::FileTypeExt;
        let mut dirs = vec![self.root.path().to_path_buf()];
        while let Some(dir) = dirs.pop() {
            for entry in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
                let Ok(kind) = entry.file_type() else {
                    continue;
                };
                if kind.is_dir() {
                    dirs.push(entry.path());
                } else if kind.is_socket() {
                    let pid = |key| described(&entry.path(), key).and_then(|p| p.parse().ok());
                    if let Some(p) = pid("program_pid").and_then(rustix::process::Pid::from_raw) {
                        let _ =
                            rustix::process::kill_process_group(p, rustix::process::Signal::KILL);
                    }
                    if let Some(jar) = pid("pid") {
                        kill(jar);
                    }
                }
            }
        }
    }
}

/// The instrumented build's `LLVM_PROFILE_FILE`, kept through each spyc's
/// cleared environment.
fn profile_file() -> Option<&'static std::ffi::OsStr> {
    static FILE: std::sync::OnceLock<Option<std::ffi::OsString>> = std::sync::OnceLock::new();
    FILE.get_or_init(|| std::env::var_os("LLVM_PROFILE_FILE"))
        .as_deref()
}

fn described(socket: &Path, key: &str) -> Option<String> {
    spyc_jar::client::describe(socket)
        .ok()?
        .into_iter()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v)
}

/// Ends whatever the test leaves running, even when it fails.
#[derive(Default)]
struct Leftovers(Vec<i32>);

impl Drop for Leftovers {
    fn drop(&mut self) {
        for pid in &self.0 {
            kill(*pid);
        }
    }
}

/// A spyc of this build with its one tab running in a jar: the spyc, the
/// tab's program and its jar's socket.
fn this_spyc_with_a_jarred_tab(dirs: &Dirs, left: &mut Leftovers) -> (Spyc, i32, PathBuf) {
    let first = Spyc::start(&this_spyc(), dirs, &[]);
    left.0.push(first.pid());
    let program = dirs.program();
    left.0.push(program);
    first.eventually("the tab's output shows", || first.shows("ready-mark"));
    let socket = dirs.tab_jar();
    left.0
        .extend(described(&socket, "pid").and_then(|p| p.parse::<i32>().ok()));
    (first, program, socket)
}

/// `spyc -r` from `binary`, Enter typed until the restore takes the jar at
/// `socket` back: a startup probe still waiting on its answer may take a
/// key typed meanwhile, so Enter goes again every [`RETYPE`] looks.
fn restore_into(binary: &Path, dirs: &Dirs, socket: &Path, left: &mut Leftovers) -> Spyc {
    let second = Spyc::start(binary, dirs, &["-r"]);
    left.0.push(second.pid());
    let mut looks = 0;
    second.eventually("the restored spyc owns the jar", || {
        if looks % RETYPE == 0 {
            second.type_keys(b"\r");
        }
        looks += 1;
        described(socket, "owner_pid") == Some(second.pid().to_string())
    });
    second
}

/// How many looks of [`POLL`] apart Enter is typed again: about 2 s.
const RETYPE: u32 = 40;

/// The version a released spyc speaks: its jar's, which ships beside it and
/// welcomes a later client at its own.
fn released_version() -> u16 {
    let jar = OldJar::start();
    // Its lookup waits for the jar to listen.
    jar.describe();
    let welcome = jar.raw_hello(u16::MAX, b"");
    assert_eq!(welcome.kind, super::WELCOME, "{welcome:?}");
    u16::from_be_bytes([welcome.payload[0], welcome.payload[1]])
}

/// Whether the jar at `socket` serves a `hello` at `version`: welcomed, or
/// refused with reason 3. Any other answer fails.
fn serves(socket: &Path, version: u16) -> bool {
    let mut s = std::os::unix::net::UnixStream::connect(socket).expect("connect");
    s.set_read_timeout(Some(super::WAIT))
        .expect("a read timeout");
    let hello = proto::encode(&Msg::Hello {
        version,
        role: Role::Lookup,
        token: Vec::new(),
    });
    s.write_all(&hello).expect("the hello");
    match proto::read_msg(&mut s) {
        Ok(Some(Msg::Welcome { version: at, .. })) => {
            assert!(
                at <= version,
                "welcomed at {at}, past the hello's {version}"
            );
            true
        }
        Ok(Some(Msg::Refused { reason, why })) => {
            assert_eq!(
                reason,
                reason::VERSION_NOT_SERVED,
                "refused otherwise: {why}"
            );
            false
        }
        other => panic!("no answer to a hello at version {version}: {other:?}"),
    }
}

/// A released spyc's `spyc -r` after this build's spyc was killed: this
/// build's jar welcomes it at its version, and it takes the tab back, the
/// tab's program running on, never started a second time. A jar refuses
/// with reason 3 only a hello at a version it no longer serves, which no
/// jar does yet for any released spyc's: should this build's jar ever, the
/// test fails here, naming the rule's other half, whose evidence (the tab
/// left detached, nothing started) it must then be taught.
#[test]
fn a_released_spyc_takes_back_a_tab_this_builds_jar_holds() {
    let dirs = Dirs::running("printf ready-mark; exec cat");
    let mut left = Leftovers::default();
    let (first, program, socket) = this_spyc_with_a_jarred_tab(&dirs, &mut left);
    first.crash();
    assert!(alive(program), "the program died with spyc");

    let version = released_version();
    assert!(
        serves(&socket, version),
        "this build's jar refuses a released spyc's version {version} (reason 3): rule 2's \
         refused half, the tab left detached with nothing started, needs its test"
    );
    let second = restore_into(&released_spyc(), &dirs, &socket, &mut left);
    second.eventually("the restored tab shows the program's output", || {
        second.shows("ready-mark")
    });
    assert_eq!(
        described(&socket, "program_pid"),
        Some(program.to_string()),
        "the jar runs another program"
    );
    assert!(alive(program), "the tab's program was ended");
    assert_eq!(
        dirs.started(),
        vec![program],
        "the tab's program was started again"
    );
}

/// An agent's MCP proxy, `spyc --mcp` from `binary`, run with the
/// environment spyc gave the agent in its tab.
struct Proxy {
    child: std::process::Child,
    stdin: std::process::ChildStdin,
    replies: mpsc::Receiver<String>,
}

impl Proxy {
    fn start(binary: &Path, dirs: &Dirs, agent_env: &[(String, String)]) -> Self {
        warm(binary);
        let mut child = std::process::Command::new(binary)
            .arg("--mcp")
            .current_dir(&dirs.project)
            .env_clear()
            .env(crate::test_jars::LIFELINE, crate::test_jars::lifeline())
            .envs(dirs.env())
            .envs(agent_env.iter().map(|(k, v)| (k, v)))
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .fork_spawn()
            .expect("start the proxy");
        let stdin = child.stdin.take().expect("the proxy's input");
        let stdout = child.stdout.take().expect("the proxy's output");
        let (tx, replies) = mpsc::channel();
        std::thread::spawn(move || {
            use std::io::BufRead;
            for line in std::io::BufReader::new(stdout).lines() {
                let Ok(line) = line else { return };
                if tx.send(line).is_err() {
                    return;
                }
            }
        });
        Self {
            child,
            stdin,
            replies,
        }
    }

    fn send(&mut self, message: &str) {
        self.stdin
            .write_all(message.as_bytes())
            .expect("to the proxy");
        self.stdin.write_all(b"\n").expect("to the proxy");
        self.stdin.flush().expect("to the proxy");
    }

    /// The reply to a request, or `None` once the proxy ended without one.
    fn reply(&mut self) -> Option<serde_json::Value> {
        let mut patience = patience::Patience::new("the proxy's reply");
        loop {
            match self.replies.recv_timeout(Duration::from_millis(200)) {
                Ok(line) => return Some(serde_json::from_str(&line).expect("a JSON reply")),
                Err(mpsc::RecvTimeoutError::Disconnected) => return None,
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    let state = self.child.try_wait().map_or_else(
                        |e| format!("unknown: {e}"),
                        |s| s.map_or_else(|| "running".to_string(), |s| format!("ended: {s}")),
                    );
                    patience.tick(|| format!("the proxy is {state}"));
                }
            }
        }
    }

    /// The pid of the spyc that answers `get_spyc_context` as request `id`.
    fn answering_spyc(&mut self, id: u32) -> Result<i64, String> {
        self.send(&format!(
            "{{\"jsonrpc\":\"2.0\",\"id\":{id},\"method\":\"tools/call\",\"params\":{{\"name\":\"get_spyc_context\",\"arguments\":{{}}}}}}"
        ));
        let reply = self.reply().ok_or("the proxy ended without a reply")?;
        let text = reply["result"]["content"][0]["text"]
            .as_str()
            .ok_or_else(|| format!("no context in {reply}"))?;
        let context: serde_json::Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
        context["pid"]
            .as_i64()
            .ok_or_else(|| format!("no pid in {context}"))
    }
}

impl Drop for Proxy {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// A released MCP proxy, run by an agent in a tab of this build's spyc,
/// reaches that spyc; after a `kill -9` and `spyc -r` it follows the tab's
/// jar to the spyc that took it back (R30a).
#[test]
fn a_released_mcp_proxy_reaches_this_builds_spyc_and_follows_its_jar() {
    let probe = tempfile::NamedTempFile::new_in("/tmp").expect("a file");
    let dirs = Dirs::running(&format!(
        "env > {}; printf ready-mark; exec cat",
        probe.path().display()
    ));
    let mut left = Leftovers::default();
    let (first, _, socket) = this_spyc_with_a_jarred_tab(&dirs, &mut left);
    let agent_env: Vec<(String, String)> = std::fs::read_to_string(probe.path())
        .expect("the tab's environment")
        .lines()
        .filter_map(|l| l.split_once('='))
        .filter(|(k, _)| matches!(*k, "SPYC_MCP_SOCK" | "SPYC_PANE_ID" | "SPYC_JAR_SOCKET"))
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
    assert_eq!(
        agent_env.len(),
        3,
        "the tab's program sees its spyc, pane and jar: {agent_env:?}"
    );

    let mut proxy = Proxy::start(&released_spyc(), &dirs, &agent_env);
    proxy.send("{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\",\"params\":{}}");
    let init = proxy.reply().expect("the proxy initialized");
    assert!(init.get("result").is_some(), "initialize: {init}");
    proxy.send("{\"jsonrpc\":\"2.0\",\"method\":\"notifications/initialized\"}");
    assert_eq!(proxy.answering_spyc(2), Ok(i64::from(first.pid())));

    first.crash();
    let second = restore_into(&this_spyc(), &dirs, &socket, &mut left);
    assert_eq!(
        proxy.answering_spyc(3),
        Ok(i64::from(second.pid())),
        "the agent's next tool call reaches the spyc that took its jar back"
    );
}

/// A released `spyc attach` brings back a session this build's spyc handed
/// to its own jar with `^d`: the same spyc, its tab's program never started
/// again.
#[test]
fn a_released_spyc_attach_brings_back_this_builds_session() {
    let dirs = Dirs::running("printf ready-mark; exec cat");
    let mut left = Leftovers::default();
    let (mut first, program, tab_socket) = this_spyc_with_a_jarred_tab(&dirs, &mut left);
    first.type_keys(b"\x04");
    patience::until("the terminal's spyc ends", POLL, || first.exited());
    let (name, socket) = dirs.session_jar();
    left.0
        .extend(described(&socket, "pid").and_then(|p| p.parse::<i32>().ok()));
    let jar_spyc = found("the session's spyc runs", || {
        described(&socket, "program_pid").filter(|p| p != "0")
    });
    left.0.extend(jar_spyc.parse::<i32>().ok());
    first.eventually("the session's spyc owns the tab's jar", || {
        described(&tab_socket, "owner_pid").as_deref() == Some(jar_spyc.as_str())
    });

    let back = Spyc::start(&released_spyc(), &dirs, &["attach"]);
    left.0.push(back.pid());
    back.eventually("the session drawn", || {
        back.shows(&name) && back.shows("ready-mark")
    });
    assert_eq!(
        described(&socket, "owner_pid"),
        Some(back.pid().to_string()),
        "the released client owns the session's jar"
    );
    assert!(alive(program), "the tab's program was ended");
    assert_eq!(
        dirs.started(),
        vec![program],
        "the tab's program was started again"
    );
}
