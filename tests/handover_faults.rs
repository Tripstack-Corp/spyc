#![cfg(unix)]
//! G2 of the 3.0 review: spyc killed at each named point of a handover
//! (`handover_fault`: a debug build's `SPYC_HANDOVER_FAULT`) loses no jar,
//! starts no program twice, and leaves its session to come back whole, each
//! tab on the jar it had: by `spyc -r`, or, where the session's own jar
//! runs, by the spyc there, which `spyc attach` reaches. Driven through the
//! binaries, every directory the test's own. Each tab's program adds its pid
//! to a file as it starts, so a second start shows.
// Helpers outside `#[test]` fns, where `.config/clippy.toml`'s test allowance stops.
#![allow(clippy::unwrap_used)]

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use portable_pty::{CommandBuilder, PtySize, native_pty_system};
use spyc_jar::client::{Client, Sender};
use spyc_jar::proto::{Msg, Role};

#[path = "../src/patience.rs"]
mod patience;
#[path = "../src/test_jars.rs"]
mod test_jars;
#[path = "../src/test_programs.rs"]
mod test_programs;

#[path = "../src/fork_lock.rs"]
mod fork_lock;
use fork_lock::{Fork, copy_program, spawn_on, write_program};

#[path = "handover_faults/panics.rs"]
mod panics;

#[path = "handover_faults/detach_window.rs"]
mod detach_window;

#[path = "handover_faults/subshell.rs"]
mod subshell;

#[cfg(target_os = "linux")]
#[path = "handover_faults/failed_start.rs"]
mod failed_start;

#[cfg(target_os = "linux")]
#[path = "handover_faults/stopped_child.rs"]
mod stopped_child;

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

/// The queries spyc makes of its terminal, and what this one answers.
const ANSWERS: &[(&[u8], &[u8])] = &[
    (b"\x1b[6n", b"\x1b[1;1R"),
    (b"\x1b[5n", b"\x1b[0n"),
    (b"\x1b[16t", b"\x1b[6;16;8t"),
    (b"\x1b[?u", b"\x1b[?0u"),
    (b"\x1b[c", b"\x1b[?62;22c"),
    (b"\x1b[0c", b"\x1b[?62;22c"),
];

const ALT_SCREEN: &str = "\x1b[?1049h";

/// The tabs a session under test runs.
const TABS: usize = 2;

/// The instrumented build's `LLVM_PROFILE_FILE`, kept through each spawned
/// process's cleared environment.
fn profile_file() -> Option<std::ffi::OsString> {
    std::env::var_os("LLVM_PROFILE_FILE")
}

/// Wait for `done`; `what` and `seen` say what was waited for. A run-time
/// check that fires ends the wait at once; a clock never decides that `done`
/// won't hold ([`patience`]).
fn eventually(what: &str, mut done: impl FnMut() -> bool, seen: impl Fn() -> String) {
    let mut patience = patience::Patience::new(what);
    while !done() {
        if let Some(fired) = CHECKED.with(|c| c.borrow().as_deref().and_then(check_fired)) {
            panic!("waiting for {what}: a run-time check fired: {fired}");
        }
        patience.tick(&seen);
        std::thread::sleep(Duration::from_millis(50));
    }
}

thread_local! {
    /// The state directory of the case this thread runs, whose spycs no
    /// run-time check may fire in: a wait stops and says so the moment one
    /// does, rather than running out.
    static CHECKED: std::cell::RefCell<Option<PathBuf>> = const { std::cell::RefCell::new(None) };
}

/// What a debug build's run-time check (`handover_fault`) said, in any
/// spyc's log or crash report under `state`: a handover wrote with no
/// point after it.
fn check_fired(state: &Path) -> Option<String> {
    ["spyc/stderr", "spyc/crash"]
        .iter()
        .flat_map(|d| {
            std::fs::read_dir(state.join(d))
                .into_iter()
                .flatten()
                .flatten()
        })
        .filter_map(|e| std::fs::read_to_string(e.path()).ok())
        .find_map(|text| {
            text.lines()
                .find(|l| {
                    l.contains("spyc: a handover") || l.contains("with no fault point after it")
                })
                .map(str::to_string)
        })
}

/// No run-time check fired in any spyc of the case: every write each
/// handover made had its point after it.
fn no_check_fired(world: &World, when: &str) {
    if let Some(fired) = check_fired(&world.state()) {
        panic!("{when}: a run-time check fired: {fired}");
    }
}

/// The test's directories, in one short one under `/tmp` (a socket's path
/// is capped near 104 bytes). Every jar and session jar under it is ended
/// with its program when the test ends, however it ended.
struct World {
    root: PathBuf,
    /// The jars' pause point every process here is started with
    /// (`SPYC_JAR_PAUSE`), its FIFO in `p/`.
    pausing: Option<&'static str>,
    /// The spycs' pause point (`SPYC_PAUSE`), its FIFO in `sp/`
    /// (`SPYC_PAUSE_DIR`).
    spyc_pausing: Option<String>,
    /// How long a spyc that answered `spyc/release` waits for the word that
    /// its answer was written (`SPYC_RELEASE_ANSWER_WAIT_MS`).
    release_wait_ms: Option<&'static str>,
    /// How long a spyc's socket thread waits for its loop to take up
    /// `spyc/release` (`SPYC_RELEASE_LOOP_WAIT_MS`).
    release_loop_wait_ms: Option<&'static str>,
    /// Knobs every spyc here is started with besides those above
    /// ([`Self::with_every_knob`]).
    knobs: Vec<(&'static str, std::ffi::OsString)>,
    _dir: tempfile::TempDir,
}

impl World {
    fn new() -> Self {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::Builder::new()
            .prefix("hf")
            .permissions(std::fs::Permissions::from_mode(0o700))
            .tempdir_in("/tmp")
            .unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        for d in ["s", "c", "d", "k", "r"] {
            std::fs::create_dir(root.join(d)).unwrap();
        }
        for d in ["r/spyc", "r/spyc/sessions", "r/spyc/jars"] {
            let d = root.join(d);
            std::fs::create_dir(&d).unwrap();
            std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        Self {
            root,
            pausing: None,
            spyc_pausing: None,
            release_wait_ms: None,
            release_loop_wait_ms: None,
            knobs: Vec::new(),
            _dir: dir,
        }
    }

    /// A world whose spycs are started with every knob
    /// (`spyc_jar::knobs::NAMES`) but the lifeline, which each has anyway,
    /// each set to a value that asks for nothing: a point no code has, a
    /// directory with no FIFO in it, a file that isn't there, a wait that
    /// isn't a number. `SPYC_JAR_REAP_FAULT` asks with any value, for a jar
    /// to reap its program as it ends.
    #[cfg(debug_assertions)]
    fn with_every_knob() -> Self {
        let mut world = Self::new();
        let empty = world.root.join("no-fifos");
        std::fs::create_dir(&empty).unwrap();
        let absent = world.root.join("not-there");
        world.knobs = (spyc_jar::knobs::NAMES.iter())
            .filter(|k| **k != test_jars::LIFELINE)
            .map(|k| {
                let v = match *k {
                    k if k.ends_with("_DIR") => empty.clone().into_os_string(),
                    "SPYC_JAR_HOLD_WRITERS" | "SPYC_ATTACH_HOLD_INPUT" => {
                        absent.clone().into_os_string()
                    }
                    _ => "none-such".into(),
                };
                (*k, v)
            })
            .collect();
        world
    }

    /// A world whose spycs stop at their pause point `point` (`SPYC_PAUSE`,
    /// `SPYC_PAUSE_DIR`), and the FIFO that lets one go on: one stands there
    /// once the FIFO can be opened to write, and goes on as it closes.
    fn pausing_spyc_at(point: &str) -> (Self, PathBuf) {
        let mut world = Self::new();
        let dir = world.root.join("sp");
        std::fs::create_dir(&dir).unwrap();
        let fifo = dir.join(point);
        let made = std::process::Command::new("mkfifo")
            .arg(&fifo)
            .fork_status()
            .unwrap();
        assert!(made.success(), "mkfifo {}", fifo.display());
        world.spyc_pausing = Some(point.to_string());
        (world, fifo)
    }

    /// A world whose jars stop at `point` once the test makes its FIFO
    /// ([`Self::pause_fifo`]).
    fn pausing_at(point: &'static str) -> Self {
        let mut world = Self::new();
        std::fs::create_dir(world.root.join("p")).unwrap();
        world.pausing = Some(point);
        world
    }

    /// Make the FIFO the jars stop at: from now, a jar that reaches the point
    /// waits there for a byte the test writes to it.
    fn pause_fifo(&self) -> PathBuf {
        let fifo = self
            .root
            .join("p")
            .join(self.pausing.expect("a pausing world"));
        let made = std::process::Command::new("mkfifo")
            .arg(&fifo)
            .fork_status()
            .unwrap();
        assert!(made.success(), "mkfifo {}", fifo.display());
        fifo
    }

    fn state(&self) -> PathBuf {
        self.root.join("s")
    }

    fn runtime(&self) -> PathBuf {
        self.root.join("r")
    }

    /// The file each tab's program adds its pid to as it starts.
    fn starts_file(&self) -> PathBuf {
        self.root.join("starts")
    }

    /// Each program start so far: its pid and the directory it started in.
    fn starts(&self) -> Vec<(i32, PathBuf)> {
        std::fs::read_to_string(self.starts_file())
            .unwrap_or_default()
            .lines()
            .filter_map(|l| {
                let (pid, dir) = l.trim().split_once(' ')?;
                Some((pid.parse().ok()?, PathBuf::from(dir)))
            })
            .collect()
    }

    /// A home whose `.spycrc.toml` runs tabs in jars, and opens `tabs` of
    /// them as each project opens, each running a program that marks its
    /// start and where.
    fn home(&self, name: &str, tabs: usize) -> PathBuf {
        let home = self.root.join(name);
        std::fs::create_dir(&home).unwrap();
        let tab = format!(
            "\"sh -c 'echo $$ $(pwd -P) >> {}; exec cat'\"",
            self.starts_file().display()
        );
        let tabs = if tabs > 0 {
            format!("tabs = [{}]\n", vec![tab; tabs].join(", "))
        } else {
            String::new()
        };
        std::fs::write(
            home.join(".spycrc.toml"),
            format!("[pane]\njars = true\n{tabs}"),
        )
        .unwrap();
        home
    }

    /// A project directory, with a file whose name a frame of it shows.
    fn project(&self, name: &str) -> PathBuf {
        let dir = self.root.join(name);
        std::fs::create_dir(&dir).unwrap();
        std::fs::write(dir.join(format!("{name}-files.txt")), "x").unwrap();
        dir
    }

    fn env(&self, home: &Path) -> Vec<(&'static str, std::ffi::OsString)> {
        let at = |d: &str| self.root.join(d).into_os_string();
        let mut env = vec![
            ("HOME", home.as_os_str().to_owned()),
            ("XDG_STATE_HOME", at("s")),
            ("XDG_CONFIG_HOME", at("c")),
            ("XDG_DATA_HOME", at("d")),
            ("XDG_CACHE_HOME", at("k")),
            ("XDG_RUNTIME_DIR", at("r")),
            ("TMPDIR", at("r")),
            ("PATH", "/usr/bin:/bin".into()),
            ("SHELL", "/bin/sh".into()),
            ("TERM", "xterm-256color".into()),
        ];
        env.extend(profile_file().map(|f| ("LLVM_PROFILE_FILE", f)));
        if let Some(point) = self.pausing {
            env.push(("SPYC_JAR_PAUSE", point.into()));
            env.push(("SPYC_JAR_PAUSE_DIR", at("p")));
        }
        if let Some(point) = &self.spyc_pausing {
            env.push(("SPYC_PAUSE", point.into()));
            env.push(("SPYC_PAUSE_DIR", at("sp")));
        }
        env.extend((self.release_wait_ms).map(|ms| ("SPYC_RELEASE_ANSWER_WAIT_MS", ms.into())));
        env.extend((self.release_loop_wait_ms).map(|ms| ("SPYC_RELEASE_LOOP_WAIT_MS", ms.into())));
        env.extend(self.knobs.iter().cloned());
        env
    }

    /// Every tab jar's socket.
    fn jars(&self) -> Vec<PathBuf> {
        sockets_in(&self.runtime().join("spyc/jars"))
    }

    /// Every session jar's socket.
    fn sessions(&self) -> Vec<PathBuf> {
        sockets_in(&self.runtime().join("spyc/sessions"))
    }

    /// Every session saved.
    fn saved(&self) -> Vec<Saved> {
        std::fs::read_dir(self.state().join("spyc/sessions"))
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| e.path().extension().is_some_and(|x| x == "json"))
            .filter_map(|e| {
                let text = std::fs::read_to_string(e.path()).ok()?;
                Saved::parse(&serde_json::from_str(&text).ok()?)
            })
            .collect()
    }

    /// Whether spyc `pid` said it died at `point`: on `terminal`, or in
    /// the log its standard error went to while it drew.
    fn fault_said(&self, pid: i32, point: &str, terminal: &str) -> bool {
        let point = if point.contains(':') {
            point.to_string()
        } else {
            format!("{point}:1")
        };
        let said = format!("handover fault at {point},");
        terminal.contains(&said)
            || std::fs::read_to_string(self.state().join(format!("spyc/stderr/{pid}.log")))
                .is_ok_and(|log| log.contains(&said))
    }
}

impl Drop for World {
    fn drop(&mut self) {
        for socket in self.jars().iter().chain(&self.sessions()) {
            // Best effort: ending what a test left waits on no jar.
            let pid = |key| described(socket, key).and_then(|p| p.parse().ok());
            if let Some(p) = pid("program_pid").and_then(rustix::process::Pid::from_raw) {
                let _ = rustix::process::kill_process_group(p, rustix::process::Signal::KILL);
                let _ = rustix::process::kill_process(p, rustix::process::Signal::KILL);
            }
            if let Some(p) = pid("pid").and_then(rustix::process::Pid::from_raw) {
                let _ = rustix::process::kill_process(p, rustix::process::Signal::KILL);
            }
        }
    }
}

fn sockets_in(dir: &Path) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "sock"))
        .collect();
    out.sort();
    out
}

