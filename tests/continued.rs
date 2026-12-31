#![cfg(unix)]
//! #1309: spyc stopped from outside (`kill -STOP`) and handed back by its
//! shell's `fg` takes its terminal back: it redraws with no key typed, and
//! reads keys one at a time again, though the shell put the terminal in its
//! own line mode meanwhile; and, its tabs' programs in jars, it keeps its
//! link to each through the stop. Driven through the binary, started from an
//! interactive `/bin/sh` on a PTY of the test's own, every directory the
//! test's own.
// Helpers outside `#[test]` fns, where `.config/clippy.toml`'s test allowance stops.
#![allow(clippy::unwrap_used)]

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use portable_pty::PtySize;

#[path = "common/saved_sessions.rs"]
mod saved_sessions;
use saved_sessions::saved_session_files;
#[path = "common/screen.rs"]
mod screen;
#[path = "common/tab_marks.rs"]
mod tab_marks;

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

/// The queries spyc makes of its terminal, and what this one answers.
const ANSWERS: &[(&[u8], &[u8])] = &[
    (b"\x1b[6n", b"\x1b[1;1R"),
    (b"\x1b[5n", b"\x1b[0n"),
    (b"\x1b[16t", b"\x1b[6;16;8t"),
    (b"\x1b[?u", b"\x1b[?0u"),
    (b"\x1b[c", b"\x1b[?62;22c"),
    (b"\x1b[0c", b"\x1b[?62;22c"),
];

/// An interactive shell on a PTY: everything it and its jobs print, kept,
/// and spyc's queries answered as a terminal would.
struct Shell {
    child: Box<dyn portable_pty::Child + Send + Sync>,
    seen: Arc<Mutex<Vec<u8>>>,
    keys: Arc<Mutex<Box<dyn Write + Send>>>,
    /// Its PTY's controlling end, to resize its terminal.
    master: Arc<Mutex<Box<dyn portable_pty::MasterPty + Send>>>,
}

