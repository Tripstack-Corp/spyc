//! Rule 2: a released spyc beside this build. Its `spyc -r` takes back a tab
//! whose jar this build's spyc started; its MCP proxy (`spyc --mcp`) reaches
//! this build's spyc and follows the tab's jar to the next one; its `spyc
//! attach` brings back a session this build's spyc handed to its jar. Each
//! spyc runs on a PTY of the test's own, with every directory the test's own.
//! The released spyc is `SPYC_OLD_BIN` when it is set, else this build's.

use std::cell::RefCell;
use std::io::{Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use portable_pty::{Child, CommandBuilder, PtyPair, PtySize};
use spyc_jar::proto::{self, Msg, Role, reason};

use super::{OLD_SPYC, OldJar, patience};

#[path = "../common/saved_sessions.rs"]
mod saved_sessions;
use crate::fork_lock::{Fork, openpty_unforked, pty_command, spawn_on, tool, write_program};

/// How long one look for an event waits before the wait's patience is told.
pub const POLL: Duration = Duration::from_millis(50);

/// The released spyc, `SPYC_OLD_BIN`, else this build's.
fn released_spyc() -> PathBuf {
    std::env::var_os(OLD_SPYC).map_or_else(this_spyc, PathBuf::from)
}

pub fn this_spyc() -> PathBuf {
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
pub struct Spyc {
    child: Box<dyn portable_pty::Child + Send + Sync>,
    seen: Arc<Mutex<Vec<u8>>>,
    keys: Arc<Mutex<Box<dyn Write + Send>>>,
    stderr: PathBuf,
}

impl Spyc {
    pub fn start(binary: &Path, dirs: &Dirs, args: &[&str]) -> Self {
        Self::start_with_env(binary, dirs, args, &[])
    }

    /// [`Spyc::start`], with `extra` added to the environment it gives spyc,
    /// which a spyc passes on to the session jar `^d` starts and its spyc.
    fn start_with_env(binary: &Path, dirs: &Dirs, args: &[&str], extra: &[(&str, &str)]) -> Self {
        warm(binary);
        let pair = openpty_unforked(PtySize {
            rows: 30,
            cols: 100,
            pixel_width: 0,
            pixel_height: 0,
        })
        .expect("a PTY");
        let mut cmd = pty_command(binary);
        cmd.args(args);
        cmd.cwd(&dirs.project);
        cmd.env_clear();
        cmd.env(crate::test_jars::LIFELINE, crate::test_jars::lifeline());
        for (k, v) in dirs.env() {
            cmd.env(k, v);
        }
        for (k, v) in extra {
            cmd.env(k, v);
        }
        let child = started_on(&pair, cmd).unwrap_or_else(|why| panic!("start spyc: {why}"));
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

    pub fn pid(&self) -> i32 {
        i32::try_from(self.child.process_id().expect("spyc's pid")).expect("a pid")
    }

    pub fn shows(&self, needle: &str) -> bool {
        String::from_utf8_lossy(&lock(&self.seen)).contains(needle)
    }

    /// What its terminal shows now, a line for each row.
    pub fn screen(&self) -> String {
        super::screen::shown(&String::from_utf8_lossy(&lock(&self.seen)), (30, 100))
    }

    pub fn type_keys(&self, keys: &[u8]) {
        let mut w = lock(&self.keys);
        w.write_all(keys).expect("type");
        w.flush().expect("type");
    }

    /// Poll until `done` holds, saying what spyc last drew and logged if the
    /// hang guard ends the wait: a clock never decides that it won't.
    pub fn eventually(&self, what: &str, done: impl FnMut() -> bool) {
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

    pub fn exited(&mut self) -> bool {
        self.child.try_wait().expect("try_wait").is_some()
    }

    /// `kill -9`, then reap it.
    pub fn crash(mut self) {
        kill(self.pid());
        let _ = self.child.wait();
    }
}

/// Start `cmd` with `pair`'s terminal as its own, or say what refused it.
fn started_on(pair: &PtyPair, cmd: CommandBuilder) -> Result<Box<dyn Child + Send + Sync>, String> {
    spawn_on(&*pair.slave, cmd).map_err(|e| format!("{e:#}; {}", refused_step(pair)))
}

/// Which step of a start on `pair`'s terminal is refused, and whose terminal
/// it is: found by starting `true` there, first with no terminal of its own.
/// Running the program isn't one of the steps
/// ([`a_program_that_cant_run_isnt_a_refused_start`]).
fn refused_step(pair: &PtyPair) -> String {
    let whose = pair.master.process_group_leader().map_or_else(
        || "no process group's".to_string(),
        |group| format!("process group {group}'s"),
    );
    let starts = |own_terminal: bool| {
        let mut cmd = pty_command(tool("true"));
        cmd.cwd("/");
        cmd.set_controlling_tty(own_terminal);
        spawn_on(&*pair.slave, cmd)
            .map(|mut child| drop(child.wait()))
            .map_err(|e| format!("{e:#}"))
    };
    let step = match (starts(false), starts(true)) {
        (Err(e), _) => format!("the fork or setsid refused it, as it does `true` ({e})"),
        (Ok(()), Err(e)) => format!("TIOCSCTTY refused it, as it does `true` ({e})"),
        (Ok(()), Ok(())) => "`true` starts there now, so the step can't be told".to_string(),
    };
    format!("{step}; the terminal is {whose}")
}

/// A terminal, and `program` for [`started_on`], in the root directory.
fn on_a_terminal(program: &Path) -> (PtyPair, CommandBuilder) {
    let pair = openpty_unforked(PtySize::default()).expect("a PTY");
    let mut cmd = pty_command(program);
    cmd.cwd("/");
    (pair, cmd)
}

/// #2631: a start refused with "Operation not permitted" says which step
/// refused it: here the terminal, another program's already.
#[test]
fn a_refused_start_names_the_step_that_refused_it() {
    let (pair, holder) = on_a_terminal(&tool("cat"));
    let mut holder = started_on(&pair, holder).expect("the terminal's first program");
    let refused = started_on(&pair, on_a_terminal(&tool("true")).1).map(|_| ());
    let held_by = holder.process_id().expect("a pid");
    let _ = holder.kill();
    let _ = holder.wait();
    let why = refused.expect_err("premise: a terminal another session has is refused");
    assert!(why.contains("Operation not permitted"), "premise: {why}");
    assert!(
        why.contains("TIOCSCTTY refused it") && why.contains(&format!("process group {held_by}'s")),
        "{why}"
    );
}

/// #2631: the system's refusal to run the program itself is never the error
/// of a start: portable-pty has closed the pipe it would come back on, so the
/// start succeeds and its process ends at once.
#[test]
fn a_program_that_cant_run_isnt_a_refused_start() {
    let dir = tempfile::tempdir().expect("a directory");
    let program = dir.path().join("p");
    write_program(&program, "#!/no/such/interpreter\n").expect("a program");
    let (pair, cmd) = on_a_terminal(&program);
    let mut child = started_on(&pair, cmd).expect("the start itself isn't refused");
    drop(pair);
    assert!(!child.wait().expect("its end").success(), "it can't run");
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

pub fn kill(pid: i32) {
    if let Some(p) = rustix::process::Pid::from_raw(pid) {
        let _ = rustix::process::kill_process(p, rustix::process::Signal::KILL);
    }
}

pub fn alive(pid: i32) -> bool {
    crate::running::runs(pid)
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
pub struct Dirs {
    pub root: tempfile::TempDir,
    pub home: PathBuf,
    state: PathBuf,
    config: PathBuf,
    runtime: PathBuf,
    project: PathBuf,
    pidfile: PathBuf,
}

impl Dirs {
    /// Directories for a spyc whose one jarred tab notes its pid, then runs
    /// `rest`.
    pub fn running(rest: &str) -> Self {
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
                "[pane]\ntabs = [\"sh -c 'echo $$ >> {}; {rest}'\"]\n",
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
    pub fn started(&self) -> Vec<i32> {
        std::fs::read_to_string(&self.pidfile)
            .unwrap_or_default()
            .lines()
            .filter_map(|l| l.trim().parse().ok())
            .collect()
    }

    /// The tab's program, once it has started, and only once.
    pub fn program(&self) -> i32 {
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

    /// The sockets of the tabs' jars.
    pub fn jars(&self) -> Vec<PathBuf> {
        (std::fs::read_dir(self.runtime.join("spyc/jars")).into_iter())
            .flatten()
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|x| x == "sock"))
            .collect()
    }

    /// Wait for a saved session that names the program `pid`.
    pub fn saved_with(&self, pid: i32) {
        found("the session records the tab's program", || {
            (saved_sessions::saved_session_files(&self.state).into_iter())
                .filter_map(|path| std::fs::read_to_string(path).ok())
                .find(|text| text.replace(' ', "").contains(&format!("\"pid\":{pid},")))
        });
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
                    // By its pid as well as its group: a program its
                    // `pty-child` hasn't yet made lead a group is in the
                    // jar's (#2201).
                    if let Some(p) = pid("program_pid").and_then(rustix::process::Pid::from_raw) {
                        let _ =
                            rustix::process::kill_process_group(p, rustix::process::Signal::KILL);
                        let _ = rustix::process::kill_process(p, rustix::process::Signal::KILL);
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

/// [`described`], asked again while the ask itself fails: a jar slow to answer
/// once says nothing of `key` (#2923). The first answer that comes is the
/// verdict, whatever it says, `None` when it has no `key`.
fn answered(socket: &Path, key: &str) -> Option<String> {
    let mut patience = patience::Patience::new("the jar to describe itself");
    loop {
        match spyc_jar::client::describe(socket) {
            Ok(fields) => return fields.into_iter().find(|(k, _)| k == key).map(|(_, v)| v),
            Err(e) => patience.tick(|| format!("its last ask failed: {e:#}")),
        }
        std::thread::sleep(POLL);
    }
}

/// Ends whatever the test leaves running, even when it fails.
#[derive(Default)]
pub struct Leftovers(pub Vec<i32>);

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

/// A stand-in for a jar at `socket` that hangs up on the first `cut` asks,
/// then describes itself as `fields` to each that follows.
fn stand_in(socket: &Path, cut: usize, fields: &[(&str, &str)]) {
    let listener = UnixListener::bind(socket).expect("bind the stand-in");
    let fields: Vec<(String, String)> = fields
        .iter()
        .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
        .collect();
    std::thread::spawn(move || {
        for client in listener.incoming().skip(cut) {
            let Ok(mut client) = client else { return };
            let welcome = Msg::Welcome {
                version: proto::VERSION,
                child_pid: 1,
                head: 0,
                base: 0,
                rows: 24,
                cols: 80,
            };
            let description = Msg::Description {
                fields: fields.clone(),
            };
            for answer in [welcome, description] {
                let _ = proto::read_msg(&mut client);
                let _ = client.write_all(&proto::encode(&answer));
            }
        }
    });
}

/// An ask that fails is asked again, and the first answer is taken as it is,
/// with another pid or none.
#[test]
fn a_jar_is_asked_until_it_answers_and_its_first_answer_stands() {
    let dir = tempfile::tempdir_in("/tmp").expect("a directory");
    let slow = dir.path().join("slow.sock");
    stand_in(&slow, 2, &[("program_pid", "7")]);
    assert_eq!(described(&slow, "program_pid"), None, "premise: it hung up");
    assert_eq!(answered(&slow, "program_pid").as_deref(), Some("7"));
    assert_eq!(answered(&slow, "owner_pid"), None, "no owner_pid in it");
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
        answered(&socket, "program_pid"),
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

    /// What `get_spyc_context` answers as request `id`.
    fn context(&mut self, id: u32) -> Result<serde_json::Value, String> {
        self.send(&format!(
            "{{\"jsonrpc\":\"2.0\",\"id\":{id},\"method\":\"tools/call\",\"params\":{{\"name\":\"get_spyc_context\",\"arguments\":{{}}}}}}"
        ));
        let reply = self.reply().ok_or("the proxy ended without a reply")?;
        let text = reply["result"]["content"][0]["text"]
            .as_str()
            .ok_or_else(|| format!("no context in {reply}"))?;
        serde_json::from_str(text).map_err(|e| e.to_string())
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
/// jar to the spyc that took it back.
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
    let pane_id = &agent_env
        .iter()
        .find(|(k, _)| k == "SPYC_PANE_ID")
        .expect("the tab's id")
        .1;
    // The answer is about the proxy's own tab (#2092): this build reads the
    // names a released proxy gives its pane by.
    let about_its_tab = |context: &serde_json::Value| {
        assert_eq!(
            context["pane"]["id"].as_str(),
            Some(pane_id.as_str()),
            "the proxy's connection is its tab's: {context}"
        );
        let cwd = context["pane"]["cwd"].as_str().expect("the tab's cwd");
        assert_eq!(
            std::fs::canonicalize(cwd).expect("the tab's cwd"),
            std::fs::canonicalize(&dirs.project).expect("the project"),
            "where the tab runs: {context}"
        );
    };
    let context = proxy.context(2).expect("the first spyc's answer");
    assert_eq!(context["pid"].as_i64(), Some(i64::from(first.pid())));
    about_its_tab(&context);

    first.crash();
    let second = restore_into(&this_spyc(), &dirs, &socket, &mut left);
    let context = proxy.context(3).expect("the second spyc's answer");
    assert_eq!(
        context["pid"].as_i64(),
        Some(i64::from(second.pid())),
        "the agent's next tool call reaches the spyc that took its jar back"
    );
    about_its_tab(&context);
}

/// A released `spyc attach` brings back a session this build's spyc handed
/// to its own jar with `^d`: the same spyc, its tab's program never started
/// again.
#[test]
fn a_released_spyc_attach_brings_back_this_builds_session() {
    let dirs = Dirs::running("printf ready-mark; exec cat");
    let mut left = Leftovers::default();
    let (mut first, program, tab_socket) = this_spyc_with_a_jarred_tab(&dirs, &mut left);
    first.type_keys(b"\x04\x04");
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
        answered(&socket, "owner_pid"),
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

/// The kinds version 1 names from a jar to a client (`JAR_PROTOCOL.md`, the
/// kind table): `welcome` 64 to `detached` 77.
const VERSION_1_JAR_KINDS: std::ops::RangeInclusive<u8> = 64..=77;
/// A `hello`'s role byte for an owner.
const OWNER_ROLE: u8 = 1;

/// A frame from a jar that a client which listed no capability may never be
/// sent: a kind version 1 doesn't name, sent critical. Every connection in
/// this file lists none.
fn unnamed(kind: u8, flags: u8) -> Option<String> {
    (!VERSION_1_JAR_KINDS.contains(&kind) && flags & proto::CRITICAL != 0)
        .then(|| format!("kind {kind}, flags {flags:#04x}"))
}

/// One frame off `from`: its length's four bytes and its body.
fn read_frame(from: &mut UnixStream) -> Option<([u8; 4], Vec<u8>)> {
    let mut len = [0u8; 4];
    from.read_exact(&mut len).ok()?;
    let mut body = vec![0; usize::try_from(u32::from_be_bytes(len)).ok()?];
    from.read_exact(&mut body).ok()?;
    Some((len, body))
}

thread_local! {
    /// What each tap the running test put in saw first that a client may
    /// never be sent. A test runs on a thread of its own, so its waits read
    /// only its own taps.
    static TAPPED: RefCell<Vec<Arc<Mutex<Option<String>>>>> = const { RefCell::new(Vec::new()) };
}

/// Fail the test at once if any of its taps saw a jar send a released spyc
/// a kind version 1 doesn't name, critical. Every wait in this file asks
/// first, at each look, so the test fails naming the kind instead of waiting
/// out what the kind broke.
fn no_unnamed_kind() {
    let seen = TAPPED.with(|t| t.borrow().iter().find_map(|slot| lock(slot).clone()));
    if let Some(seen) = seen {
        panic!("a released spyc was sent a kind version 1 doesn't name, critical, unasked: {seen}");
    }
}

/// A relay in front of a jar, at the path a released spyc reaches it by,
/// passing every byte on and noting the first frame from the jar that
/// [`unnamed`] names. Through it the jar's `owner_pid` is this test's own
/// process, the relay's: see [`owned_through`]. Nothing the tapped attach
/// test does signals an owner a jar names: `spyc attach` signals one only
/// when the jar has an owner as it starts, and none has.
struct Tap {
    at: PathBuf,
    seen: Arc<Mutex<Option<String>>>,
    owners: Arc<AtomicUsize>,
    stop: Arc<AtomicBool>,
}

impl Tap {
    /// A tap at `socket`, where a jar listens: the jar's socket gets a
    /// second name, `tap-jar` beside it, a name no spyc lists (it has no
    /// `.sock`), and the tap's socket takes the first. The path never
    /// stands empty: a socket check that found it missing would bind a new
    /// socket there and drop the listener `tap-jar` names (`keep_socket`
    /// and `accept_loop`, `crates/spyc-jar/src/jar/mod.rs`). One that finds
    /// a file there leaves it be, so the jar keeps serving `tap-jar`, and
    /// the lock beside the path stays the jar's. The second name is a hard
    /// link when a connection reaches the jar by it, else the two names are
    /// swapped in one step ([`swap`]); which one ran is printed.
    fn over(socket: &Path) -> Self {
        let dir = socket.parent().expect("the socket's directory");
        let jar = dir.join("tap-jar");
        let fresh = dir.join("tap-new");
        let listener = UnixListener::bind(&fresh).expect("bind the tap");
        std::fs::set_permissions(&fresh, std::fs::Permissions::from_mode(0o600))
            .expect("the tap's socket private");
        let by = match second_name(socket, &jar) {
            Ok(()) => {
                std::fs::rename(&fresh, socket).expect("the tap in the jar's place");
                "a hard link, then a rename".to_string()
            }
            Err(why) => {
                swap(socket, &fresh);
                // `fresh` names the jar's socket now; the path stays the tap's.
                std::fs::rename(&fresh, &jar).expect("the jar's socket at its second name");
                format!("a swap of the two names, as {why}")
            }
        };
        eprintln!("tap at {}: put in by {by}", socket.display());
        Self::serve(listener, socket, jar)
    }

    fn serve(listener: UnixListener, at: &Path, jar: PathBuf) -> Self {
        let tap = Self {
            at: at.to_path_buf(),
            seen: Arc::new(Mutex::new(None)),
            owners: Arc::new(AtomicUsize::new(0)),
            stop: Arc::new(AtomicBool::new(false)),
        };
        TAPPED.with(|t| t.borrow_mut().push(Arc::clone(&tap.seen)));
        let (seen, owners, stop) = (
            Arc::clone(&tap.seen),
            Arc::clone(&tap.owners),
            Arc::clone(&tap.stop),
        );
        std::thread::spawn(move || {
            for client in listener.incoming() {
                if stop.load(Ordering::SeqCst) {
                    return;
                }
                let Ok(client) = client else { return };
                let Ok(upstream) = UnixStream::connect(&jar) else {
                    continue;
                };
                relay(client, upstream, Arc::clone(&seen), Arc::clone(&owners));
            }
        });
        tap
    }

    /// How many owner connections pass through it now.
    fn owners(&self) -> usize {
        self.owners.load(Ordering::SeqCst)
    }
}

impl Drop for Tap {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        // Wake the accept, which then sees `stop`.
        let _ = UnixStream::connect(&self.at);
    }
}

/// Give the jar's socket at `socket` the second name `jar` by a hard link,
/// kept only once a connection reaches the jar by it. The connection closes
/// without a `hello`, which the jar drops as it drops any such.
fn second_name(socket: &Path, jar: &Path) -> Result<(), String> {
    std::fs::hard_link(socket, jar).map_err(|e| format!("no hard link could be made: {e}"))?;
    match UnixStream::connect(jar) {
        Ok(_) => Ok(()),
        Err(e) => {
            let _ = std::fs::remove_file(jar);
            Err(format!("a hard link to it didn't connect: {e}"))
        }
    }
}

/// Swap the names `a` and `b` in one step, so neither stands empty:
/// rustix's `RenameFlags::EXCHANGE`, `renameat2`'s `RENAME_EXCHANGE` on
/// Linux and `renameatx_np`'s `RENAME_SWAP` on macOS.
fn swap(a: &Path, b: &Path) {
    use rustix::fs::{CWD, RenameFlags, renameat_with};
    renameat_with(CWD, a, CWD, b, RenameFlags::EXCHANGE).expect("the two names swapped");
}

/// Carry one connection both ways: the client's `hello` read first, for its
/// role, and every frame the jar sends looked at before it is passed on.
fn relay(
    client: UnixStream,
    jar: UnixStream,
    seen: Arc<Mutex<Option<String>>>,
    owners: Arc<AtomicUsize>,
) {
    let role = Arc::new(AtomicU8::new(0));
    let (Ok(mut from_client), Ok(mut to_jar)) = (client.try_clone(), jar.try_clone()) else {
        return;
    };
    let (noted, counted) = (Arc::clone(&role), Arc::clone(&owners));
    std::thread::spawn(move || {
        // The `hello`: kind, flags, version (u16), role (u8). Its role is
        // noted before the jar can answer it.
        if let Some((len, body)) = read_frame(&mut from_client) {
            if let [super::HELLO, _, _, _, r, ..] = body[..] {
                noted.store(r, Ordering::SeqCst);
                if r == OWNER_ROLE {
                    counted.fetch_add(1, Ordering::SeqCst);
                }
            }
            if to_jar
                .write_all(&len)
                .and_then(|()| to_jar.write_all(&body))
                .is_ok()
            {
                let _ = std::io::copy(&mut from_client, &mut to_jar);
            }
        }
        let _ = to_jar.shutdown(std::net::Shutdown::Write);
    });
    std::thread::spawn(move || {
        let (mut from_jar, mut to_client) = (jar, client);
        while let Some((len, body)) = read_frame(&mut from_jar) {
            if let [kind, flags, ..] = body[..]
                && let Some(what) = unnamed(kind, flags)
            {
                let r = role.load(Ordering::SeqCst);
                lock(&seen).get_or_insert_with(|| format!("{what}, on a connection of role {r}"));
            }
            if to_client
                .write_all(&len)
                .and_then(|()| to_client.write_all(&body))
                .is_err()
            {
                break;
            }
        }
        let _ = to_client.shutdown(std::net::Shutdown::Write);
        if role.load(Ordering::SeqCst) == OWNER_ROLE {
            owners.fetch_sub(1, Ordering::SeqCst);
        }
    });
}

/// Whether the jar at `socket` is owned through `tap`. Through a tap the jar
/// names the tap's process, this test's own, as its owner, so the owner is
/// the tap's open owner connection, which only the spyc under test makes. The
/// direct tests above compare the owner's pid; these can't.
fn owned_through(socket: &Path, tap: &Tap) -> bool {
    described(socket, "owner_pid") == Some(std::process::id().to_string()) && tap.owners() > 0
}

/// Ask the jar at `socket` to describe itself, as a lookup, reading every
/// frame before its `description`: the test fails at once on one
/// [`unnamed`] names. The jar queues what greets a connection before it
/// reads the `describe`, so no timing decides what is seen.
fn probe(socket: &Path) {
    let Ok(mut s) = UnixStream::connect(socket) else {
        return;
    };
    let _ = s.set_read_timeout(Some(super::WAIT));
    let hello = proto::encode(&Msg::Hello {
        version: 1,
        role: Role::Lookup,
        token: Vec::new(),
    });
    if s.write_all(&hello)
        .and_then(|()| s.write_all(&proto::encode(&Msg::Describe)))
        .is_err()
    {
        return;
    }
    while let Some((_, body)) = read_frame(&mut s) {
        let [kind, flags, payload @ ..] = body.as_slice() else {
            return;
        };
        if let Some(what) = unnamed(*kind, *flags) {
            panic!(
                "this build's jar sent a lookup a kind version 1 doesn't name, critical: {what}"
            );
        }
        if matches!(
            proto::decode(*kind, *flags, payload),
            Ok(Some(Msg::Description { .. }))
        ) {
            return;
        }
    }
}

// The attach flow with every frame the jar sends the released spyc through
// a [`Tap`]: it fails at its next look naming a kind version 1 doesn't name
// that the jar sent critical. Through a tap the jar names the test as its
// owner, so where a direct test above compares the owner's pid this checks
// an owner connection through the tap ([`owned_through`]). No connection the
// tapped test makes through a tap is a jar's program, which the jar knows by
// the pid that connected: the tabs' programs never connect, and the attach
// test puts its tap in only after the session's spyc, its jar's program, has
// linked.

/// The tab's jar, if the session records it yet: [`Dirs::tab_jar`]'s find,
/// without its wait.
fn recorded_tab_jar(dirs: &Dirs) -> Option<PathBuf> {
    saved_sessions::saved_session_files(&dirs.state)
        .into_iter()
        .filter_map(|path| std::fs::read_to_string(path).ok())
        .find_map(|text| {
            let at = text.find("\"jar_socket\"")?;
            let rest = &text[at + "\"jar_socket\"".len()..];
            let start = rest.find('"')? + 1;
            let end = start + rest[start..].find('"')?;
            Some(PathBuf::from(&rest[start..end]))
        })
}

/// [`Spyc::eventually`], each look first failing the test on what a tap saw
/// ([`no_unnamed_kind`]).
fn watched(spyc: &Spyc, what: &str, mut done: impl FnMut() -> bool) {
    spyc.eventually(what, || {
        no_unnamed_kind();
        done()
    });
}

/// [`this_spyc_with_a_jarred_tab`] for `first`, a spyc of this build just
/// started, with this build's jar asked once as a lookup ([`probe`]) as soon
/// as the session names it: this build's spyc meets its own jar before a tap
/// can be put in, and the probe fails the test on a kind the released spyc
/// would meet, rather than leave the wait to time out.
fn probed_jarred_tab(first: Spyc, dirs: &Dirs, left: &mut Leftovers) -> (Spyc, i32, PathBuf) {
    left.0.push(first.pid());
    let program = dirs.program();
    left.0.push(program);
    let mut probed = false;
    first.eventually("the tab's output shows", || {
        if !probed && let Some(socket) = recorded_tab_jar(dirs) {
            probe(&socket);
            probed = true;
        }
        first.shows("ready-mark")
    });
    let socket = dirs.tab_jar();
    left.0
        .extend(described(&socket, "pid").and_then(|p| p.parse::<i32>().ok()));
    (first, program, socket)
}

/// Every `spyc-debug-*.log` under the test's state directory.
fn debug_logs(dirs: &Dirs) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut dirs_left = vec![dirs.state.clone()];
    while let Some(dir) = dirs_left.pop() {
        for entry in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.is_dir() {
                dirs_left.push(path);
            } else if path.file_name().and_then(|n| n.to_str()).is_some_and(|n| {
                n.starts_with("spyc-debug-") && Path::new(n).extension().is_some_and(|x| x == "log")
            }) {
                found.push(path);
            }
        }
    }
    found
}

/// The start of the line the session's spyc writes to its debug log once it
/// has linked to its own jar as the jar's program, the jar's socket after it
/// (`OwnJar::watch`, `src/pane/jar/session.rs`). A spyc built before the
/// line never writes it, so this test fails its premise on such a build.
const LINKED_AS_PROGRAM: &str = "own jar: linked as the program of";

/// Whether `a` and `b` name one socket: the same path, or the same name in
/// directories that resolve alike (a temporary directory on macOS is under
/// `/var`, which is `/private/var`).
fn same_socket(a: &Path, b: &Path) -> bool {
    let place = |p: &Path| {
        Some((
            std::fs::canonicalize(p.parent()?).ok()?,
            p.file_name()?.to_owned(),
        ))
    };
    a == b || place(a).is_some_and(|at| place(b) == Some(at))
}

/// Whether the session's spyc linked to its own jar, at `socket`, as its
/// program, on its own word: a line of its debug log that starts with
/// [`LINKED_AS_PROGRAM`] and names `socket`. It links once, at its start
/// (`take_terminal`, `src/lib.rs`, after `debug_log::init`), and writes the
/// line when it starts hearing that jar, before it takes any tab back
/// (`start_own_jar`, `src/app/detach.rs`), so one that owns a tab's jar has
/// written it or never will. A failed link's line, "own jar: … won't take this
/// spyc", is quoted in the error when there is one.
fn own_jar_link(dirs: &Dirs, socket: &Path) -> Result<(), String> {
    let logs = debug_logs(dirs);
    if logs.is_empty() {
        return Err(
            "no debug log of the session's spyc: SPYC_DEBUG didn't reach it, so its \
                    link can't be told"
                .into(),
        );
    }
    let mut linked = Vec::new();
    let mut failed = Vec::new();
    for log in &logs {
        let text = std::fs::read_to_string(log).unwrap_or_default();
        for line in text.lines() {
            if let Some(rest) = line.strip_prefix(LINKED_AS_PROGRAM) {
                let named = Path::new(rest.trim_start());
                if same_socket(named, socket) {
                    return Ok(());
                }
                linked.push(named.display().to_string());
            } else if line.starts_with("own jar: ") && line.contains("won't take this spyc") {
                failed.push(format!("{}: {line}", log.display()));
            }
        }
    }
    let logs: Vec<String> = logs.iter().map(|l| l.display().to_string()).collect();
    Err(format!(
        "no line \"{LINKED_AS_PROGRAM} {}\" in {logs:?}; linked as the program of {linked:?}; \
         failed links {failed:?}",
        socket.display()
    ))
}

/// [`a_released_spyc_attach_brings_back_this_builds_session`], the session's
/// jar reached through a tap. Mutation that turns it red: the session's jar
/// adding a critical frame of kind 251 after each `welcome` to an owner once
/// its program has connected, which reaches only the released spyc's attach.
/// One that reaches the tab's jar too fails the premise instead: this build's own
/// reclaim of the tab's jar lets go under the client rule.
#[test]
fn a_released_spyc_attach_is_sent_no_kind_version_1_does_not_name() {
    let dirs = Dirs::running("printf ready-mark; exec cat");
    let mut left = Leftovers::default();
    // `SPYC_DEBUG` reaches the session's spyc, whose debug log then says
    // that it linked to its own jar ([`own_jar_link`]).
    let (mut first, program, tab_socket) = probed_jarred_tab(
        Spyc::start_with_env(&this_spyc(), &dirs, &[], &[("SPYC_DEBUG", "1")]),
        &dirs,
        &mut left,
    );
    // The terminal's spyc's own debug log, moved aside: any log under its
    // name after the `^d` is the session's spyc's.
    let logs_before = debug_logs(&dirs);
    for (i, log) in logs_before.iter().enumerate() {
        let _ = std::fs::rename(log, log.with_file_name(format!("terminal-spyc-{i}.txt")));
    }
    first.type_keys(b"\x04\x04");
    patience::until("the terminal's spyc ends", POLL, || first.exited());
    let (name, socket) = dirs.session_jar();
    left.0
        .extend(described(&socket, "pid").and_then(|p| p.parse::<i32>().ok()));
    let jar_spyc = found("the session's spyc runs", || {
        described(&socket, "program_pid").filter(|p| p != "0")
    });
    left.0.extend(jar_spyc.parse::<i32>().ok());
    // Under the client rule this build's reclaim lets go of a jar that sends
    // a critical kind it doesn't know, and the test's own lookup meets that
    // kind too: the wait ends there, naming it.
    first.eventually("the session's spyc owns the tab's jar", || {
        let fields = spyc_jar::client::describe(&tab_socket);
        if let Err(e) = &fields
            && spyc_jar::client::met_in(e).is_some()
        {
            panic!(
                "premise: the session's spyc let go of the tab's jar: the jar sends a critical \
                 kind this build doesn't know, and its lookup met it: {e:#}"
            );
        }
        fields
            .ok()
            .and_then(|f| f.into_iter().find(|(k, _)| k == "owner_pid"))
            .is_some_and(|(_, pid)| pid == jar_spyc)
    });

    // Premise: the session's spyc reached its jar as its program directly,
    // before the tap, and says so in its debug log ([`own_jar_link`]). The
    // jar knows its program by the pid of the process that connected
    // (`crates/spyc-jar/src/jar/accept.rs`, `Role::Program`), so a program's
    // connection through a tap would be refused. Its jar is the session's,
    // at `socket`; the tab's jar's program is the tab's `cat`.
    if let Err(why) = own_jar_link(&dirs, &socket) {
        panic!("premise: the session's spyc isn't linked to its jar before the tap: {why}");
    }
    let tap = Tap::over(&socket);
    let back = Spyc::start(&released_spyc(), &dirs, &["attach"]);
    left.0.push(back.pid());
    watched(&back, "the session drawn", || {
        back.shows(&name) && back.shows("ready-mark")
    });
    assert!(
        owned_through(&socket, &tap),
        "the released client owns the session's jar, through the tap"
    );
    assert!(alive(program), "the tab's program was ended");
    assert_eq!(
        dirs.started(),
        vec![program],
        "the tab's program was started again"
    );
    no_unnamed_kind();
}