fn described(socket: &Path, key: &str) -> Option<String> {
    spyc_jar::client::describe(socket)
        .ok()?
        .into_iter()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v)
}

fn pid_of(socket: &Path, key: &str) -> Option<i32> {
    described(socket, key).and_then(|p| p.parse().ok())
}

fn alive(pid: i32) -> bool {
    rustix::process::Pid::from_raw(pid)
        .is_some_and(|p| rustix::process::test_kill_process(p).is_ok())
}

/// A saved session, as far as these tests read it.
#[derive(Debug)]
struct Saved {
    name: String,
    pid: Option<i32>,
    epoch: u64,
    jars: Vec<PathBuf>,
    /// How many tabs and tasks it holds, with a jar or without.
    held: usize,
}

impl Saved {
    fn parse(v: &serde_json::Value) -> Option<Self> {
        fn walk(v: &serde_json::Value, out: &mut Vec<PathBuf>) {
            match v {
                serde_json::Value::Object(o) => {
                    if let Some(s) = o.get("jar_socket").and_then(|s| s.as_str()) {
                        out.push(PathBuf::from(s));
                    }
                    o.values().for_each(|v| walk(v, out));
                }
                serde_json::Value::Array(a) => a.iter().for_each(|v| walk(v, out)),
                _ => {}
            }
        }
        // Its tabs' jars and its tasks'.
        let mut jars = Vec::new();
        walk(v.get("projects")?, &mut jars);
        if let Some(tasks) = v.get("tasks") {
            walk(tasks, &mut jars);
        }
        let tabs: usize = v
            .get("projects")?
            .as_array()?
            .iter()
            .filter_map(|p| p.get("tabs")?.as_array().map(Vec::len))
            .sum();
        let tasks = v
            .get("tasks")
            .and_then(serde_json::Value::as_array)
            .map_or(0, Vec::len);
        Some(Self {
            name: v.get("name")?.as_str()?.to_string(),
            pid: v
                .get("pid")
                .and_then(serde_json::Value::as_i64)
                .and_then(|p| i32::try_from(p).ok()),
            epoch: v.get("epoch_secs")?.as_u64()?,
            jars,
            held: tabs + tasks,
        })
    }

    /// Whether the spyc it names runs.
    fn running(&self) -> bool {
        self.pid.is_some_and(alive)
    }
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
        std::process::Command::new("lsof")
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

/// `spyc ARGS` on a PTY of the test's own, answering spyc's queries as a
/// terminal would. Killed when it drops.
struct Spyc {
    child: Box<dyn portable_pty::Child + Send + Sync>,
    /// Its PTY's master, open until it drops, so the PTY's modes can be read
    /// once spyc has gone.
    _master: Arc<Mutex<Box<dyn portable_pty::MasterPty + Send>>>,
    seen: Arc<Mutex<Vec<u8>>>,
    keys: Arc<Mutex<Box<dyn Write + Send>>>,
    /// Ends when its terminal's reader has read the PTY to its end.
    read_out: mpsc::Receiver<()>,
    /// Its PTY's name, to say who has it open.
    tty: Option<PathBuf>,
}

impl Spyc {
    fn start(
        world: &World,
        exe: &Path,
        (home, cwd): (&Path, &Path),
        args: &[&str],
        fault: Option<&str>,
    ) -> Self {
        let fault: Vec<(&str, &str)> = fault
            .map(|point| ("SPYC_HANDOVER_FAULT", point))
            .into_iter()
            .collect();
        Self::start_with(world, exe, (home, cwd), args, &fault)
    }

    /// [`Self::start`], with `vars` set besides the world's.
    fn start_with(
        world: &World,
        exe: &Path,
        (home, cwd): (&Path, &Path),
        args: &[&str],
        vars: &[(&str, &str)],
    ) -> Self {
        let pair = native_pty_system()
            .openpty(PtySize {
                rows: 30,
                cols: 120,
                pixel_width: 0,
                pixel_height: 0,
            })
            .unwrap_or_else(|e| panic!("no PTY for spyc: {e:#}"));
        let mut cmd = CommandBuilder::new(exe);
        cmd.args(args);
        cmd.cwd(cwd);
        cmd.env_clear();
        cmd.env(test_jars::LIFELINE, test_jars::lifeline());
        for (k, v) in world.env(home) {
            cmd.env(k, v);
        }
        for (k, v) in vars {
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
        {
            let (seen, keys) = (Arc::clone(&seen), Arc::clone(&keys));
            let kept = Arc::clone(&master);
            std::thread::spawn(move || {
                let _master = kept;
                let _reading = reading;
                let mut buf = [0u8; 8192];
                while let Ok(n) = reader.read(&mut buf) {
                    if n == 0 {
                        break;
                    }
                    let chunk = &buf[..n];
                    for (query, answer) in ANSWERS {
                        let asked = chunk.windows(query.len()).filter(|w| w == query).count();
                        for _ in 0..asked {
                            let _ = keys.lock().unwrap().write_all(answer);
                        }
                    }
                    seen.lock().unwrap().extend_from_slice(chunk);
                }
            });
        }
        Self {
            child,
            _master: master,
            seen,
            keys,
            read_out,
            tty,
        }
    }

    /// Whether its terminal is in raw mode: no line editing, no echo.
    fn raw(&self) -> bool {
        use rustix::fs::{Mode, OFlags};
        use rustix::termios::LocalModes;
        let tty = self.tty.as_deref().expect("the PTY's name");
        let fd = rustix::fs::open(tty, OFlags::RDWR | OFlags::NOCTTY, Mode::empty())
            .unwrap_or_else(|e| panic!("open {}: {e}", tty.display()));
        let modes = rustix::termios::tcgetattr(&fd).expect("the PTY's modes");
        !modes
            .local_modes
            .intersects(LocalModes::ICANON | LocalModes::ECHO)
    }

    fn pid(&self) -> i32 {
        i32::try_from(self.child.process_id().unwrap()).unwrap()
    }

    fn text(&self) -> String {
        String::from_utf8_lossy(&self.seen.lock().unwrap()).into_owned()
    }

    /// The last of what it showed.
    fn tail(&self) -> String {
        let text = self.text();
        let at = text.len().saturating_sub(2000);
        let at = (at..text.len())
            .find(|&i| text.is_char_boundary(i))
            .unwrap_or(0);
        format!("the terminal last showed:\n{:?}", &text[at..])
    }

    fn type_keys(&self, keys: &[u8]) {
        let mut w = self.keys.lock().unwrap();
        // A key racing an exit meets a closed PTY: nothing to tell.
        let _ = w.write_all(keys).and_then(|()| w.flush());
    }

    /// Wait for it to draw `needle` after it last took the screen.
    fn wait_drawn(&self, needle: &str) {
        eventually(
            &format!("spyc draws {needle}"),
            || {
                let text = self.text();
                text.rfind(ALT_SCREEN)
                    .is_some_and(|at| text[at..].contains(needle))
            },
            || self.tail(),
        );
    }

    /// Wait for it to exit, and say how.
    fn exit(&mut self) -> portable_pty::ExitStatus {
        let mut status = None;
        let seen = Arc::clone(&self.seen);
        let child = &mut self.child;
        eventually(
            "spyc exits",
            || {
                status = child.try_wait().unwrap();
                status.is_some()
            },
            || {
                let text = String::from_utf8_lossy(&seen.lock().unwrap()).into_owned();
                let at = text.len().saturating_sub(2000);
                let at = (at..text.len())
                    .find(|&i| text.is_char_boundary(i))
                    .unwrap_or(0);
                format!("the terminal last showed:\n{:?}", &text[at..])
            },
        );
        // A process can exit with what it wrote still in its PTY, unread
        // (#1493): what it showed is read once its terminal's reader has read
        // the PTY to its end (EOF, or EIO on Linux).
        let mut patience = patience::Patience::new("spyc's terminal's reader to reach its end");
        while self.read_out.recv_timeout(READ_POLL) == Err(mpsc::RecvTimeoutError::Timeout) {
            patience.tick(|| holding(self.tty.as_deref()));
        }
        status.unwrap()
    }

    /// Wait for it to die at `point`: killed, as a crash would end it, and
    /// saying it was the point.
    fn killed_at(&mut self, world: &World, point: &str) {
        let pid = self.pid();
        let status = self.exit();
        assert!(
            status.signal().is_some_and(|s| s.starts_with("Killed")),
            "spyc wasn't killed at {point}: {status:?}; {}",
            self.tail()
        );
        assert!(
            world.fault_said(pid, point, &self.text()),
            "spyc died, but not at {point}; {}",
            self.tail()
        );
    }
}

impl Drop for Spyc {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// A terminal attached to a session's own jar, as `spyc attach` attaches
/// one: what it was sent, and spyc's queries answered.
struct Terminal {
    seen: Arc<Mutex<Vec<u8>>>,
    tx: Sender,
}

impl Terminal {
    fn attach(world: &World, socket: &Path) -> Self {
        let stem = socket.file_stem().unwrap();
        let token =
            spyc_jar::client::read_token_file(&world.state().join("spyc/jar-tokens").join(stem))
                .unwrap();
        let (client, welcome) = connect_jar(socket, Role::Owner, &token);
        let Msg::Welcome { head, .. } = welcome else {
            panic!("expected a welcome, got {welcome:?}");
        };
        let (mut rx, tx) = client.split();
        tx.send(&Msg::Replay { from: head }).unwrap();
        tx.send(&Msg::Resize {
            rows: 30,
            cols: 120,
            px_w: 0,
            px_h: 0,
        })
        .unwrap();
        let seen = Arc::new(Mutex::new(Vec::new()));
        {
            let (seen, tx) = (Arc::clone(&seen), tx.clone());
            std::thread::spawn(move || {
                while let Ok(msg) = rx.recv(Duration::from_millis(200)) {
                    match msg {
                        Some(Msg::Output { offset, bytes }) => {
                            for (query, answer) in ANSWERS {
                                let asked =
                                    bytes.windows(query.len()).filter(|w| w == query).count();
                                for _ in 0..asked {
                                    let _ = tx.send(&Msg::Input {
                                        bytes: answer.to_vec(),
                                    });
                                }
                            }
                            seen.lock().unwrap().extend_from_slice(&bytes);
                            let _ = tx.send(&Msg::Ack {
                                offset: offset + bytes.len() as u64,
                            });
                        }
                        Some(Msg::Exited { .. }) => {
                            let _ = tx.send(&Msg::AckExit);
                        }
                        _ => {}
                    }
                }
            });
        }
        Self { seen, tx }
    }

    fn text(&self) -> String {
        String::from_utf8_lossy(&self.seen.lock().unwrap()).into_owned()
    }