impl Shell {
    fn start(home: &Path, project: &Path, runtime: &Path) -> Self {
        let pair = openpty_unforked(PtySize {
            rows: 30,
            cols: 100,
            pixel_width: 0,
            pixel_height: 0,
        })
        .unwrap();
        let mut cmd = pty_command("/bin/sh");
        cmd.arg("-i");
        cmd.cwd(project);
        cmd.env_clear();
        cmd.env(test_jars::LIFELINE, test_jars::lifeline());
        for (k, v) in [
            ("HOME", home.as_os_str()),
            ("XDG_STATE_HOME", home.join("state").as_os_str()),
            ("XDG_CONFIG_HOME", home.join("config").as_os_str()),
            ("XDG_RUNTIME_DIR", runtime.as_os_str()),
            ("TMPDIR", runtime.as_os_str()),
        ] {
            cmd.env(k, v);
        }
        cmd.env("PATH", std::env::var_os("PATH").unwrap_or_default());
        cmd.env("TERM", "xterm-256color");
        cmd.env("SHELL", "/bin/sh");
        cmd.env("PS1", "PROMPT> ");
        let child = spawn_on(&*pair.slave, cmd).unwrap();
        drop(pair.slave);
        let keys: Arc<Mutex<Box<dyn Write + Send>>> =
            Arc::new(Mutex::new(pair.master.take_writer().unwrap()));
        let seen = Arc::new(Mutex::new(Vec::new()));
        let mut reader = pair.master.try_clone_reader().unwrap();
        let master = Arc::new(Mutex::new(pair.master));
        {
            let (seen, keys) = (Arc::clone(&seen), Arc::clone(&keys));
            let held = Arc::clone(&master);
            std::thread::spawn(move || {
                let _master = held;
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
            seen,
            keys,
            master,
        }
    }

    /// Resize its terminal, as a window resized.
    fn resize(&self, rows: u16, cols: u16) {
        let size = PtySize {
            rows,
            cols,
            pixel_width: 0,
            pixel_height: 0,
        };
        self.master.lock().unwrap().resize(size).unwrap();
    }

    fn printed(&self) -> usize {
        self.seen.lock().unwrap().len()
    }

    /// What it printed from `at` on.
    fn since(&self, at: usize) -> String {
        String::from_utf8_lossy(&self.seen.lock().unwrap()[at..]).into_owned()
    }

    fn type_keys(&self, keys: &[u8]) {
        let mut w = self.keys.lock().unwrap();
        w.write_all(keys).unwrap();
        w.flush().unwrap();
    }

    /// Wait until what it printed from `from` on satisfies `done`; a clock
    /// never decides that it won't ([`patience`]).
    fn eventually(&self, what: &str, from: usize, done: impl Fn(&str) -> bool) {
        patience::until_seen(
            what,
            Duration::from_millis(50),
            || done(&self.since(from)),
            || {
                let seen = self.since(from);
                let at = seen.len().saturating_sub(3000);
                let at = (at..seen.len())
                    .find(|&i| seen.is_char_boundary(i))
                    .unwrap_or(0);
                format!("the terminal last showed:\n{}", &seen[at..])
            },
        );
    }
}

impl Drop for Shell {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// The shell's one child, spyc.
fn job_of(shell: &Shell) -> String {
    let pid = shell.child.process_id().unwrap().to_string();
    let mut patience = patience::Patience::new("the shell to start spyc");
    loop {
        let out = std::process::Command::new(crate::fork_lock::tool("pgrep"))
            .args(["-P", &pid])
            .fork_output()
            .unwrap();
        let found = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if !found.is_empty() {
            return found.lines().next().unwrap().to_string();
        }
        patience.tick(|| "the shell started nothing".to_string());
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn signal(pid: &str, sig: &str) {
    let status = std::process::Command::new(crate::fork_lock::tool("kill"))
        .args([sig, pid])
        .fork_status()
        .unwrap();
    assert!(status.success(), "kill {sig} {pid}");
}

#[test]
fn spyc_stopped_from_outside_and_handed_back_redraws_and_reads_keys_again() {
    let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
    // macOS scans a new executable on its first run: not inside the waits.
    let _ = std::process::Command::new(spyc)
        .arg("--version")
        .fork_output();
    let home = tempfile::tempdir().unwrap();
    let home = std::fs::canonicalize(home.path()).unwrap();
    let project = home.join("project");
    std::fs::create_dir_all(&project).unwrap();
    std::fs::write(project.join("marker-file.txt"), "x").unwrap();
    // A socket's path is capped near 104 bytes: the runtime directory is short.
    let runtime = tempfile::Builder::new()
        .prefix("sc")
        .tempdir_in("/tmp")
        .unwrap();
    let shell = Shell::start(&home, &project, runtime.path());
    shell.eventually("the shell's prompt", 0, |s| s.contains("PROMPT> "));
    let at = shell.printed();
    shell.type_keys(format!("'{}'\n", spyc.display()).as_bytes());
    shell.eventually("spyc draws its listing", at, |s| {
        s.contains("marker-file.txt")
    });
    let job = job_of(&shell);

    let at = shell.printed();
    signal(&job, "-STOP");
    shell.eventually("the shell takes the terminal back", at, |s| {
        s.contains("PROMPT> ")
    });
    let at = shell.printed();
    shell.type_keys(b"fg\n");
    shell.eventually("spyc redraws, no key typed", at, |s| {
        s.contains("marker-file.txt")
    });
    // In the shell's line mode a `?` would wait in the line for a newline.
    let at = shell.printed();
    shell.type_keys(b"?");
    shell.eventually("one key reaches spyc: its help", at, |s| {
        s.contains("Key tiers")
    });
    signal(&job, "-KILL");
}

/// Every jar socket the sessions saved under `state` record.
fn saved_jar_sockets(state: &Path) -> Vec<PathBuf> {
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
    let mut out = Vec::new();
    for path in saved_session_files(state) {
        if let Ok(v) = std::fs::read_to_string(path)
            .map_err(|_| ())
            .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).map_err(|_| ()))
        {
            walk(&v, &mut out);
        }
    }
    out.sort();
    out.dedup();
    out
}

/// Each tab the sessions saved under `state` hold, sorted: its command and
/// its jar, `None` for one still starting its first.
fn saved_tabs(state: &Path) -> Vec<(String, Option<PathBuf>)> {
    let mut tabs: Vec<_> = (saved_session_files(state).iter())
        .filter_map(|f| std::fs::read_to_string(f).ok())
        .filter_map(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
        .flat_map(|v| v["projects"].as_array().cloned().unwrap_or_default())
        .flat_map(|p| p["tabs"].as_array().cloned().unwrap_or_default())
        .map(|t| {
            let command = t["command"].as_str().unwrap_or_default().to_string();
            (command, t["jar_socket"].as_str().map(PathBuf::from))
        })
        .collect();
    tabs.sort();
    tabs
}

fn described(socket: &Path, key: &str) -> Option<String> {
    spyc_jar::client::describe(socket)
        .ok()?
        .into_iter()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v)
}

/// The pid of the program in the jar at `socket`, once it answers.
fn program_of(socket: &Path) -> String {
    let mut patience = patience::Patience::new("a jar to say its program's pid");
    loop {
        if let Some(pid) = described(socket, "program_pid") {
            return pid;
        }
        patience.tick(|| format!("{} doesn't answer", socket.display()));
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Ends each jar it names, with its program, however the test ended: a
/// pane's jar waits for an owner for ever.
struct Jars(Vec<PathBuf>);

impl Drop for Jars {
    fn drop(&mut self) {
        for socket in &self.0 {
            let pid = |key| described(socket, key).and_then(|p| p.parse().ok());
            // By its pid as well as its group: a program its `pty-child`
            // hasn't yet made lead a group is in the jar's (#2201).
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

/// What spyc's debug log says, in `state`.
fn debug_log(state: &Path) -> String {
    std::fs::read_dir(state.join("spyc"))
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with("spyc-debug-"))
        .map(|e| std::fs::read_to_string(e.path()).unwrap_or_default())
        .collect()
}

/// #2638: a window resized while spyc was stopped, its shell alone told, is
/// told to a tab out of view as spyc is handed back, not only to those a frame
/// draws. The pane is hidden, so no frame lays its tab out.
#[test]
fn a_hidden_tab_is_told_of_a_window_resized_while_spyc_was_stopped() {
    const LAST: &str = "33-xxx";
    let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
    let _ = std::process::Command::new(spyc)
        .arg("--version")
        .fork_output();
    let home = tempfile::tempdir().unwrap();
    let home = std::fs::canonicalize(home.path()).unwrap();
    let project = home.join("project");
    std::fs::create_dir_all(&project).unwrap();
    // More than the rows the list has over a pane, fewer than it has alone.
    for n in 10..34 {
        std::fs::write(project.join(format!("{n}-{}", "x".repeat(60))), "").unwrap();
    }
    let sizes = home.join("sizes");
    let script = home.join("notes.sh");
    std::fs::write(&script, test_programs::notes_each_size_in(&sizes)).unwrap();
    std::fs::write(
        home.join(".spycrc.toml"),
        format!("[pane]\ntabs = [\"sh {}\"]\n", script.display()),
    )
    .unwrap();
    let runtime = tempfile::Builder::new()
        .prefix("sc")
        .tempdir_in("/tmp")
        .unwrap();
    let mut jars = Jars(Vec::new());
    let shell = Shell::start(&home, &project, runtime.path());
    shell.eventually("the shell's prompt", 0, |s| s.contains("PROMPT> "));
    let at = shell.printed();
    shell.type_keys(format!("'{}'\n", spyc.display()).as_bytes());
    shell.eventually("the tab's program is ready", at, |s| s.contains("ready"));
    let job = job_of(&shell);
    patience::until(
        "spyc saves its tab's jar",
        Duration::from_millis(50),
        || {
            jars.0 = saved_jar_sockets(&home.join("state"));
            jars.0.len() == 1
        },
    );
    assert!(!shell.since(at).contains(LAST), "premise: a pane in view");
    let at = shell.printed();
    // F10, which hides the pane from the list and from the pane alike.
    shell.type_keys(b"\x1b[21~");
    shell.eventually("the pane is hidden", at, |s| s.contains(LAST));
    let told = || std::fs::read_to_string(&sizes).unwrap_or_default();

    let at = shell.printed();
    signal(&job, "-STOP");
    shell.eventually("the shell takes the terminal back", at, |s| {
        s.contains("PROMPT> ")
    });
    let before = told();
    shell.resize(40, 140);
    let at = shell.printed();
    shell.type_keys(b"fg\n");
    shell.eventually("spyc redraws", at, |s| s.contains(LAST));
    patience::until_seen(
        "the hidden tab to be told the window's new size",
        Duration::from_millis(50),
        || {
            let told = told();
            let cols = told.lines().last().and_then(|l| l.split_once(' '));
            told != before
                && cols
                    .is_some_and(|(_, c)| c.parse::<u16>().is_ok_and(|c| (130..=140).contains(&c)))
        },
        || format!("told {:?}, and before the stop {before:?}", told()),
    );
    signal(&job, "-KILL");
}

/// A jarred tab's link outlasts a short stop and continue of spyc, though on
/// Linux each reader's wait then fails with `EINTR` (#1344): none ends, none
/// is left detached, and spyc stays each jar's owner.
#[test]
fn a_short_stop_and_continue_leaves_every_jarred_tab_its_link() {
    const TABS: usize = 3;
    let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
    let _ = std::process::Command::new(spyc)
        .arg("--version")
        .fork_output();
    let home = tempfile::tempdir().unwrap();
    let home = std::fs::canonicalize(home.path()).unwrap();
    let project = home.join("project");
    std::fs::create_dir_all(&project).unwrap();
    std::fs::write(project.join("marker-file.txt"), "x").unwrap();
    let pids = home.join("pids");
    // One program is slow to say it started, as on a loaded machine.
    let tab = |first: &str| {
        let pids = pids.display();
        format!("\"sh -c '{first}echo $$ >> {pids}; exec cat'\"")
    };
    let mut tabs = vec![tab(""); TABS];
    tabs[0] = tab("sleep 5; ");
    std::fs::write(
        home.join(".spycrc.toml"),
        format!("[pane]\ntabs = [{}]\n", tabs.join(", ")),
    )
    .unwrap();
    let runtime = tempfile::Builder::new()
        .prefix("sc")
        .tempdir_in("/tmp")
        .unwrap();
    let shell = Shell::start(&home, &project, runtime.path());
    shell.eventually("the shell's prompt", 0, |s| s.contains("PROMPT> "));
    let at = shell.printed();
    shell.type_keys(format!("'{}' --debug\n", spyc.display()).as_bytes());
    shell.eventually("spyc draws its listing", at, |s| {
        s.contains("marker-file.txt")
    });
    let job = job_of(&shell);
    let state = home.join("state");
    let mut jars = Jars(Vec::new());
    let mut patience = patience::Patience::new(
        "the wait in a_short_stop_and_continue_leaves_every_jarred_tab_its_link",
    );
    loop {
        jars.0 = saved_jar_sockets(&state);
        let owned = jars
            .0
            .iter()
            .filter(|s| described(s, "owner_pid").as_deref() == Some(job.as_str()))
            .count();
        if jars.0.len() == TABS && owned == TABS {
            break;
        }
        patience.tick(|| {
            format!(
                "never: spyc owns its {TABS} tabs' jars; it owns {owned} of {:?}",
                jars.0
            )
        });
        std::thread::sleep(Duration::from_millis(50));
    }
    // Every program has said it started before the stop, so that one more
    // after it is a second start (#2523).
    let started = || std::fs::read_to_string(&pids).unwrap_or_default();
    patience::until_seen(
        "every tab's program says it started",
        Duration::from_millis(50),
        || started().lines().count() >= TABS,
        || format!("fewer than {TABS} programs have started: {:?}", started()),
    );
    let before = started();
    assert_eq!(
        before.lines().count(),
        TABS,
        "more than {TABS} programs started before the stop: {before:?}"
    );
    let first = jars.0.clone();
    let programs = || -> Vec<String> { first.iter().map(|s| program_of(s)).collect() };
    let ran = programs();
    let tabs = saved_tabs(&state);

    let at = shell.printed();
    signal(&job, "-STOP");
    shell.eventually("the shell takes the terminal back", at, |s| {
        s.contains("PROMPT> ")
    });
    // However short: a stop inside every jar's deadline.
    let at = shell.printed();
    shell.type_keys(b"fg\n");
    shell.eventually("spyc redraws", at, |s| s.contains("marker-file.txt"));
    let mut patience = patience::Patience::new(
        "the wait in a_short_stop_and_continue_leaves_every_jarred_tab_its_link",
    );
    let owned = |jars: &Jars| {
        jars.0
            .iter()
            .all(|s| described(s, "owner_pid").as_deref() == Some(job.as_str()))
    };
    while !owned(&jars) {
        patience.tick(|| format!("a stop of spyc lost it a jar: {}", debug_log(&state)));
        std::thread::sleep(Duration::from_millis(50));
    }
    let ended: Vec<String> = debug_log(&state)
        .lines()
        .filter(|l| l.starts_with("jar ") && l.contains(" after "))
        .map(str::to_string)
        .collect();
    assert!(
        ended.is_empty(),
        "a stop of spyc ended its tabs' links: {ended:#?}"
    );
    let drawn = shell.since(at);
    assert!(
        screen::shown(&drawn, (30, 100)).contains("─[1]"),
        "premise: spyc drew its tabs again"
    );
    assert_eq!(
        tab_marks::ever_marked(&drawn, (30, 100), '?'),
        None,
        "a stop of spyc left a tab detached"
    );
    // A tab the test opens now: spyc has done all it does on being continued
    // before it reads these keys, so a save that names this tab names every
    // tab that opened, its program and its jar however slow to start.
    shell.type_keys(b"\x01c\x15cat\r");
    let mut now = Vec::new();
    patience::until_seen(
        "spyc saves the tab the test opened after the stop",
        Duration::from_millis(50),
        || {
            now = saved_tabs(&state);
            now.iter().any(|(command, _)| command == "cat")
        },
        || format!("{:?}", saved_tabs(&state)),
    );
    jars.0 = saved_jar_sockets(&state);
    now.retain(|(command, _)| command != "cat");
    assert_eq!(
        now, tabs,
        "a tab opened or changed its jar at the stop: the tabs saved now, and before it"
    );
    // A second start may be slow to say so: its jar names its program at once.
    assert_eq!(programs(), ran, "a jar runs another program than before");
    assert_eq!(
        started(),
        before,
        "a program started again after the stop: the pids now, and before it"
    );
    signal(&job, "-KILL");
}