    fn type_keys(&self, keys: &[u8]) {
        let _ = self.tx.send(&Msg::Input {
            bytes: keys.to_vec(),
        });
    }
}

/// What ran before the fault: every jar and the pid of its program, every
/// program start, and the spycs that still run after it and own jars.
struct Before {
    jars: BTreeMap<PathBuf, i32>,
    starts: Vec<(i32, PathBuf)>,
    owners: Vec<i32>,
}

/// Wait for each spyc in `owning` to own its number of jars, and no other
/// jar to run, each program started once, and for each a saved session to
/// name all its jars (its last autosave, which a crash leaves behind): what
/// runs before the fault. Every jar under the test's directory is in it, the
/// ones a handover moves and the ones that stay.
fn running(world: &World, owning: &[(i32, usize)]) -> Before {
    let total: usize = owning.iter().map(|(_, n)| n).sum();
    let owned = || {
        let jars = world.jars();
        jars.len() == total
            && world.starts().len() == total
            && owning.iter().all(|&(owner, n)| {
                let mine: Vec<&PathBuf> = jars
                    .iter()
                    .filter(|s| pid_of(s, "owner_pid") == Some(owner))
                    .collect();
                mine.len() == n
                    && world
                        .saved()
                        .iter()
                        .any(|m| mine.iter().all(|j| m.jars.contains(j)))
            })
    };
    eventually(&format!("{owning:?} own their jars, saved"), owned, || {
        let owners: Vec<_> = world.jars().iter().map(|s| described(s, "owner")).collect();
        format!(
            "jars {:?}, owners {owners:?}, starts {:?}",
            world.jars(),
            std::fs::read_to_string(world.starts_file())
        )
    });
    let jars = world
        .jars()
        .into_iter()
        .map(|s| {
            let program = answered_pid(&s, "program_pid");
            (s, program)
        })
        .collect();
    let mut starts = world.starts();
    starts.sort();
    Before {
        jars,
        starts,
        owners: Vec::new(),
    }
}

/// No jar lost, no program started twice: every program that ran still
/// runs, in the jar it had, and no program has started since, anywhere.
fn nothing_lost(world: &World, before: &Before, when: &str) {
    for (socket, program) in &before.jars {
        if let Err(why) = program_held(socket, *program) {
            panic!("{when}: {why}");
        }
    }
    let mut starts = world.starts();
    starts.sort();
    assert_eq!(starts, before.starts, "{when}: a program started again");
}

/// Whether the jar at `socket` still holds `program`, running, on
/// evidence: the program's pid gone, or the jar naming another program, or
/// none, or the jar gone. A jar slow to answer is asked again, never taken
/// for a loss (#1463).
fn program_held(socket: &Path, program: i32) -> Result<(), String> {
    let at = socket.display();
    match ask(socket, "program_pid") {
        Said::Is(Some(p)) if p == program.to_string() => {}
        Said::Is(named) => {
            return Err(format!(
                "the jar at {at} lost its program: it names {named:?}, not {program}"
            ));
        }
        Said::Gone => {
            return Err(format!(
                "the jar at {at} is gone (its lock is free, or its files are gone); program {program} runs: {}",
                alive(program)
            ));
        }
    }
    if !alive(program) {
        return Err(format!("program {program} ended"));
    }
    Ok(())
}

/// What a jar said when asked for a field.
#[derive(Debug)]
enum Said {
    /// It answered: the field's value, if it has one.
    Is(Option<String>),
    /// Its lock is free, or its socket and lock file are gone: no jar runs
    /// there.
    Gone,
}

/// Ask the jar at `socket` for `key` until it answers or its lock shows it
/// gone ([`patience`]): a describe that misses its own short bound is no
/// answer, under load.
fn ask(socket: &Path, key: &str) -> Said {
    let mut patience =
        patience::Patience::new(format!("the jar at {} to say its {key}", socket.display()));
    loop {
        let why = match spyc_jar::client::describe(socket) {
            Ok(fields) => {
                return Said::Is(fields.into_iter().find(|(k, _)| k == key).map(|(_, v)| v));
            }
            Err(e) => format!("{e:#}"),
        };
        let lock = spyc_jar::lock::state(socket);
        // A jar that ended well removes its socket, then its lock file, so a
        // lock unread for want of its file, with the socket gone, is gone too.
        let removed = !socket.exists() && !spyc_jar::lock::path(socket).exists();
        if lock == spyc_jar::lock::LockState::Free || removed {
            return Said::Gone;
        }
        patience.tick(|| format!("{why}; its lock {lock:?}"));
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// The pid the jar at `socket` names as `key`, asked until it answers; a
/// jar that is gone or names none fails, saying which.
fn answered_pid(socket: &Path, key: &str) -> i32 {
    match ask(socket, key) {
        Said::Is(Some(v)) => v
            .parse()
            .unwrap_or_else(|_| panic!("the jar at {} names {key} {v:?}", socket.display())),
        said => panic!("no {key} from the jar at {}: {said:?}", socket.display()),
    }
}

/// The pid of the jar at `socket`'s owner, asked until it answers: `None`
/// for no owner, or a jar that is gone.
fn answered_owner(socket: &Path) -> Option<i32> {
    match ask(socket, "owner_pid") {
        Said::Is(v) => v.and_then(|v| v.parse().ok()),
        Said::Gone => None,
    }
}

/// A jar that is slow to answer, its program running, hasn't lost it: a
/// describe that misses its bound is no evidence (#1463). The jar is stopped
/// for longer than one describe waits, then continued.
#[test]
fn a_jar_slow_to_answer_has_not_lost_its_program() {
    use rustix::process::{Pid, Signal, kill_process};
    let world = World::new();
    let socket = world.runtime().join("spyc/jars/slow.sock");
    let jar = test_jars::tie(&mut std::process::Command::new(env!(
        "CARGO_BIN_EXE_spyc-jar"
    )))
    .args(["--wire", "1"])
    .stdin(std::process::Stdio::piped())
    .stdout(std::process::Stdio::null())
    .stderr(std::process::Stdio::null())
    .fork_spawn()
    .unwrap();
    let mut jar = test_jars::Ending(jar);
    jar.0
        .stdin
        .take()
        .unwrap()
        .write_all(
            &spyc_jar::cli::Start {
                token: b"slow-jar-token-0123456789".to_vec(),
                socket: socket.clone(),
                cwd: None,
                rows: 24,
                cols: 80,
                hold: None,
                exit_linger: None,
                argv: ["/bin/sh", "-c", "exec cat"].map(String::from).to_vec(),
            }
            .encode(),
        )
        .unwrap();
    let mut program = None;
    eventually(
        "the jar names its program",
        || {
            program = pid_of(&socket, "program_pid");
            program.is_some()
        },
        String::new,
    );
    let program = program.unwrap();
    let pid = Pid::from_raw(i32::try_from(jar.0.id()).unwrap()).unwrap();
    kill_process(pid, Signal::STOP).unwrap();
    let woken = std::thread::spawn(move || {
        std::thread::sleep(SLOW_JAR);
        let _ = kill_process(pid, Signal::CONT);
    });
    let held = program_held(&socket, program);
    woken.join().unwrap();
    test_jars::end_jar(&mut jar.0, u32::try_from(program).ok());
    assert_eq!(held, Ok(()), "a jar that answered late");
}

/// A jar that ended well, its socket and lock file removed, is gone to
/// `ask` at once, not asked until the hang guard (#1463).
#[test]
fn a_jar_that_ended_well_is_gone_at_once() {
    let world = World::new();
    let socket = world.runtime().join("spyc/jars/ended.sock");
    assert!(
        matches!(ask(&socket, "program_pid"), Said::Gone),
        "no socket and no lock file read as a jar that runs"
    );
}

/// How long the slow jar is stopped: past one describe's wait for a
/// welcome and its answer.
const SLOW_JAR: Duration = Duration::from_secs(9);

/// Wait for every jar in `jars` to be owned by `owner`.
fn wait_owned(world: &World, jars: &[PathBuf], owner: i32) {
    eventually(
        &format!("spyc {owner} takes back {jars:?}"),
        || jars.iter().all(|s| pid_of(s, "owner_pid") == Some(owner)),
        || {
            let owners: Vec<_> = jars
                .iter()
                .map(|s| (described(s, "owner"), described(s, "owner_pid")))
                .collect();
            format!("owners {owners:?}; jars now {:?}", world.jars())
        },
    );
}

/// Wait for spyc `pid` to have settled what it holds after taking back
/// `took`: its own session saved, naming them, which it saves only after
/// the restore made every tab and task it will hold. Then that save holds
/// nothing but jars that ran before the fault: a tab or task beyond them
/// (one started afresh, a startup tab seeded under a restore) is a start.
fn settled(world: &World, pid: i32, took: &[PathBuf], before: &Before) {
    let mut own = None;
    eventually(
        &format!("spyc {pid} saves the session it took back"),
        || {
            own = world
                .saved()
                .into_iter()
                .find(|m| m.pid == Some(pid) && took.iter().all(|j| m.jars.contains(j)));
            own.is_some()
        },
        || format!("{:?}", world.saved()),
    );
    let own = own.unwrap();
    let foreign: Vec<&PathBuf> = own
        .jars
        .iter()
        .filter(|j| !before.jars.contains_key(*j))
        .collect();
    assert!(
        own.held == own.jars.len() && foreign.is_empty(),
        "spyc {pid} holds more than it took back: {} tabs and tasks, jars {:?}, \
         not from before the fault {foreign:?}",
        own.held,
        own.jars
    );
    // Each jar its session names is its own: one another spyc owns, named
    // here too, is a project or tab two running spycs both hold (#2037).
    let elsewhere: Vec<(&PathBuf, Option<i32>)> = own
        .jars
        .iter()
        .map(|j| (j, pid_of(j, "owner_pid")))
        .filter(|(_, owner)| *owner != Some(pid))
        .collect();
    assert!(
        elsewhere.is_empty(),
        "spyc {pid}'s session names jars it doesn't own, with their owners: {elsewhere:?}; \
         saved {:?}",
        world.saved()
    );
}

/// What spyc `pid` has noted in its session's event log since its start:
/// the lines after its "started, pid" line, in the file that holds them now
/// (a restore carries a log to the restored session's file).
fn noted_by(world: &World, pid: i32) -> Vec<String> {
    // A line is the time, the kind and what happened, then a tab before
    // where and which ids.
    let what = |line: &str| line.split('\t').next().unwrap_or(line).to_string();
    let start = format!(" started, pid {pid}");
    let logs = std::fs::read_dir(world.state().join("spyc/events"));
    for entry in logs.into_iter().flatten().flatten() {
        let text = std::fs::read_to_string(entry.path()).unwrap_or_default();
        let lines: Vec<String> = text.lines().map(what).collect();
        if let Some(at) = lines.iter().position(|l| l.ends_with(&start)) {
            return lines[at + 1..]
                .iter()
                .take_while(|l| !l.contains(" started, pid "))
                .cloned()
                .collect();
        }
    }
    Vec::new()
}

/// The number the `-r` picker shows on session `name`'s row: the `[N]`
/// nearest before the name's last appearance. Read off what was drawn, where
/// a cell left blank may be a cursor move rather than a space.
fn picker_number(text: &str, name: &str) -> Option<u8> {
    let at = text.rfind(name)?;
    let row = &text.as_bytes()[at.saturating_sub(64)..at];
    (2..row.len())
        .rev()
        .find(|&i| row[i] == b']' && row[i - 1].is_ascii_digit() && row[i - 2] == b'[')
        .map(|i| row[i - 1])
}

/// How the session comes back once spyc has died at the point.
#[derive(Clone, Copy, Debug)]
enum Back {
    /// `spyc -r` takes every jar back.
    Restore,
    /// The session's own jar runs, and its spyc takes back the jars its
    /// session names; `spyc -r` takes any other back.
    Attach,
}

/// The session whose own jar runs takes back the jars it names, and
/// `spyc attach` reaches it, drawing `shown`: the spyc there. The client is
/// ended, not detached: a pop-up of that spyc's (the jars a crash left
/// running) may be up, and would take the `^d`.
fn attach_back(world: &World, shown: &str, before: &Before) -> i32 {
    eventually(
        "one session jar runs",
        || world.sessions().len() == 1 && pid_of(&world.sessions()[0], "program_pid").is_some(),
        || format!("{:?}", world.sessions()),
    );
    let sessions = world.sessions();
    let socket = &sessions[0];
    let name = socket.file_stem().unwrap().to_string_lossy().into_owned();
    let spyc = answered_pid(socket, "program_pid");
    let saved = world.saved();
    let named: Vec<PathBuf> = saved
        .iter()
        .filter(|m| m.name == name)
        .max_by_key(|m| m.epoch)
        .map_or_default(|m| m.jars.clone());
    assert!(!named.is_empty(), "session {name} names no jar: {saved:?}");
    wait_owned(world, &named, spyc);
    settled(world, spyc, &named, before);
    let home = world.home("attach-home", 0);
    let attach = Spyc::start(
        world,
        Path::new(env!("CARGO_BIN_EXE_spyc")),
        (&home, &world.root),
        &["attach", &name],
        None,
    );
    attach.wait_drawn(shown);
    drop(attach);
    wait_owned(world, &named, spyc);
    spyc
}

/// Bring every jar of `before` back, as `back` says: the spycs `spyc -r`
/// started, which own them while they run. Each runs from a home that opens
/// startup tabs, which a restore must not start: a start shows.
fn bring_back(world: &World, before: &Before, back: Back) -> Vec<Spyc> {
    let mut owners: Vec<i32> = before.owners.clone();
    if matches!(back, Back::Attach) {
        owners.push(attach_back(world, "alpha-files.txt", before));
    }
    let mut restored = Vec::new();
    for round in 0.. {
        let unowned: Vec<PathBuf> = before
            .jars
            .keys()
            .filter(|s| !answered_owner(s).is_some_and(|o| owners.contains(&o)))
            .cloned()
            .collect();
        if unowned.is_empty() {
            break;
        }
        assert!(round < 4, "jars nobody takes back: {unowned:?}");
        let saved = world.saved();
        let pick = saved
            .iter()
            .filter(|m| !m.running())
            .max_by_key(|m| {
                (
                    unowned.iter().filter(|j| m.jars.contains(j)).count(),
                    m.epoch,
                )
            })
            .filter(|m| unowned.iter().any(|j| m.jars.contains(j)))
            .unwrap_or_else(|| panic!("no saved session names {unowned:?}: {saved:?}"));
        let home = world.home(&format!("restore-{round}"), TABS);
        let started = world.starts().len();
        let r = Spyc::start(
            world,
            Path::new(env!("CARGO_BIN_EXE_spyc")),
            (&home, &world.root),
            &["-r"],
            None,
        );
        let mut number = None;
        eventually(
            &format!("the -r picker lists {}", pick.name),
            || {
                number = picker_number(&r.text(), &pick.name);
                number.is_some()
            },
            || r.tail(),
        );
        // What it did with each of the home's startup tabs, it says in its
        // session's event log as it starts: a restore opens none of them, and
        // notes each. Opened ones are waited for too, so their start shows
        // however soon the restore closes them.
        let (mut declined, mut opened) = (0, None);
        eventually(
            "the -r spyc says what it did with each of its startup tabs",
            || {
                let noted = noted_by(world, r.pid());
                declined = noted
                    .iter()
                    .filter(|l| l.contains("startup tab ") && l.contains(" not opened"))
                    .count();
                opened = noted.into_iter().find(|l| l.contains("startup tab(s)"));
                opened.is_some() || declined >= TABS
            },
            || r.tail(),
        );
        if opened.is_some() {
            eventually(
                "the startup tabs the -r spyc opened start",
                || world.starts().len() > started,
                || r.tail(),
            );
        }
        assert!(
            opened.is_none() && declined == TABS,
            "a restore opened its home's startup tabs: {opened:?}; noted {declined} of {TABS} \
             not opened"
        );
        r.type_keys(&[number.unwrap()]);
        let taking: Vec<PathBuf> = unowned
            .iter()
            .filter(|j| pick.jars.contains(j))
            .cloned()
            .collect();
        wait_owned(world, &taking, r.pid());
        settled(world, r.pid(), &taking, before);
        owners.push(r.pid());
        restored.push(r);
    }
    restored
}

/// The handover a case crashes, and what its spyc does to get there.
#[derive(Clone, Copy, Debug)]
enum Handover {
    /// `^d` in a plain spyc.
    Detach,
    /// `^d` in a plain spyc whose session's jar can't start: no socket can
    /// be bound.
    DetachRefused,
    /// `^d` in a plain spyc whose session's jar starts and can't bind its
    /// socket: spyc stays.
    DetachBindFails,
    /// `^d` in a plain spyc whose session's name may be another's, a socket
    /// there: it takes another name and starts again (#1742).
    DetachRenamed,
    /// `:upgrade` in spyc's own jar, a newer spyc installed.
    Upgrade,
    /// `:detach project`, its project one of two, each with its tabs.
    DetachProject,
    /// `:detach project` whose moved session's jar can't start: where the
    /// session jars go is a file.
    DetachProjectRefused,
    /// `:detach tab 1`.
    DetachTab,
    /// `:attach project`, the fault in the spyc that gives its session up.
    AttachProjectGiver,
    /// `:attach project`, the giving spyc's answer never written within its
    /// wait (its socket thread held at `release.answer`, the wait cut to a
    /// second), so it keeps its session; the fault in it.
    AttachProjectUnconfirmed,
    /// `:attach project`, the fault in the spyc that takes it.
    AttachProjectTaker,
    /// `:attach tab`, the fault in the spyc that takes it.
    AttachTabTaker,
}

/// What the crashed spyc runs besides its tabs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Runs {
    /// Its tabs only.
    Tabs,
    /// A background task as well, in a jar of its own.
    Task,
    /// A `!` capture as well, in a jar of its own, run in the foreground of
    /// the session's spyc, which the upgrade is then asked of over MCP: its
    /// keys go to the capture (#1424).
    Capture,
}

/// A row of the table: crash `handover` at `point` (`SPYC_HANDOVER_FAULT`'s
/// value), and bring the session back as `back` says.
struct Case {
    handover: Handover,
    point: &'static str,
    back: Back,
    runs: Runs,
}

impl Case {
    /// The point spyc is killed at; none for a case whose handover runs to
    /// its end, the control that sees what only a finished handover does
    /// (a moved program ended after the crash points have passed).
    fn fault(&self) -> Option<&'static str> {
        Some(self.point).filter(|p| !p.is_empty())
    }

    /// Whether the giving spyc dies after its answer to `spyc/release` is
    /// written: the taking spyc has the session by then, and takes back every
    /// jar as each is let go, by the giver or by its death.
    fn after_the_answer(&self) -> bool {
        matches!(self.handover, Handover::AttachProjectGiver)
            && (self.point.starts_with("release.released")
                || self.point == "release.token-forgotten")
    }

    /// Wait for the crashed spyc to die at the point, or, with none, for the
    /// handover to have run.
    fn ends(&self, world: &World, a: &mut Spyc) {
        if self.fault().is_some() {
            a.killed_at(world, self.point);
        }
    }
}

/// How many cases run at once. Each holds about ten PTYs (its spycs' and
/// its jars'), and macOS has 511 for all of the user's processes: the whole
/// table at once ran out of them under a loaded gate.
const AT_ONCE: usize = 6;

/// The cases running now, and the wake for one waiting its turn.
static RUNNING: Mutex<usize> = Mutex::new(0);
static FREED: std::sync::Condvar = std::sync::Condvar::new();

/// A case's turn, given back when it ends, however it ends.
struct Turn;

impl Turn {
    fn take() -> Self {
        let mut running = RUNNING
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        while *running >= AT_ONCE {
            running = FREED
                .wait(running)
                .unwrap_or_else(std::sync::PoisonError::into_inner);
        }
        *running += 1;
        Self
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        *RUNNING
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) -= 1;
        FREED.notify_one();
    }
}

/// Run a case: start the session, crash it at the point, and check that no
/// jar was lost, no program started twice, and the session comes back.
fn run(case: &Case) {
    let _turn = Turn::take();
    let world = if matches!(case.handover, Handover::AttachProjectUnconfirmed) {
        // The FIFO is never opened: the answer stays unwritten.
        let (mut world, _never) = World::pausing_spyc_at("release.answer");
        world.release_wait_ms = Some("1000");
        world
    } else {
        World::new()
    };
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
    // macOS scans a new executable on its first run: not inside the waits.
    let _ = std::process::Command::new(spyc)
        .arg("--version")
        .fork_output();
    let (before, _alive) = match case.handover {
        Handover::Detach
        | Handover::DetachRefused
        | Handover::DetachBindFails
        | Handover::DetachRenamed => crash_detach(&world, case),
        Handover::Upgrade => crash_upgrade(&world, case),
        Handover::DetachProject | Handover::DetachProjectRefused | Handover::DetachTab => {
            crash_move(&world, case)
        }
        Handover::AttachProjectGiver
        | Handover::AttachProjectUnconfirmed
        | Handover::AttachProjectTaker
        | Handover::AttachTabTaker => crash_attach(&world, case),
    };
    let when = case.fault().unwrap_or("the end of the handover");
    no_check_fired(&world, when);
    nothing_lost(&world, &before, &format!("killed at {when}"));
    let _back = bring_back(&world, &before, case.back);
    nothing_lost(&world, &before, &format!("back after {when}"));
    no_check_fired(&world, &format!("back after {when}"));
}

/// A background task in `a`, run as a capture and sent to the background
/// with `^Z` once it has started, and shown there: a program that marks its
/// start, as each tab's does.
fn start_task(world: &World, a: &Spyc) {
    let started = world.starts().len();
    a.type_keys(
        format!(
            "!echo $$ $(pwd -P) >> {}; exec cat\r",
            world.starts_file().display()
        )
        .as_bytes(),
    );
    eventually(
        "the task's program starts",
        || world.starts().len() > started,
        || a.tail(),
    );
    a.type_keys(b"\x1a");
    // In the background once the pane's divider shows it there, `[1+]` or
    // `[1●]`: until then a key typed would reach the capture's program.
    eventually(
        "spyc draws the task in the background",
        || {
            let text = a.text();
            text.rfind(ALT_SCREEN)
                .is_some_and(|at| text[at..].contains("[1+]") || text[at..].contains("[1\u{25cf}]"))
        },
        || a.tail(),
    );
}

/// A plain spyc in `project` with [`TABS`] tabs, and a task if `runs` says,
/// whose crash is at `fault`: it and how many jars it runs.
fn plain(
    world: &World,
    exe: &Path,
    (home, project): (&str, &str),
    runs: Runs,
    fault: Option<&str>,
) -> (Spyc, usize) {
    let home = world.home(home, TABS);
    let dir = world.project(project);
    let a = Spyc::start(world, exe, (&home, &dir), &[], fault);
    a.wait_drawn(&format!("{project}-files.txt"));
    let mut jars = TABS;
    if runs == Runs::Task {
        start_task(world, &a);
        jars += 1;
    }
    (a, jars)
}

/// A directory no socket can be bound in until this drops.
struct Unbindable(PathBuf);

impl Drop for Unbindable {
    fn drop(&mut self) {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&self.0, std::fs::Permissions::from_mode(0o700));
    }
}

/// `^d` in a plain spyc running [`TABS`] tabs, killed at the point.
fn crash_detach(world: &World, case: &Case) -> (Before, Vec<Spyc>) {
    let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
    let (mut a, jars) = plain(world, spyc, ("ha", "alpha"), case.runs, case.fault());
    let before = running(world, &[(a.pid(), jars)]);
    // Refused: the sessions directory takes no socket, so no session jar
    // can be bound. (Another session's jar at the name is no refusal: the
    // session takes another name, #1742.)
    // Or the start's lock and the jar's are there already, so the jar starts
    // and only its bind fails.
    let refused = matches!(
        case.handover,
        Handover::DetachRefused | Handover::DetachBindFails
    );
    let _unbindable = refused.then(|| {
        use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
        let sessions = world.runtime().join("spyc/sessions");
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&sessions)
            .unwrap();
        if matches!(case.handover, Handover::DetachBindFails) {
            let name = session_name(world);
            for lock in ["starting.lock".to_string(), format!("{name}.sock.lock")] {
                std::fs::write(sessions.join(lock), "").unwrap();
            }
        }
        std::fs::set_permissions(&sessions, std::fs::Permissions::from_mode(0o500)).unwrap();
        Unbindable(sessions)
    });
    // No socket at its name yet, but its jar's lock held by a live process,
    // this test's: another session's jar before it binds, which the look
    // before the save doesn't see, so the start finds the name taken.
    let held = matches!(case.handover, Handover::DetachRenamed).then(|| {
        use std::os::unix::fs::DirBuilderExt;
        let sessions = world.runtime().join("spyc/sessions");
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&sessions)
            .unwrap();
        let at = sessions.join(format!("{}.sock", session_name(world)));
        let lock = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(spyc_jar::lock::path(&at))
            .unwrap();
        rustix::fs::fcntl_lock(&lock, rustix::fs::FlockOperation::NonBlockingLockExclusive)
            .unwrap();
        (at, lock)
    });
    a.type_keys(b"\x04");
    if case.fault().is_none() && refused {
        // Refused, spyc stays with every tab, the session saved as its own
        // again (`detach.kept`'s step run to its end).
        a.wait_drawn(if matches!(case.handover, Handover::DetachBindFails) {
            "jar didn't start"
        } else {
            "can't detach"
        });
        assert!(alive(a.pid()), "spyc left after a refused ^d; {}", a.tail());
        let mut before = before;
        before.owners.push(a.pid());
        return (before, vec![a]);
    }
    if case.fault().is_none() {
        assert!(a.exit().success(), "the ^d failed: {}", a.tail());
    }
    case.ends(world, &mut a);
    if let Some((at, lock)) = held {
        drop(lock);
        std::fs::remove_file(spyc_jar::lock::path(&at)).unwrap();
        if case.fault().is_none() {
            let others: Vec<PathBuf> = world.sessions();
            assert!(
                !others.is_empty() && !others.contains(&at),
                "the ^d ran under no other name: {others:?}"
            );
        }
    }
    (before, Vec::new())
}

/// The name the one spyc running in `world` goes by, from its event log.
fn session_name(world: &World) -> String {
    let dir = world.state().join("spyc/events");
    let logs = || -> Vec<String> {
        std::fs::read_dir(&dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| Some(e.file_name().to_str()?.strip_suffix(".log")?.to_string()))
            .collect()
    };
    eventually(
        "spyc's session keeps its event log",
        || logs().len() == 1,
        || format!("{:?}", logs()),
    );
    logs().remove(0)
}

/// `:upgrade` in the own jar of a session that `^d` started from a spyc
/// installed in the test's own directory, killed at the point once a newer
/// spyc is installed there.
fn crash_upgrade(world: &World, case: &Case) -> (Before, Vec<Spyc>) {
    let bin = world.root.join("bin");
    std::fs::create_dir(&bin).unwrap();
    let installed = bin.join("spyc");
    copy_program(env!("CARGO_BIN_EXE_spyc"), &installed).unwrap();
    copy_program(env!("CARGO_BIN_EXE_spyc-jar"), bin.join("spyc-jar")).unwrap();
    let _ = std::process::Command::new(&installed)
        .arg("--version")
        .fork_output();
    let (mut a, jars) = plain(world, &installed, ("ha", "alpha"), case.runs, case.fault());
    let before = running(world, &[(a.pid(), jars)]);
    a.type_keys(b"\x04");
    assert!(a.exit().success(), "the ^d failed: {}", a.tail());
    eventually(
        "the session's jar runs",
        || world.sessions().len() == 1,
        String::new,
    );
    let socket = world.sessions().remove(0);
    let own = answered_pid(&socket, "program_pid");
    let jars: Vec<PathBuf> = before.jars.keys().cloned().collect();
    wait_owned(world, &jars, own);
    // A newer install: another file at the path spyc runs from.
    let file = std::fs::File::open(&installed).unwrap();
    file.set_modified(std::time::SystemTime::now() + Duration::from_secs(3600))
        .unwrap();
    let terminal = Terminal::attach(world, &socket);
    eventually(
        "spyc draws on the attached terminal",
        || terminal.text().contains("alpha-files.txt"),
        || terminal.text(),
    );
    let before = if case.runs == Runs::Capture {
        let started = world.starts().len();
        terminal.type_keys(
            format!(
                "!echo $$ $(pwd -P) >> {}; exec cat\r",
                world.starts_file().display()
            )
            .as_bytes(),
        );
        eventually(
            "the capture's program starts",
            || world.starts().len() > started,
            || terminal.text(),
        );
        let before = running(world, &[(own, jars.len() + 1)]);
        let name = socket
            .file_stem()
            .and_then(|n| n.to_str())
            .expect("the session's name")
            .to_string();
        let token = std::fs::read_to_string(world.state().join("spyc/jar-tokens").join(&name))
            .expect("the session's token");
        let reply = ask_spyc(
            world,
            own,
            "spyc/upgrade",
            serde_json::json!({ "token": token.trim() }),
        );
        assert!(
            reply.get("error").is_none(),
            "the upgrade was refused: {reply}"
        );
        before
    } else {
        terminal.type_keys(b":upgrade\r");
        before
    };
    if case.fault().is_none() {
        // Run to its end: the new spyc, `exec`ed in place with the same
        // pid, says it started in the session's event log a second time.
        let name = socket.file_stem().unwrap().to_string_lossy().into_owned();
        let log = world.state().join(format!("spyc/events/{name}.log"));
        let started = format!("started, pid {own}");
        eventually(
            "the upgraded spyc starts in the session's jar",
            || {
                std::fs::read_to_string(&log)
                    .is_ok_and(|text| text.matches(started.as_str()).count() >= 2)
            },
            || terminal.text(),
        );
        // The upgraded spyc takes every jar back; the test's own attached
        // client goes first, so no `spyc attach` takes over (and signals) it.
        drop(terminal);
        let mut before = before;
        let taken: Vec<PathBuf> = before.jars.keys().cloned().collect();
        wait_owned(world, &taken, own);
        before.owners.push(own);
        return (before, Vec::new());
    }
    eventually(
        &format!("the session's spyc dies at {}", case.point),
        || !alive(own),
        || terminal.text(),
    );
    assert!(
        world.fault_said(own, case.point, &terminal.text()),
        "the session's spyc died, but not at {}: {:?}",
        case.point,
        terminal.text()
    );
    (before, Vec::new())
}

/// `:detach project` or `:detach tab 1` in a plain spyc, killed at the point.
/// For a project, the spyc runs two, each with [`TABS`] tabs: what stays is
/// checked as what moves is.
fn crash_move(world: &World, case: &Case) -> (Before, Vec<Spyc>) {
    let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
    let (mut a, mut jars) = plain(world, spyc, ("ha", "alpha"), case.runs, case.fault());
    let tab = matches!(case.handover, Handover::DetachTab);
    if !tab {
        let beta = world.project("beta");
        // `Space n`, its offer cleared, and the second project's path: each
        // key taken in turn, the prompt open before the next. Its startup
        // tabs open as the first project's did.
        a.type_keys(b" n\x15");
        a.type_keys(format!("{}\r", beta.display()).as_bytes());
        a.wait_drawn("beta-files.txt");
        jars += TABS;
    }
    let before = running(world, &[(a.pid(), jars)]);
    let refused = matches!(case.handover, Handover::DetachProjectRefused);
    if refused {
        let sessions = world.runtime().join("spyc/sessions");
        if sessions.is_dir() {
            std::fs::remove_dir(&sessions).unwrap();
        }
        std::fs::write(&sessions, "").unwrap();
    }
    if tab {
        a.type_keys(b":detach tab 1\r");
    } else {
        a.type_keys(b":detach project alpha\r");
    }
    if refused && case.fault().is_none() {
        // Refused, spyc stays with both projects, every jar still its own,
        // and the moved session's file gone, so `spyc -r` offers no copy of
        // it (`move.kept`'s step run to its end).
        a.wait_drawn("didn't start");
        assert!(
            alive(a.pid()),
            "spyc left after a refused detach; {}",
            a.tail()
        );
        for socket in before.jars.keys() {
            assert_eq!(
                answered_owner(socket),
                Some(a.pid()),
                "the jar at {} was let go, though the moved session's jar didn't start; {}",
                socket.display(),
                a.tail()
            );
        }
        let saved = world.saved();
        assert!(
            !saved.iter().any(|m| m.pid.is_none()),
            "the moved session's file stays, naming jars the spyc that kept them owns: {saved:?}"
        );
        let mut before = before;
        before.owners.push(a.pid());
        return (before, vec![a]);
    }
    if case.fault().is_none() {
        // The spyc runs on, owning what stays.
        let mut before = before;
        before.owners.push(a.pid());
        return (before, vec![a]);
    }
    case.ends(world, &mut a);
    (before, Vec::new())
}

/// `:attach project` or `:attach tab` of a session `^d` detached with
/// [`TABS`] tabs, by a spyc running [`TABS`] tabs of its own, killed at the
/// point in the spyc that gives the session up or the one that takes it.
/// The spycs that still run.
fn crash_attach(world: &World, case: &Case) -> (Before, Vec<Spyc>) {
    let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
    let giver = matches!(
        case.handover,
        Handover::AttachProjectGiver | Handover::AttachProjectUnconfirmed
    );
    let (mut b, _) = plain(
        world,
        spyc,
        ("hb", "beta"),
        Runs::Tabs,
        if giver { case.fault() } else { None },
    );
    let theirs = running(world, &[(b.pid(), TABS)]);
    b.type_keys(b"\x04");
    assert!(b.exit().success(), "the ^d failed: {}", b.tail());
    eventually(
        "the session's jar runs",
        || world.sessions().len() == 1,
        String::new,
    );
    let socket = world.sessions().remove(0);
    let name = socket.file_stem().unwrap().to_string_lossy().into_owned();
    let own = answered_pid(&socket, "program_pid");
    let jars: Vec<PathBuf> = theirs.jars.keys().cloned().collect();
    wait_owned(world, &jars, own);

    let (mut a, _) = plain(
        world,
        spyc,
        ("ha", "alpha"),
        Runs::Tabs,
        if giver { None } else { case.fault() },
    );
    let mut before = running(world, &[(own, TABS), (a.pid(), TABS)]);
    let what = if matches!(case.handover, Handover::AttachTabTaker) {
        "tab"
    } else {
        "project"
    };
    a.type_keys(format!(":attach {what} {name}\r").as_bytes());
    if case.fault().is_none() {
        // The taking spyc runs on, owning every jar; the giving one quits.
        let all: Vec<PathBuf> = before.jars.keys().cloned().collect();
        wait_owned(world, &all, a.pid());
        eventually("the giving spyc quits", || !alive(own), || a.tail());
        before.owners.push(a.pid());
        return (before, vec![a]);
    }
    if giver {
        eventually(
            &format!("the giving spyc dies at {}", case.point),
            || !alive(own),
            || a.tail(),
        );
        assert!(
            world.fault_said(own, case.point, ""),
            "the giving spyc died, but not at {}",
            case.point
        );
        // The taking spyc runs on, owning its own tabs' jars, and every jar
        // once the giver had answered.
        if case.after_the_answer() {
            let all: Vec<PathBuf> = before.jars.keys().cloned().collect();
            wait_owned(world, &all, a.pid());
        }
        before.owners.push(a.pid());
        (before, vec![a])
    } else {
        case.ends(world, &mut a);
        (before, Vec::new())
    }
}

/// Ask spyc `pid` `method` with `params` on its MCP socket, as `spyc attach`
/// asks: its reply.
fn ask_spyc(world: &World, pid: i32, method: &str, params: serde_json::Value) -> serde_json::Value {
    use std::io::BufRead;
    let sock = world.state().join(format!("spyc/mcp-{pid}.sock"));
    let mut stream = None;
    eventually(
        "spyc's MCP socket accepts",
        || {
            stream = std::os::unix::net::UnixStream::connect(&sock).ok();
            stream.is_some()
        },
        String::new,
    );
    let mut stream = stream.expect("connected");
    stream.set_read_timeout(Some(patience::HANG_GUARD)).unwrap();
    spyc_jar::patience::install_hang_sampler();
    let body = serde_json::json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params })
        .to_string();
    write!(stream, "Content-Length: {}\r\n\r\n{body}", body.len()).unwrap();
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
    serde_json::from_slice(&reply).unwrap()
}

/// `text` as words run together: its escape sequences and its spaces gone,
/// so a line drawn a word at a time can be looked for.
fn squeezed(text: &str) -> String {
    let escape = regex::Regex::new(r"\x1b\[[0-9;?>=]*[ -/]*[@-~]").unwrap();
    escape
        .replace_all(text, "")
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect()
}

/// #1549: an `:attach` takes back every tab whose jar still names the giving
/// spyc as its owner when it asks. The giver has closed its connection but the
/// jar hasn't said so yet; the taker waits on the jar's word that the giver
/// has gone, never taking the giver for another spyc that owns the jar. Here
/// the jars stop as the giver leaves them (`owner-leaving`), so the taker
/// asks while each still names it.
#[test]
fn an_attach_takes_back_tabs_whose_jars_still_name_the_giver() {
    let _turn = Turn::take();
    let world = World::pausing_at("owner-leaving");
    let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
    let _ = std::process::Command::new(spyc)
        .arg("--version")
        .fork_output();
    let (mut b, _) = plain(&world, spyc, ("hb", "beta"), Runs::Tabs, None);
    let theirs = running(&world, &[(b.pid(), TABS)]);
    b.type_keys(b"\x04");
    assert!(b.exit().success(), "the ^d failed: {}", b.tail());
    eventually(
        "the session's jar runs",
        || world.sessions().len() == 1,
        String::new,
    );
    let socket = world.sessions().remove(0);
    let name = socket.file_stem().unwrap().to_string_lossy().into_owned();
    let giver = answered_pid(&socket, "program_pid");
    let jars: Vec<PathBuf> = theirs.jars.keys().cloned().collect();
    wait_owned(&world, &jars, giver);

    let (a, _) = plain(&world, spyc, ("ha", "alpha"), Runs::Tabs, None);
    let fifo = world.pause_fifo();
    a.type_keys(format!(":attach tab {name}\r").as_bytes());
    // The taker has asked a jar that still names the giver: its tab says so,
    // a word at a time.
    let named = format!("(pid{giver})");
    eventually(
        "the taker's tab names the giver",
        || squeezed(&a.text()).contains(&named),
        || a.tail(),
    );
    // A byte for each jar that may wait there; the FIFO goes, so a jar that
    // reaches the point later passes it.
    let mut go = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(&fifo)
        .unwrap();
    go.write_all(&[0; TABS]).unwrap();
    std::fs::remove_file(&fifo).unwrap();
    drop(go);
    wait_owned(&world, &jars, a.pid());
}

/// A session `^d` detached from a plain spyc running [`TABS`] tabs, whose
/// spyc in the session's jar has `fault` (`SPYC_HANDOVER_FAULT`), and a
/// plain spyc running [`TABS`] tabs of its own to ask for it: the asking
/// spyc, the giving spyc's pid, the session's name, the jars it would give
/// up, and every jar that runs.
fn giver_and_asker(
    world: &World,
    fault: Option<&str>,
) -> (Spyc, i32, String, Vec<PathBuf>, Before) {
    let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
    let _ = std::process::Command::new(spyc)
        .arg("--version")
        .fork_output();
    let (mut b, _) = plain(world, spyc, ("hb", "beta"), Runs::Tabs, fault);
    let theirs = running(world, &[(b.pid(), TABS)]);
    b.type_keys(b"\x04");
    assert!(b.exit().success(), "the ^d failed: {}", b.tail());
    eventually(
        "the session's jar runs",
        || world.sessions().len() == 1,
        String::new,
    );
    let socket = world.sessions().remove(0);
    let name = socket.file_stem().unwrap().to_string_lossy().into_owned();
    let giver = answered_pid(&socket, "program_pid");
    let gave: Vec<PathBuf> = theirs.jars.keys().cloned().collect();
    wait_owned(world, &gave, giver);
    let (a, _) = plain(world, spyc, ("ha", "alpha"), Runs::Tabs, None);
    let before = running(world, &[(giver, TABS), (a.pid(), TABS)]);
    (a, giver, name, gave, before)
}

/// What spyc `pid` has said on its standard error while it drew.
fn log_of(world: &World, pid: i32) -> String {
    std::fs::read_to_string(world.state().join(format!("spyc/stderr/{pid}.log")))
        .unwrap_or_default()
}

/// Open `fifo` to write without waiting: `Some` once a spyc stands at its
/// pause point, reading it.
fn opened_to_write(fifo: &Path) -> Option<std::fs::File> {
    use std::os::unix::fs::OpenOptionsExt as _;
    std::fs::OpenOptions::new()
        .write(true)
        .custom_flags(rustix::fs::OFlags::NONBLOCK.bits().cast_signed())
        .open(fifo)
        .ok()
}

/// #1943: a spyc giving its session up (`spyc/release`) lets no jar go
/// before the write of its answer to the spyc that asked has returned. Here
/// its socket thread stands just after that write (`release.written`), and
/// it is killed as it lets its first jar go (`release.released:1`). Had it
/// let that jar go before then, with the answer unsent, it could die with it
/// unsent: the taker, never answered, would take back none of the jars it
/// gave up, and they would be left to no one.
#[test]
fn a_release_lets_no_jar_go_before_its_answer_is_sent() {
    let _turn = Turn::take();
    let (world, fifo) = World::pausing_spyc_at("release.written");
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let (a, giver, name, gave, before) = giver_and_asker(&world, Some("release.released:1"));
    a.type_keys(format!(":attach project {name}\r").as_bytes());
    let said = || log_of(&world, giver);
    let seen = || {
        format!(
            "the giver {}, its log {:?}; {}",
            if alive(giver) { "runs" } else { "has died" },
            said(),
            a.tail()
        )
    };
    // The giver has answered, and its socket thread stands past the write;
    // one that lets its jars go meanwhile dies at the fault, perhaps before
    // the FIFO is seen open.
    let mut gate = None;
    eventually(
        "the giving spyc stands at release.written, or dies",
        || {
            gate = gate.take().or_else(|| opened_to_write(&fifo));
            gate.is_some() || !alive(giver)
        },
        seen,
    );
    eventually(
        "the giving spyc waits for its answer to be sent, or dies",
        || said().contains("waiting for its answer to spyc/release to be sent") || !alive(giver),
        seen,
    );
    if !alive(giver) {
        eventually(
            "the jars it gave up hear it go",
            || gave.iter().all(|s| pid_of(s, "owner_pid") != Some(giver)),
            String::new,
        );
    }
    let owners: Vec<_> = gave
        .iter()
        .map(|s| (described(s, "owner"), described(s, "owner_pid")))
        .collect();
    assert!(
        alive(giver),
        "the giving spyc let a jar go before the write of its answer to spyc/release had \
         returned, and died at release.released:1: owners {owners:?}; its log {:?}; {}",
        said(),
        a.tail()
    );
    assert!(
        gave.iter().all(|s| pid_of(s, "owner_pid") == Some(giver)),
        "the giving spyc let a jar go before the write of its answer to spyc/release had \
         returned: owners {owners:?}; its log {:?}",
        said()
    );
    drop(gate);
    eventually(
        "the giving spyc dies at release.released:1",
        || !alive(giver),
        || a.tail(),
    );
    assert!(
        world.fault_said(giver, "release.released:1", ""),
        "the giving spyc died, but not at release.released:1"
    );
    let all: Vec<PathBuf> = before.jars.keys().cloned().collect();
    wait_owned(&world, &all, a.pid());
    no_check_fired(&world, "after the release");
}

/// The giving spyc `giver`, asked for its session by `a`, has kept it: it
/// runs, says the handover wasn't confirmed, holds every jar it was to give
/// up, connected, and has saved the session `name` as its own again; the
/// asking spyc has said it took nothing, and holds only its own jars.
fn kept(world: &World, a: &Spyc, (giver, name): (i32, &str), gave: &[PathBuf], before: &Before) {
    let said = || log_of(world, giver);
    let owners = || -> Vec<_> {
        (before.jars.keys())
            .map(|s| (s.clone(), described(s, "owner"), pid_of(s, "owner_pid")))
            .collect()
    };
    eventually(
        "the giving spyc says the handover wasn't confirmed, or quits",
        || said().contains("wasn't confirmed") || !alive(giver),
        || format!("its log {:?}; {}", said(), a.tail()),
    );
    assert!(
        alive(giver),
        "the giving spyc quit with its answer unconfirmed: owners {:?}; its log {:?}; {}",
        owners(),
        said(),
        a.tail()
    );
    eventually(
        "the asking spyc says what became of its attach",
        || squeezed(&a.text()).contains(&format!("attachproject{name}:")),
        || a.tail(),
    );
    let owners = owners();
    for (jar, owner, pid) in &owners {
        let theirs = if gave.contains(jar) { giver } else { a.pid() };
        assert!(
            *pid == Some(theirs) && owner.as_deref().is_some_and(|o| o.starts_with("connected")),
            "a jar left its spyc {theirs} with the handover unconfirmed: owners {owners:?}; \
             the giver's log {:?}",
            said()
        );
    }
    let saved = world.saved();
    assert!(
        saved.iter().any(|m| m.name == name && m.pid == Some(giver)),
        "the giving spyc didn't save {name} as its own again: {saved:?}"
    );
}

/// The owner's ruling on #1943: a spyc whose answer to `spyc/release` isn't
/// written within its wait (its socket thread held before the write, the
/// wait cut to a second) closes the asking connection and keeps its
/// session: every jar its own, connected, the spyc running, saying the
/// handover wasn't confirmed. The asking spyc takes nothing; when it asks
/// again, the answer written, it takes the session whole.
#[test]
fn a_release_whose_answer_isnt_written_in_time_keeps_the_session() {
    let _turn = Turn::take();
    let (mut world, fifo) = World::pausing_spyc_at("release.answer");
    world.release_wait_ms = Some("1000");
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let (a, giver, name, gave, before) = giver_and_asker(&world, None);
    a.type_keys(format!(":attach project {name}\r").as_bytes());
    let mut gate = None;
    eventually(
        "the giving spyc stands at release.answer, or quits",
        || {
            gate = gate.take().or_else(|| opened_to_write(&fifo));
            gate.is_some() || !alive(giver)
        },
        || format!("its log {:?}; {}", log_of(&world, giver), a.tail()),
    );
    kept(&world, &a, (giver, &name), &gave, &before);
    // Let the write go on: the connection is closed, and it fails.
    drop(gate);
    a.type_keys(format!(":attach project {name}\r").as_bytes());
    let all: Vec<PathBuf> = before.jars.keys().cloned().collect();
    wait_owned(&world, &all, a.pid());
    eventually("the giving spyc quits", || !alive(giver), || a.tail());
    no_check_fired(&world, "after the release");
}

/// The owner's ruling on #1943: a spyc whose answer to `spyc/release` fails
/// to be written (`probe.release-unwritten`) keeps its session as above,
/// and the asking spyc takes nothing.
#[test]
fn a_release_whose_answer_fails_to_be_written_keeps_the_session() {
    let _turn = Turn::take();
    let world = World::new();
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let (a, giver, name, gave, before) = giver_and_asker(&world, Some("probe.release-unwritten"));
    a.type_keys(format!(":attach project {name}\r").as_bytes());
    kept(&world, &a, (giver, &name), &gave, &before);
    no_check_fired(&world, "after the release");
}

/// #1947: a write of the answer to `spyc/release` that fails part-way
/// (`probe.release-part-written`) closes the asking connection: the asking
/// spyc reads its end inside the answer and takes nothing, and the giving
/// spyc keeps its session as above.
#[test]
fn a_release_whose_answer_is_written_part_way_keeps_the_session() {
    let _turn = Turn::take();
    let world = World::new();
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let (a, giver, name, gave, before) =
        giver_and_asker(&world, Some("probe.release-part-written"));
    a.type_keys(format!(":attach project {name}\r").as_bytes());
    kept(&world, &a, (giver, &name), &gave, &before);
    let said = log_of(&world, giver);
    assert!(
        said.contains("part-way"),
        "not the part-way write: {said:?}"
    );
    let shown = squeezed(&a.text());
    assert!(
        !shown.contains(&format!("attached{name}")) && shown.contains("fillwholebuffer"),
        "the asking spyc didn't read the end of the connection inside the answer: {}",
        a.tail()
    );
    let saved = world.saved();
    assert!(
        !(saved.iter()).any(|m| m.pid == Some(a.pid()) && gave.iter().any(|j| m.jars.contains(j))),
        "the asking spyc saved a jar of the session its giver kept: {saved:?}"
    );
    no_check_fired(&world, "after the release");
}

/// #1947: a write of the answer to `spyc/release` that fails part-way
/// closes the asking connection itself, rather than leaving its end to
/// whenever the giving spyc drops its copies of it. Here the giving spyc's
/// socket thread stands just after the failed write (`release.written`),
/// before its word and before anything is dropped: the asking spyc reads the
/// connection's end inside the answer, not its own read timeout, and takes
/// nothing; once the giving spyc goes on, it keeps its session.
#[test]
fn a_release_written_part_way_closes_the_asking_connection_itself() {
    let _turn = Turn::take();
    let (world, fifo) = World::pausing_spyc_at("release.written");
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let (a, giver, name, gave, before) =
        giver_and_asker(&world, Some("probe.release-part-written"));
    a.type_keys(format!(":attach project {name}\r").as_bytes());
    let said = || log_of(&world, giver);
    let mut gate = None;
    // The giving spyc says its handover wasn't confirmed only past the point,
    // so that word ends the wait too: one that went past without standing
    // fails on the assertion below, not at the hang guard.
    eventually(
        "the giving spyc stands at release.written, quits, or goes past it",
        || {
            gate = gate.take().or_else(|| opened_to_write(&fifo));
            gate.is_some() || !alive(giver) || said().contains("wasn't confirmed")
        },
        || format!("its log {:?}; {}", said(), a.tail()),
    );
    eventually(
        "the asking spyc says what became of its attach",
        || squeezed(&a.text()).contains(&format!("attachproject{name}:")),
        || a.tail(),
    );
    assert!(
        alive(giver) && !said().contains("wasn't confirmed"),
        "the giving spyc didn't stand at release.written: its log {:?}",
        said()
    );
    let shown = squeezed(&a.text());
    let refused = format!("attachproject{name}:");
    let answer: String =
        (shown.rfind(&refused)).map_or_default(|at| shown[at..].chars().take(200).collect());
    assert!(
        !shown.contains(&format!("attached{name}")) && answer.contains("fillwholebuffer"),
        "the asking spyc didn't read the end of the connection while the giving spyc stood \
         after its part-way write: it said {answer:?}; {}",
        a.tail()
    );
    drop(gate);
    kept(&world, &a, (giver, &name), &gave, &before);
    assert!(
        said().contains("part-way"),
        "not the part-way write: {:?}",
        said()
    );
    let saved = world.saved();
    assert!(
        !(saved.iter()).any(|m| m.pid == Some(a.pid()) && gave.iter().any(|j| m.jars.contains(j))),
        "the asking spyc saved a jar of the session its giver kept: {saved:?}"
    );
    nothing_lost(&world, &before, "after the part-way write");
    no_check_fired(&world, "after the release");
}

/// The owner's ruling on #1943, on a write that really fails: the asking
/// spyc is killed while the giving spyc's socket thread stands before the
/// write of its answer to `spyc/release` (`release.answer`), so the write
/// meets a closed connection. The giving spyc keeps its session: every jar
/// its own, connected, the spyc running, saying the write failed, and the
/// session saved as its own, never as released.
#[test]
fn a_release_whose_asker_is_gone_when_its_answer_is_written_keeps_the_session() {
    let _turn = Turn::take();
    let (mut world, fifo) = World::pausing_spyc_at("release.answer");
    // Past what the test holds the write for, so the write decides, not the
    // wait.
    world.release_wait_ms = Some("60000");
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let (mut a, giver, name, gave, _) = giver_and_asker(&world, None);
    a.type_keys(format!(":attach project {name}\r").as_bytes());
    let said = || log_of(&world, giver);
    let mut gate = None;
    eventually(
        "the giving spyc stands at release.answer, or quits",
        || {
            gate = gate.take().or_else(|| opened_to_write(&fifo));
            gate.is_some() || !alive(giver)
        },
        || format!("its log {:?}; {}", said(), a.tail()),
    );
    assert!(
        alive(giver),
        "the giving spyc quit before it wrote its answer: its log {:?}",
        said()
    );
    let asker = rustix::process::Pid::from_raw(a.pid()).unwrap();
    rustix::process::kill_process(asker, rustix::process::Signal::KILL).unwrap();
    let _ = a.exit();
    drop(gate);
    eventually(
        "the giving spyc says the handover wasn't confirmed, or quits",
        || said().contains("wasn't confirmed") || !alive(giver),
        said,
    );
    let owners: Vec<_> = (gave.iter())
        .map(|s| (s.clone(), described(s, "owner"), pid_of(s, "owner_pid")))
        .collect();
    assert!(
        alive(giver),
        "the giving spyc quit after its answer failed to be written: owners {owners:?}; \
         its log {:?}",
        said()
    );
    assert!(
        said().contains("its write failed"),
        "the giving spyc kept its session, but not for its failed write: its log {:?}",
        said()
    );
    for (_, owner, pid) in &owners {
        assert!(
            *pid == Some(giver) && owner.as_deref().is_some_and(|o| o.starts_with("connected")),
            "a jar left the giving spyc {giver} after its answer failed to be written: \
             owners {owners:?}; its log {:?}",
            said()
        );
    }
    let saved = world.saved();
    assert!(
        saved.iter().any(|m| m.name == name && m.pid == Some(giver)),
        "the giving spyc didn't save {name} as its own again: {saved:?}"
    );
    assert!(
        !saved.iter().any(|m| m.name == name && m.pid.is_none()),
        "the giving spyc saved {name} as released: {saved:?}"
    );
    no_check_fired(&world, "after the release");
}

/// The owner's ruling on #1943, at the end of the wait: a spyc that keeps its
/// session because its answer to `spyc/release` wasn't written in time (its
/// socket thread held at `release.answer`, the wait cut to a second) closes
/// the asking connection, so the answer, written after while the asking
/// spyc still waits, never reaches it. The asking spyc takes nothing, and
/// saves none of the kept session's jars as its own.
#[test]
fn an_answer_written_after_its_release_was_kept_is_taken_by_no_one() {
    let _turn = Turn::take();
    let (mut world, fifo) = World::pausing_spyc_at("release.answer");
    world.release_wait_ms = Some("1000");
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let (a, giver, name, gave, before) = giver_and_asker(&world, None);
    a.type_keys(format!(":attach project {name}\r").as_bytes());
    let said = || log_of(&world, giver);
    let mut gate = None;
    eventually(
        "the giving spyc stands at release.answer, or quits",
        || {
            gate = gate.take().or_else(|| opened_to_write(&fifo));
            gate.is_some() || !alive(giver)
        },
        || format!("its log {:?}; {}", said(), a.tail()),
    );
    eventually(
        "the giving spyc says the handover wasn't confirmed, or quits",
        || said().contains("wasn't confirmed") || !alive(giver),
        said,
    );
    // The asking spyc's own wait (30 s) runs on: the write goes now.
    drop(gate);
    let attached = format!("attached{name}");
    let refused = format!("attachproject{name}:");
    eventually(
        "the asking spyc says what became of its attach",
        || {
            let shown = squeezed(&a.text());
            shown.contains(&attached) || shown.contains(&refused)
        },
        || a.tail(),
    );
    assert!(
        !squeezed(&a.text()).contains(&attached),
        "the asking spyc took a session its giver kept: the giver's log {:?}; {}",
        said(),
        a.tail()
    );
    kept(&world, &a, (giver, &name), &gave, &before);
    let saved = world.saved();
    assert!(
        !(saved.iter()).any(|m| m.pid == Some(a.pid()) && gave.iter().any(|j| m.jars.contains(j))),
        "the asking spyc saved a jar of the session its giver kept: {saved:?}"
    );
    no_check_fired(&world, "after the release");
}

/// #1945: a spyc whose socket thread stops waiting for its loop to take up
/// `spyc/release` (here at once) tells the asking spyc it didn't answer;
/// the loop, taking the release up after, keeps its session: every jar its
/// own, connected, the spyc running, saying the handover wasn't confirmed.
/// The asking spyc takes nothing.
#[test]
fn a_release_taken_up_after_its_socket_thread_gave_up_keeps_the_session() {
    let _turn = Turn::take();
    let mut world = World::new();
    world.release_loop_wait_ms = Some("0");
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let (a, giver, name, gave, before) = giver_and_asker(&world, None);
    a.type_keys(format!(":attach project {name}\r").as_bytes());
    kept(&world, &a, (giver, &name), &gave, &before);
    no_check_fired(&world, "after the release");
}

/// #1947: the end of a giving spyc's wait for its answer to `spyc/release`
/// to be written cancels only a write that hasn't begun. Here its socket
/// thread stands just after the write returned (`release.written`), the wait
/// cut to a second, so the write had begun when the wait ended, and it
/// decides: the giving spyc doesn't keep the session the asking spyc took,
/// but lets every jar go once it hears the write went, and quits. The asking
/// spyc takes every jar back, and no program starts again.
#[test]
fn a_release_whose_write_began_before_its_wait_ended_goes_as_written() {
    let _turn = Turn::take();
    let (mut world, fifo) = World::pausing_spyc_at("release.written");
    world.release_wait_ms = Some("1000");
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let (a, giver, name, gave, before) = giver_and_asker(&world, None);
    a.type_keys(format!(":attach project {name}\r").as_bytes());
    let said = || log_of(&world, giver);
    let mut gate = None;
    eventually(
        "the giving spyc stands at release.written, or quits",
        || {
            gate = gate.take().or_else(|| opened_to_write(&fifo));
            gate.is_some() || !alive(giver)
        },
        || format!("its log {:?}; {}", said(), a.tail()),
    );
    eventually(
        "the giving spyc's wait ends: the write decides, or it keeps",
        || {
            said().contains("the write decides")
                || said().contains("wasn't confirmed")
                || !alive(giver)
        },
        said,
    );
    assert!(
        alive(giver) && !said().contains("wasn't confirmed"),
        "the giving spyc kept a session whose answer it had written: its log {:?}; owners {:?}; {}",
        said(),
        (gave.iter())
            .map(|s| (described(s, "owner"), described(s, "owner_pid")))
            .collect::<Vec<_>>(),
        a.tail()
    );
    eventually(
        "the asking spyc says it attached",
        || squeezed(&a.text()).contains(&format!("attached{name}")),
        || a.tail(),
    );
    assert!(
        gave.iter().all(|s| pid_of(s, "owner_pid") == Some(giver)),
        "the giving spyc let a jar go before it heard how the write went: its log {:?}",
        said()
    );
    drop(gate);
    eventually("the giving spyc quits", || !alive(giver), said);
    let all: Vec<PathBuf> = before.jars.keys().cloned().collect();
    wait_owned(&world, &all, a.pid());
    nothing_lost(&world, &before, "after the release");
    no_check_fired(&world, "after the release");
}

/// #1947: the giving spyc's socket thread panics just after the last byte of
/// its answer to `spyc/release` (`probe.release-panic-written`). The answer
/// went, so the release goes as written: the giving spyc doesn't keep the
/// session the asking spyc took, but lets every jar go and quits, and the
/// asking spyc takes every jar back with no program started again.
#[test]
fn a_release_whose_socket_thread_panics_after_its_answer_goes_as_written() {
    let _turn = Turn::take();
    let world = World::new();
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let (a, giver, name, gave, before) =
        giver_and_asker(&world, Some("probe.release-panic-written"));
    a.type_keys(format!(":attach project {name}\r").as_bytes());
    let said = || log_of(&world, giver);
    eventually(
        "the giving spyc quits, or keeps",
        || !alive(giver) || said().contains("wasn't confirmed"),
        said,
    );
    assert!(
        !said().contains("wasn't confirmed"),
        "the giving spyc kept a session whose answer it had written: its log {:?}; owners {:?}; {}",
        said(),
        (gave.iter())
            .map(|s| (described(s, "owner"), described(s, "owner_pid")))
            .collect::<Vec<_>>(),
        a.tail()
    );
    eventually(
        "the asking spyc says it attached",
        || squeezed(&a.text()).contains(&format!("attached{name}")),
        || a.tail(),
    );
    let all: Vec<PathBuf> = before.jars.keys().cloned().collect();
    wait_owned(&world, &all, a.pid());
    nothing_lost(&world, &before, "after the release");
    no_check_fired(&world, "after the release");
}

/// #1947: the giving spyc's socket thread panics part-way through its
/// answer to `spyc/release` (`probe.release-panic-part`). The answer didn't
/// go, so the panic is a failed write: the giving spyc keeps its session and
/// closes the asking connection, and the asking spyc reads its end inside
/// the answer and takes nothing.
#[test]
fn a_release_whose_socket_thread_panics_part_way_keeps_the_session() {
    let _turn = Turn::take();
    let world = World::new();
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let (a, giver, name, gave, before) = giver_and_asker(&world, Some("probe.release-panic-part"));
    a.type_keys(format!(":attach project {name}\r").as_bytes());
    kept(&world, &a, (giver, &name), &gave, &before);
    let said = log_of(&world, giver);
    assert!(
        said.contains("its write failed: it panicked with"),
        "the panic wasn't read as a failed write: {said:?}"
    );
    let shown = squeezed(&a.text());
    assert!(
        !shown.contains(&format!("attached{name}")) && shown.contains("fillwholebuffer"),
        "the asking spyc didn't read the end of the connection inside the answer: {}",
        a.tail()
    );
    nothing_lost(&world, &before, "after the panic");
    no_check_fired(&world, "after the release");
}

/// #1423 (the refuter's fourth round): the run-time check. A write in a
/// handover with no fault point after it, however it is spelled, ends a
/// debug build's spyc there and says which write and where.
/// `SPYC_HANDOVER_FAULT=probe.unmarked-write` has `release_jars` save the
/// session once more, with no point after it.
#[test]
fn a_write_with_no_point_after_it_ends_the_handover_and_says_so() {
    let _turn = Turn::take();
    let world = World::new();
    let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
    let _ = std::process::Command::new(spyc)
        .arg("--version")
        .fork_output();
    let (mut a, jars) = plain(
        &world,
        spyc,
        ("ha", "alpha"),
        Runs::Tabs,
        Some("probe.unmarked-write"),
    );
    let _before = running(&world, &[(a.pid(), jars)]);
    let pid = a.pid();
    a.type_keys(b"\x04");
    let status = a.exit();
    assert!(
        !status.success(),
        "the handover went on past a write with no point after it; {}",
        a.tail()
    );
    let said = || {
        let log = std::fs::read_to_string(world.state().join(format!("spyc/stderr/{pid}.log")))
            .unwrap_or_default();
        format!("{}{log}", a.text())
    };
    eventually(
        "spyc says which write had no point after it",
        || said().contains("with no fault point after it"),
        || a.tail(),
    );
}

/// #1423 (the refuter's fifth round): a write on a worker a handover starts,
/// with no fault point after it, is found as one on the handover's own
/// thread is. `SPYC_HANDOVER_FAULT=probe.worker-write` has `:detach tab`'s
/// session-jar worker save a session once more after its point.
#[test]
fn a_write_on_a_handovers_worker_with_no_point_after_it_is_found() {
    let _turn = Turn::take();
    let world = World::new();
    let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
    let _ = std::process::Command::new(spyc)
        .arg("--version")
        .fork_output();
    let (a, jars) = plain(
        &world,
        spyc,
        ("ha", "alpha"),
        Runs::Tabs,
        Some("probe.worker-write"),
    );
    let _before = running(&world, &[(a.pid(), jars)]);
    let pid = a.pid();
    a.type_keys(b":detach tab 1\r");
    let said = || {
        std::fs::read_to_string(world.state().join(format!("spyc/stderr/{pid}.log")))
            .unwrap_or_default()
    };
    eventually(
        "spyc says the worker's write had no point after it",
        || said().contains("with no fault point after it"),
        || format!("its log: {:?}; {}", said(), a.tail()),
    );
}

/// The refuter's sixth round on #1423: a spyc with no tabs of its own runs
/// `:attach project` while a jar a crash left (its socket, lock and token)
/// is old enough to sweep. Its first jar is one the take starts on a worker
/// inside the handover's step; the jar sweep runs at a spyc's first jar, and
/// its token forgets are no handover's writes. The take brings every tab back
/// and no run-time check fires.
#[test]
fn a_stale_jar_swept_at_a_takes_first_jar_fires_no_check() {
    let _turn = Turn::take();
    let world = World::new();
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
    let _ = std::process::Command::new(spyc)
        .arg("--version")
        .fork_output();
    let (mut b, _) = plain(&world, spyc, ("hb", "beta"), Runs::Tabs, None);
    let theirs = running(&world, &[(b.pid(), TABS)]);
    b.type_keys(b"\x04");
    assert!(b.exit().success(), "the ^d failed: {}", b.tail());
    eventually(
        "the session's jar runs",
        || world.sessions().len() == 1,
        String::new,
    );
    let socket = world.sessions().remove(0);
    let name = socket.file_stem().unwrap().to_string_lossy().into_owned();
    let own = answered_pid(&socket, "program_pid");
    let jars: Vec<PathBuf> = theirs.jars.keys().cloned().collect();
    wait_owned(&world, &jars, own);

    // A jar a crash left: its socket with nothing listening, its lock free,
    // its token, all older than the sweep's age.
    let stale = world.runtime().join("spyc/jars/00000000deadbeef.sock");
    drop(std::os::unix::net::UnixListener::bind(&stale).unwrap());
    let lock = spyc_jar::lock::path(&stale);
    std::fs::write(&lock, b"").unwrap();
    let token = world.state().join("spyc/jar-tokens/00000000deadbeef");
    std::fs::create_dir_all(token.parent().unwrap()).unwrap();
    std::fs::write(&token, b"stale-token").unwrap();
    let long_ago = rustix::fs::Timestamps {
        last_access: rustix::fs::Timespec {
            tv_sec: 1_000_000_000,
            tv_nsec: 0,
        },
        last_modification: rustix::fs::Timespec {
            tv_sec: 1_000_000_000,
            tv_nsec: 0,
        },
    };
    for p in [&stale, &lock, &token] {
        rustix::fs::utimensat(
            rustix::fs::CWD,
            p,
            &long_ago,
            rustix::fs::AtFlags::SYMLINK_NOFOLLOW,
        )
        .unwrap();
    }

    let home = world.home("ha", 0);
    let dir = world.project("alpha");
    let a = Spyc::start(&world, spyc, (&home, &dir), &[], None);
    a.wait_drawn("alpha-files.txt");
    a.type_keys(format!(":attach project {name}\r").as_bytes());
    wait_owned(&world, &jars, a.pid());
    no_check_fired(&world, "after the take");
}

/// The refuter's sixth round on #1423: `:detach project alpha`, then a new
/// tab in the project that stays. The tab's jar starts on its own worker, no
/// step of the handover's: its token is no handover's write, and no run-time
/// check fires. Keys are dropped while the moved session's jar starts
/// (#2037), so the tab is opened once the move is done: one typed sooner is
/// dropped.
#[test]
fn a_tab_opened_after_a_move_fires_no_check() {
    let _turn = Turn::take();
    let world = World::new();
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
    let _ = std::process::Command::new(spyc)
        .arg("--version")
        .fork_output();
    let (a, jars) = plain(&world, spyc, ("ha", "alpha"), Runs::Tabs, None);
    let beta = world.project("beta");
    a.type_keys(b" n\x15");
    a.type_keys(format!("{}\r", beta.display()).as_bytes());
    a.wait_drawn("beta-files.txt");
    let _before = running(&world, &[(a.pid(), jars + TABS)]);
    // The project in view is beta, which stays; alpha moves.
    a.type_keys(b":detach project alpha\r");
    a.wait_drawn("runs on as session");
    // A tab running `cat`, which stays: an agent the test's PATH lacks
    // would exit, and its jar with it, before the count is read.
    a.type_keys(b"\x01c\x15cat\r");
    eventually(
        "the moved session's jar runs and the new tab's jar is spyc's",
        || {
            world.sessions().len() == 1
                && world
                    .jars()
                    .iter()
                    .filter(|j| pid_of(j, "owner_pid") == Some(a.pid()))
                    .count()
                    == TABS + 1
        },
        || a.tail(),
    );
    no_check_fired(&world, "after the move and the new tab");
}

/// One test per row of the table, each named for its case.
macro_rules! cases {
    ($($(#[$attr:meta])* $name:ident: $handover:ident, $point:literal, $back:ident, $runs:ident;)*) => {
        $(
            $(#[$attr])*
            #[test]
            fn $name() {
                run(&Case {
                    handover: Handover::$handover,
                    point: $point,
                    back: Back::$back,
                    runs: Runs::$runs,
                });
            }
        )*
    };
}

cases! {
    detach_saved: Detach, "detach.saved", Restore, Tabs;
    detach_token_saved: Detach, "session.token-saved", Restore, Tabs;
    detach_jar_started: Detach, "detach.jar-started", Attach, Tabs;
    detach_first_released: Detach, "detach.released:1", Attach, Tabs;
    detach_last_released: Detach, "detach.released:2", Attach, Tabs;
    detach_kept: DetachRefused, "detach.kept", Restore, Tabs;
    detach_bind_fails_kept: DetachBindFails, "detach.kept", Restore, Tabs;
    detach_renamed_saved: DetachRenamed, "detach.saved:2", Restore, Tabs;
    detach_renamed_released: DetachRenamed, "detach.released:1", Attach, Tabs;
    detach_task_saved: Detach, "detach.saved", Restore, Task;
    detach_task_released: Detach, "detach.released:3", Attach, Task;
    upgrade_saved: Upgrade, "upgrade.saved", Restore, Tabs;
    upgrade_first_released: Upgrade, "upgrade.released:1", Restore, Tabs;
    upgrade_last_released: Upgrade, "upgrade.released:2", Restore, Tabs;
    upgrade_task_released: Upgrade, "upgrade.released:3", Restore, Task;
    upgrade_capture_released: Upgrade, "upgrade.released:3", Restore, Capture;
    move_saved: DetachProject, "move.saved", Restore, Tabs;
    move_token_saved: DetachProject, "session.token-saved", Restore, Tabs;
    move_jar_started: DetachProject, "move.jar-started", Attach, Tabs;
    move_first_released: DetachProject, "move.released:1", Attach, Tabs;
    move_last_released: DetachProject, "move.released:2", Attach, Tabs;
    move_resaved: DetachProject, "move.resaved", Attach, Tabs;
    move_task_jar_started: DetachProject, "move.jar-started", Attach, Task;
    move_task_resaved: DetachProject, "move.resaved", Attach, Task;
    move_kept: DetachProjectRefused, "move.kept", Restore, Tabs;
    move_tab_saved: DetachTab, "move-tab.saved", Restore, Tabs;
    move_tab_jar_started: DetachTab, "move.jar-started", Attach, Tabs;
    move_tab_released: DetachTab, "move-tab.released", Attach, Tabs;
    move_tab_resaved: DetachTab, "move-tab.resaved", Attach, Tabs;
    release_saved: AttachProjectGiver, "release.saved", Restore, Tabs;
    release_token_forgotten: AttachProjectGiver, "release.token-forgotten", Restore, Tabs;
    release_first_released: AttachProjectGiver, "release.released:1", Restore, Tabs;
    release_last_released: AttachProjectGiver, "release.released:2", Restore, Tabs;
    release_kept: AttachProjectUnconfirmed, "release.kept", Restore, Tabs;
    take_saved: AttachProjectTaker, "take.saved", Restore, Tabs;
    take_removed: AttachProjectTaker, "take.removed", Restore, Tabs;
    take_tabs_saved: AttachTabTaker, "take-tabs.saved", Restore, Tabs;
    take_tabs_removed: AttachTabTaker, "take-tabs.removed", Restore, Tabs;
    // Controls: each handover run to its end, nothing killed.
    detach_done: Detach, "", Attach, Task;
    detach_refused_done: DetachRefused, "", Restore, Tabs;
    detach_bind_fails_done: DetachBindFails, "", Restore, Tabs;
    detach_renamed_done: DetachRenamed, "", Attach, Tabs;
    upgrade_done: Upgrade, "", Restore, Tabs;
    move_done: DetachProject, "", Attach, Task;
    move_tab_done: DetachTab, "", Attach, Tabs;
    move_refused_done: DetachProjectRefused, "", Restore, Tabs;
    attach_done: AttachProjectTaker, "", Restore, Tabs;
    attach_tab_done: AttachTabTaker, "", Restore, Tabs;
}

/// A spyc moved into its session's own jar by `^d`, the binary installed
/// then replaced by the stand-in `stand_in` writes (given the path to write
/// it at and the file it is to say how it ran in), and `:upgrade` typed on
/// an attached terminal: what the stand-in said, the pid of the spyc in the
/// session's jar, and on Linux that spyc's arguments before the upgrade.
/// It returns once the stand-in and the session's jar have both ended.
fn upgraded_to(
    world: &World,
    stand_in: impl FnOnce(&Path, &Path),
) -> (String, i32, Option<Vec<String>>) {
    let bin = world.root.join("bin");
    std::fs::create_dir(&bin).unwrap();
    let installed = bin.join("spyc");
    copy_program(env!("CARGO_BIN_EXE_spyc"), &installed).unwrap();
    copy_program(env!("CARGO_BIN_EXE_spyc-jar"), bin.join("spyc-jar")).unwrap();
    let _ = std::process::Command::new(&installed)
        .arg("--version")
        .fork_output();
    let (mut a, jars) = plain(world, &installed, ("ha", "alpha"), Runs::Tabs, None);
    let before = running(world, &[(a.pid(), jars)]);
    a.type_keys(b"\x04");
    assert!(a.exit().success(), "the ^d failed: {}", a.tail());
    eventually(
        "the session's jar runs",
        || world.sessions().len() == 1,
        String::new,
    );
    let socket = world.sessions().remove(0);
    let own = pid_of(&socket, "program_pid").expect("a spyc in the session's jar");
    let jar = pid_of(&socket, "pid").expect("the session's jar");
    let jars: Vec<PathBuf> = before.jars.keys().cloned().collect();
    wait_owned(world, &jars, own);
    let argv = arguments_of(own);
    let said = world.root.join("stand-in.said");
    let new = bin.join("spyc.new");
    stand_in(&new, &said);
    std::fs::rename(&new, &installed).unwrap();
    let terminal = Terminal::attach(world, &socket);
    eventually(
        "spyc draws on the attached terminal",
        || terminal.text().contains("alpha-files.txt"),
        || terminal.text(),
    );
    terminal.type_keys(b":upgrade\r");
    eventually("the stand-in runs", || said.exists(), || terminal.text());
    eventually(
        "the stand-in says how it ran",
        || std::fs::read_to_string(&said).is_ok_and(|s| s.ends_with('\n')),
        String::new,
    );
    let ran = std::fs::read_to_string(&said).unwrap();
    // The stand-in ends once it has said, and the session's jar ends with
    // it, but a debug jar's end gap (`SPYC_JAR_END_GAP`, one of
    // `World::with_every_knob`'s) holds that end, its socket already gone,
    // until its next socket check a minute on: `World`'s drop finds no
    // socket to end it by. So the jar is ended here as that drop ends one,
    // and the test goes on only once neither process is left.
    drop(terminal);
    let gone = |pid: i32| test_jars::started_at(pid.unsigned_abs()).is_none();
    eventually("the stand-in ends", || gone(own), || format!("pid {own}"));
    if let Some(p) = rustix::process::Pid::from_raw(jar) {
        let _ = rustix::process::kill_process(p, rustix::process::Signal::KILL);
    }
    eventually(
        "the session's jar ends",
        || gone(jar),
        || format!("pid {jar}"),
    );
    (ran, own, argv)
}

/// Process `pid`'s arguments, read from `/proc`: `None` where there is none.
fn arguments_of(pid: i32) -> Option<Vec<String>> {
    let cmdline = std::fs::read(format!("/proc/{pid}/cmdline")).ok()?;
    let mut words = Vec::new();
    for w in cmdline.split(|c| *c == 0) {
        words.push(String::from_utf8_lossy(w).into_owned());
    }
    Some(words)
}

/// `:upgrade` in place runs the newer spyc with no argument an older one
/// would refuse: the binary installed may be any build, and a build that
/// exits on an argument it doesn't know ends the session it was to take on.
/// The stand-in installed here takes `-r` and nothing else, as a build that
/// knows none of this one's own flags would, and says what it was run with
/// and whether it was told it is the upgrade's image.
#[test]
fn an_upgrade_runs_a_spyc_that_knows_none_of_this_ones_flags() {
    let _turn = Turn::take();
    let world = World::new();
    let (ran, own, _) = upgraded_to(&world, |path, said| {
        write_program(path, test_programs::spyc_refusing_all_but_restore(said)).unwrap();
    });
    assert!(
        ran.starts_with("ran "),
        "the upgrade ran the stand-in with an argument an older spyc refuses: {ran:?}"
    );
    assert_eq!(
        ran,
        format!("ran {own} told {own}\n"),
        "the stand-in wasn't told it is the upgrade's image"
    );
}

/// `:upgrade` in place hands the new binary no knob, in its environment or
/// as an argument (the owner's ruling on #1793). The binary installed may
/// be a build that doesn't take knobs, a release build or a debug build from
/// before #1793, which keeps every knob it is handed in its environment and
/// passes it on to everything it starts: a release spyc handed four knobs
/// passed all four on to `claude mcp` (rref45's finding 4.1). Every spyc
/// here is started with every knob, which the spyc in the session's jar
/// holds as hidden arguments; the stand-in writes each argument it was run
/// with, then its environment.
#[cfg(debug_assertions)]
#[test]
fn an_upgrade_hands_the_new_binary_no_knob() {
    let _turn = Turn::take();
    let world = World::with_every_knob();
    let (said, _, argv) = upgraded_to(&world, |path, said| {
        write_program(
            path,
            format!(
                "#!/bin/sh\n\
                 printf 'arg %s\\n' \"$@\" > {said}.new\n\
                 env >> {said}.new\n\
                 mv {said}.new {said}\n",
                said = said.display()
            ),
        )
        .unwrap();
    });
    if let Some(argv) = argv {
        let missing: Vec<&str> = (spyc_jar::knobs::NAMES.iter().copied())
            .filter(|k| {
                let hidden = format!("--spyc-debug-knob={k}=");
                !argv.iter().any(|a| a.starts_with(&hidden))
            })
            .collect();
        assert!(
            missing.is_empty(),
            "premise: the spyc in the session's jar holds every knob, but not {missing:?}: {argv:?}"
        );
    }
    assert!(
        said.lines().any(|l| l.starts_with("HOME=")),
        "premise: the stand-in's environment is read: {said}"
    );
    let hidden: Vec<&str> = said
        .lines()
        .filter(|l| l.starts_with("arg --spyc-debug-knob"))
        .collect();
    assert!(
        hidden.is_empty(),
        "the upgrade handed the new binary knobs as arguments: {hidden:?}"
    );
    let knobs: Vec<&str> = said
        .lines()
        .filter(|l| (spyc_jar::knobs::NAMES.iter()).any(|k| l.starts_with(&format!("{k}="))))
        .collect();
    assert!(
        knobs.is_empty(),
        "the upgrade handed the new binary knobs in its environment: {knobs:?}"
    );
}

#[test]
fn the_picker_number_is_read_off_the_row_that_names_the_session() {
    let text = "x\u{1b}[?1049hsessions\u{1b}[1;10Hj/k\u{1b}[2;3H[n]\u{1b}[2;8Hnew\
                \u{1b}[3;3H[1]\u{1b}[3;8H\u{1b}[1mCUMIN_CLOVE\u{1b}[4;3H[2]\u{1b}[4;8HANISE_MACE";
    assert_eq!(picker_number(text, "CUMIN_CLOVE"), Some(b'1'));
    assert_eq!(picker_number(text, "ANISE_MACE"), Some(b'2'));
    assert_eq!(picker_number(text, "NUTMEG"), None);
}

/// The asking spyc's word on its attach: `Some(true)` attached, `Some(false)`
/// refused (with what it said), `None` nothing yet.
fn r1947_asker(a: &Spyc, name: &str) -> (Option<bool>, String) {
    let s = squeezed(&a.text());
    if s.contains(&format!("attached{name}")) {
        return (Some(true), String::new());
    }
    let refused = format!("attachproject{name}:");
    match s.rfind(&refused) {
        Some(at) => (Some(false), s[at..].chars().take(220).collect()),
        None => (None, String::new()),
    }
}

/// The saved sessions of a running spyc that name a jar in `gave`, by pid.
fn r1947_claims(world: &World, gave: &[PathBuf]) -> Vec<(Option<i32>, String)> {
    (world.saved().into_iter())
        .filter(|m| m.running() && gave.iter().any(|j| m.jars.contains(j)))
        .map(|m| (m.pid, m.name))
        .collect()
}

/// #1947: the write has begun (`probe.release-slow-write` sleeps 3 s after
/// the begin) when the 1 s wait ends. The write decides: the giver goes, the
/// asker takes all, exactly one spyc holds the jars.
#[test]
fn r1947_a_write_under_way_when_the_wait_ends_decides() {
    let _turn = Turn::take();
    let mut world = World::new();
    world.release_wait_ms = Some("1000");
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let (a, giver, name, gave, before) = giver_and_asker(&world, Some("probe.release-slow-write"));
    a.type_keys(format!(":attach project {name}\r").as_bytes());
    let said = || log_of(&world, giver);
    eventually(
        "the giver's wait ends",
        || {
            said().contains("the write decides")
                || said().contains("wasn't confirmed")
                || !alive(giver)
        },
        said,
    );
    eprintln!("R1947-A giver log at the wait's end: {:?}", said());
    assert!(
        said().contains("the write decides"),
        "the wait didn't hand the write the outcome: {:?}",
        said()
    );
    eventually(
        "the asker says",
        || r1947_asker(&a, &name).0.is_some(),
        || a.tail(),
    );
    eprintln!("R1947-A asker: {:?}", r1947_asker(&a, &name));
    assert_eq!(r1947_asker(&a, &name).0, Some(true), "{}", a.tail());
    eventually("the giving spyc quits", || !alive(giver), said);
    assert!(
        !said().contains("wasn't confirmed"),
        "the giver kept: {:?}",
        said()
    );
    let all: Vec<PathBuf> = before.jars.keys().cloned().collect();
    wait_owned(&world, &all, a.pid());
    nothing_lost(&world, &before, "after the release");
    let claims = r1947_claims(&world, &gave);
    eprintln!(
        "R1947-A claims on the given jars: {claims:?}; asker {}",
        a.pid()
    );
    assert!(
        claims.iter().all(|(p, _)| *p == Some(a.pid())),
        "two claims: {claims:?}"
    );
    no_check_fired(&world, "after the release");
}
