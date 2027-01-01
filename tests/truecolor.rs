#![cfg(unix)]
//! #2185: spyc started where `$COLORTERM` isn't set asks its terminal whether
//! it draws 24-bit colour, and draws in truecolor when it says so. OpenSSH
//! forwards `TERM` and not `COLORTERM`, so this is every SSH login, from
//! spyc's own pane or from a truecolor terminal. Each test runs spyc on a PTY
//! of its own, every directory the test's, with the test playing the terminal:
//! it answers spyc's queries in the order they come, and DECRQSS for SGR
//! (`ESC P $ q m ESC \\`) and XTGETTCAP for `RGB` and `Tc` as the terminal
//! under test would.
// Helpers outside `#[test]` fns, where `.config/clippy.toml`'s test allowance stops.
#![allow(clippy::unwrap_used)]

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use portable_pty::PtySize;

#[path = "../src/patience.rs"]
mod patience;
#[path = "../src/running.rs"]
mod running;
#[path = "../src/test_jars.rs"]
mod test_jars;

#[path = "../src/fork_lock.rs"]
mod fork_lock;
use fork_lock::{openpty_unforked, pty_command, spawn_on};

/// The queries spyc makes of its terminal, and what a terminal answers.
const ANSWERS: &[(&[u8], &[u8])] = &[
    (b"\x1b[6n", b"\x1b[1;1R"),
    (b"\x1b[5n", b"\x1b[0n"),
    (b"\x1b[16t", b"\x1b[6;16;8t"),
    (b"\x1b[?u", b"\x1b[?0u"),
    (b"\x1b[c", b"\x1b[?62;22c"),
    (b"\x1b[0c", b"\x1b[?62;22c"),
];

/// DECRQSS for SGR: the pen's attributes, asked.
const DECRQSS_SGR: &[u8] = b"\x1bP$qm\x1b\\";

/// XTGETTCAP for the terminfo capabilities `RGB` and `Tc`.
const XTGETTCAP_RGB: &[u8] = b"\x1bP+q524742\x1b\\";
const XTGETTCAP_TC: &[u8] = b"\x1bP+q5463\x1b\\";

/// How the terminal under test answers.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// Keeps a 24-bit colour, and says so in DECRQSS as Ghostty (and so
    /// spyc's pane) does: `38:2::r:g:b`. No XTGETTCAP, as spyc's pane.
    KeepsRgb,
    /// No DECRQSS for SGR, and `Tc` from XTGETTCAP, as WezTerm.
    TcOnly,
    /// Answers DECRQSS with the nearest palette colour, and XTGETTCAP that
    /// it has neither capability: a 256-colour terminal.
    Quantizes,
    /// Answers its other queries, never DECRQSS or XTGETTCAP.
    NoDcs,
    /// Answers its other queries as [`Kind::KeepsRgb`] does, never DA1.
    NoDa1,
    /// Answers nothing at all.
    Mute,
}

/// The answer `kind` gives to the DCS query `query`, asked after `before`.
fn dcs_answer(kind: Kind, query: &[u8], before: &[u8]) -> Option<Vec<u8>> {
    match (kind, query) {
        (Kind::KeepsRgb | Kind::NoDa1, DECRQSS_SGR) => {
            let rgb = last_rgb(before)
                .map_or_else(String::new, |(r, g, b)| format!(";38:2::{r}:{g}:{b}"));
            Some(format!("\x1bP1$r0{rgb}m\x1b\\").into_bytes())
        }
        (Kind::TcOnly, XTGETTCAP_TC) => Some(b"\x1bP1+r5463\x1b\\".to_vec()),
        (Kind::TcOnly | Kind::Quantizes, XTGETTCAP_RGB) => Some(b"\x1bP0+r524742\x1b\\".to_vec()),
        (Kind::Quantizes, DECRQSS_SGR) => Some(b"\x1bP1$r0;38:5:16m\x1b\\".to_vec()),
        (Kind::Quantizes, XTGETTCAP_TC) => Some(b"\x1bP0+r5463\x1b\\".to_vec()),
        _ => None,
    }
}

/// The last 24-bit foreground `bytes` set (`ESC [ 38;2;r;g;b m`).
fn last_rgb(bytes: &[u8]) -> Option<(u8, u8, u8)> {
    let text = String::from_utf8_lossy(bytes);
    let at = text.rfind("\x1b[38;2;")?;
    let rest = &text[at + "\x1b[38;2;".len()..];
    let params = &rest[..rest.find('m')?];
    let n: Vec<u8> = params.split(';').filter_map(|p| p.parse().ok()).collect();
    match n[..] {
        [r, g, b] => Some((r, g, b)),
        _ => None,
    }
}

/// The earliest query in `bytes` from `from` on: where it ends, and what
/// this terminal answers, if anything.
fn next_query(kind: Kind, bytes: &[u8], from: usize) -> Option<(usize, Option<Vec<u8>>)> {
    if kind == Kind::Mute {
        return None;
    }
    let find = |q: &[u8]| {
        bytes[from..]
            .windows(q.len())
            .position(|w| w == q)
            .map(|i| from + i)
    };
    let csi = ANSWERS.iter().filter_map(|(q, a)| {
        let answer = (kind != Kind::NoDa1 || !q.ends_with(b"c")).then(|| a.to_vec());
        find(q).map(|at| (at, q.len(), answer))
    });
    let dcs = [DECRQSS_SGR, XTGETTCAP_RGB, XTGETTCAP_TC]
        .into_iter()
        .filter_map(|q| find(q).map(|at| (at, q.len(), dcs_answer(kind, q, &bytes[..at]))));
    csi.chain(dcs)
        .min_by_key(|(at, _, _)| *at)
        .map(|(at, len, answer)| (at + len, answer))
}

/// spyc on a PTY, its home and state in `root`, `vars` set and nothing
/// else (no `COLORTERM` unless `vars` sets it), and the terminal it talks to.
struct Spyc {
    child: Box<dyn portable_pty::Child + Send + Sync>,
    seen: Arc<Mutex<Vec<u8>>>,
    keys: Arc<Mutex<Box<dyn Write + Send>>>,
    /// Set once the terminal has met the end of what is written to it.
    all_read: Arc<AtomicBool>,
}

impl Spyc {
    fn start(root: &Path, kind: Kind, vars: &[(&str, &str)]) -> Self {
        Self::start_args(root, kind, vars, &[])
    }

    /// [`Self::start`], spyc given `args`.
    fn start_args(root: &Path, kind: Kind, vars: &[(&str, &str)], args: &[&str]) -> Self {
        let pair = openpty_unforked(PtySize {
            rows: 30,
            cols: 120,
            pixel_width: 0,
            pixel_height: 0,
        })
        .unwrap();
        let mut cmd = pty_command(env!("CARGO_BIN_EXE_spyc"));
        cmd.args(args);
        cmd.cwd(root);
        cmd.env_clear();
        cmd.env(test_jars::LIFELINE, test_jars::lifeline());
        for (k, v) in [
            ("HOME", root.join("home")),
            ("XDG_STATE_HOME", root.join("state")),
            ("XDG_CONFIG_HOME", root.join("config")),
            ("XDG_DATA_HOME", root.join("data")),
            ("XDG_CACHE_HOME", root.join("cache")),
            ("XDG_RUNTIME_DIR", root.join("run")),
            ("TMPDIR", root.join("tmp")),
        ] {
            std::fs::create_dir_all(&v).unwrap();
            cmd.env(k, v);
        }
        cmd.env("PATH", "/usr/bin:/bin");
        cmd.env("SHELL", "/bin/sh");
        cmd.env("TERM", "xterm-256color");
        for (k, v) in vars {
            cmd.env(k, v);
        }
        if let Some(profile) = std::env::var_os("LLVM_PROFILE_FILE") {
            cmd.env("LLVM_PROFILE_FILE", profile);
        }
        let child = spawn_on(&*pair.slave, cmd).unwrap();
        drop(pair.slave);
        let keys: Arc<Mutex<Box<dyn Write + Send>>> =
            Arc::new(Mutex::new(pair.master.take_writer().unwrap()));
        let seen = Arc::new(Mutex::new(Vec::new()));
        let all_read = Arc::new(AtomicBool::new(false));
        let mut reader = pair.master.try_clone_reader().unwrap();
        {
            let (seen, keys) = (Arc::clone(&seen), Arc::clone(&keys));
            let all_read = Arc::clone(&all_read);
            std::thread::spawn(move || {
                let _master = pair.master;
                let mut buf = [0u8; 8192];
                let mut answered_to = 0;
                while let Ok(n) = reader.read(&mut buf) {
                    if n == 0 {
                        break;
                    }
                    let answers = {
                        let mut seen = seen.lock().unwrap();
                        seen.extend_from_slice(&buf[..n]);
                        let mut answers = Vec::new();
                        while let Some((end, answer)) = next_query(kind, &seen, answered_to) {
                            answered_to = end;
                            answers.extend(answer);
                        }
                        drop(seen);
                        answers
                    };
                    let mut keys = keys.lock().unwrap();
                    for answer in answers {
                        let _ = keys.write_all(&answer).and_then(|()| keys.flush());
                    }
                }
                all_read.store(true, Ordering::SeqCst);
            });
        }
        Self {
            child,
            seen,
            keys,
            all_read,
        }
    }

    fn type_keys(&self, keys: &[u8]) {
        let mut w = self.keys.lock().unwrap();
        w.write_all(keys).unwrap();
        w.flush().unwrap();
    }

    fn exited(&mut self) -> bool {
        self.child.try_wait().unwrap().is_some()
    }

    fn text(&self) -> String {
        String::from_utf8_lossy(&self.seen.lock().unwrap()).into_owned()
    }

    /// spyc's first frame, from its first synchronized update to the end of
    /// it, once it has drawn one.
    fn first_frame(&self) -> String {
        const BEGIN: &str = "\x1b[?2026h";
        const END: &str = "\x1b[?2026l";
        let frame = |text: &str| {
            let at = text.find(BEGIN)?;
            let len = text[at..].find(END)?;
            Some(text[at..at + len].to_string())
        };
        patience::until_seen(
            "spyc to draw its first frame",
            Duration::from_millis(50),
            || frame(&self.text()).is_some(),
            || format!("{:?}", self.text()),
        );
        frame(&self.text()).unwrap()
    }

    /// What spyc draws until `row` of the list is on the screen: the frames
    /// before it, where the folder is still being read, and the one it is in.
    fn frames_until(&self, row: &str) -> String {
        const BEGIN: &str = "\x1b[?2026h";
        const END: &str = "\x1b[?2026l";
        let frames = |text: &str| {
            let from = text.find(BEGIN)?;
            let at = from + text[from..].find(row)?;
            let len = text[at..].find(END)?;
            Some(text[from..at + len].to_string())
        };
        patience::until_seen(
            "spyc to draw the list",
            Duration::from_millis(50),
            || frames(&self.text()).is_some(),
            || format!("{:?}", self.text()),
        );
        frames(&self.text()).unwrap()
    }

    /// The colours of spyc's first frame: whether it drew them in 24-bit.
    fn first_frame_in_truecolor(&self) -> bool {
        let frame = self.first_frame();
        let rgb = frame.contains("\x1b[38;2;") || frame.contains("\x1b[48;2;");
        let indexed = frame.contains("\x1b[38;5;") || frame.contains("\x1b[48;5;");
        assert!(rgb || indexed, "the first frame drew no colour: {frame:?}");
        rgb
    }
}

impl Drop for Spyc {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Ends every jar still answering under its directory, with its program,
/// however the test ended: a session's own jar runs on with no terminal.
struct Jars(PathBuf);

impl Drop for Jars {
    fn drop(&mut self) {
        let mut dirs = vec![self.0.clone()];
        while let Some(dir) = dirs.pop() {
            for entry in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
                use std::os::unix::fs::FileTypeExt;
                let Ok(kind) = entry.file_type() else {
                    continue;
                };
                if kind.is_dir() {
                    dirs.push(entry.path());
                } else if kind.is_socket() {
                    let described = spyc_jar::client::describe(&entry.path()).unwrap_or_default();
                    let pid = |key: &str| {
                        described
                            .iter()
                            .find(|(k, _)| k == key)
                            .and_then(|(_, v)| v.parse().ok())
                            .and_then(rustix::process::Pid::from_raw)
                    };
                    // By its pid as well as its group: a program its
                    // `pty-child` hasn't yet made lead a group is in the
                    // jar's (#2201).
                    if let Some(p) = pid("program_pid") {
                        let _ =
                            rustix::process::kill_process_group(p, rustix::process::Signal::KILL);
                        let _ = rustix::process::kill_process(p, rustix::process::Signal::KILL);
                    }
                    if let Some(p) = pid("pid") {
                        let _ = rustix::process::kill_process(p, rustix::process::Signal::KILL);
                    }
                }
            }
        }
    }
}

fn scratch() -> (tempfile::TempDir, PathBuf) {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::Builder::new()
        .prefix("tc")
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir_in("/tmp")
        .unwrap();
    let root = std::fs::canonicalize(dir.path()).unwrap();
    (dir, root)
}

/// No `COLORTERM` (an SSH login), and a terminal that keeps the 24-bit colour
/// it was asked about: spyc draws in truecolor.
#[test]
fn a_terminal_that_keeps_a_24_bit_colour_gets_truecolor_without_colorterm() {
    let (_dir, root) = scratch();
    let spyc = Spyc::start(&root, Kind::KeepsRgb, &[]);
    assert!(
        spyc.first_frame_in_truecolor(),
        "drew in 256 colours for a terminal that keeps 24-bit colour; the terminal saw {:?}",
        spyc.text()
    );
}

/// GNU screen inherits a truecolor terminal it can't draw for: inside it
/// (`$STY`), spyc stays at 256 colours whatever answers.
#[test]
fn inside_screen_spyc_stays_at_256_colours() {
    let (_dir, root) = scratch();
    let spyc = Spyc::start(&root, Kind::KeepsRgb, &[("STY", "4242.pts-0.host")]);
    assert!(!spyc.first_frame_in_truecolor(), "{:?}", spyc.text());
}

/// No `COLORTERM`, no DECRQSS for SGR, and `Tc` from XTGETTCAP (WezTerm):
/// spyc draws in truecolor.
#[test]
fn a_terminal_whose_terminfo_has_tc_gets_truecolor_without_colorterm() {
    let (_dir, root) = scratch();
    let spyc = Spyc::start(&root, Kind::TcOnly, &[]);
    assert!(
        spyc.first_frame_in_truecolor(),
        "drew in 256 colours for a terminal that has Tc; the terminal saw {:?}",
        spyc.text()
    );
}

/// A terminal that answers with a palette colour, and has neither `RGB` nor
/// `Tc`, draws 256 colours.
#[test]
fn a_terminal_that_answers_with_a_palette_colour_gets_256_colours() {
    let (_dir, root) = scratch();
    let spyc = Spyc::start(&root, Kind::Quantizes, &[]);
    assert!(!spyc.first_frame_in_truecolor(), "{:?}", spyc.text());
}

/// A terminal that never answers DECRQSS or XTGETTCAP gets 256 colours: no
/// answer is never taken for a yes.
#[test]
fn a_terminal_that_never_answers_the_colour_queries_gets_256_colours() {
    let (_dir, root) = scratch();
    let spyc = Spyc::start(&root, Kind::NoDcs, &[]);
    assert!(!spyc.first_frame_in_truecolor(), "{:?}", spyc.text());
}

/// A terminal that answers nothing at all gets 256 colours once the probe's
/// wait has ended.
#[test]
fn a_terminal_that_answers_nothing_gets_256_colours() {
    let (_dir, root) = scratch();
    let spyc = Spyc::start(&root, Kind::Mute, &[]);
    assert!(!spyc.first_frame_in_truecolor(), "{:?}", spyc.text());
}

/// #2254: a terminal that answers the keyboard question and never DA1 gets a
/// frame once the probe's wait has ended, drawn by what it did answer. No
/// wait at start is for that one answer alone.
#[test]
fn a_terminal_that_never_answers_da1_gets_its_first_frame() {
    let (_dir, root) = scratch();
    let spyc = Spyc::start(&root, Kind::NoDa1, &[]);
    assert!(spyc.first_frame_in_truecolor(), "{:?}", spyc.text());
}

/// `COLORTERM=truecolor` keeps its meaning, with no answer to back it.
#[test]
fn colorterm_still_gives_truecolor() {
    let (_dir, root) = scratch();
    let spyc = Spyc::start(&root, Kind::NoDcs, &[("COLORTERM", "truecolor")]);
    assert!(spyc.first_frame_in_truecolor(), "{:?}", spyc.text());
}

/// #2185 after `^d`: the spyc `^d` hands the session to runs in its own
/// jar with no terminal to ask. A session whose terminal answered that it
/// draws 24-bit colour is drawn in truecolor again once that terminal
/// attaches, as an SSH login's `^d` and `spyc attach` have it.
#[test]
fn a_session_handed_over_by_ctrl_d_keeps_the_truecolor_its_terminal_answered() {
    let (_dir, root) = scratch();
    let _jars = Jars(root.clone());
    let mut first = Spyc::start(&root, Kind::KeepsRgb, &[]);
    assert!(first.first_frame_in_truecolor(), "{:?}", first.text());
    first.type_keys(b"\x04\x04");
    patience::until(
        "the first spyc to hand its session over and end",
        Duration::from_millis(50),
        || first.exited(),
    );
    // Its last words may still be on their way here once it has exited.
    patience::until(
        "the terminal to have read all that the first spyc wrote",
        Duration::from_millis(50),
        || first.all_read.load(Ordering::SeqCst),
    );
    assert!(
        first.text().contains("spyc attach"),
        "the first spyc ended without handing its session over: {:?}",
        first.text()
    );
    let back = Spyc::start_args(&root, Kind::KeepsRgb, &[], &["attach"]);
    assert!(
        back.first_frame_in_truecolor(),
        "after `^d` and `spyc attach` the session drew in 256 colours; the terminal saw {:?}",
        back.text()
    );
}

/// spyc's debug log is in the state directory, here below the folder spyc
/// watches. A line it writes there is no change to tell itself of, which would
/// write the next: each turn of that keeps the loop awake. Another spyc's log is
/// a file like any other.
#[test]
fn a_debug_log_in_a_watched_folder_does_not_feed_itself() {
    const OTHERS: &str = "spyc-debug-1.log";
    let (_dir, root) = scratch();
    let spyc = Spyc::start(&root, Kind::KeepsRgb, &[("SPYC_DEBUG", "1")]);
    let state = root.join("state/spyc");
    let own = || {
        let files = std::fs::read_dir(&state).ok()?.flatten();
        let mut names = files.map(|e| e.file_name().to_string_lossy().into_owned());
        names.find(|name| name.starts_with("spyc-debug-") && name != OTHERS)
    };
    // The watcher's lines about `name`.
    let heard = |name: &str| {
        let log = own().and_then(|own| std::fs::read_to_string(state.join(own)).ok());
        let about = format!("/{name} (listing=");
        let log = log.unwrap_or_default();
        let lines = log.lines().filter(|l| l.starts_with("watcher event: "));
        lines.filter(|l| l.contains(&about)).count()
    };
    // Written again until it is heard: the first ones may come before spyc
    // watches. Each is heard after the lines the one before it wrote.
    for file in ["one", "two", "three", "four"].map(|name| root.join(name)) {
        let name = file.file_name().unwrap().to_str().unwrap();
        patience::until_seen(
            "spyc to hear of a file",
            Duration::from_millis(200),
            || {
                std::fs::write(&file, "x").unwrap();
                heard(name) > 0
            },
            || format!("{name}: {}", spyc.text()),
        );
    }
    patience::until(
        "spyc to hear of another spyc's debug log",
        Duration::from_millis(200),
        || {
            std::fs::write(state.join(OTHERS), "x").unwrap();
            heard(OTHERS) > 0
        },
    );
    let own = own().unwrap();
    assert_eq!(heard(&own), 0, "lines in {own} about itself");
}

/// A copy of that log has its name, as `cp` gives it, and is the user's own file:
/// spyc hears of it, or its list would go without.
#[test]
fn a_copy_of_the_debug_log_is_heard_of() {
    let (_dir, root) = scratch();
    let spyc = Spyc::start(&root, Kind::KeepsRgb, &[("SPYC_DEBUG", "1")]);
    let state = root.join("state/spyc");
    let own = || {
        let files = std::fs::read_dir(&state).ok()?.flatten();
        let mut logs = files.map(|e| e.path());
        logs.find(|log| log.to_string_lossy().contains("spyc-debug-"))
    };
    patience::until("spyc to log", Duration::from_millis(50), || own().is_some());
    let own = own().unwrap();
    let name = own.file_name().unwrap().to_str().unwrap();
    let folder = root.file_name().unwrap().to_str().unwrap();
    let about = format!("/{folder}/{name} (listing=");
    patience::until_seen(
        "spyc to hear of the copy",
        Duration::from_millis(200),
        || {
            std::fs::write(root.join(name), "a copy").unwrap();
            let log = std::fs::read_to_string(&own).unwrap();
            log.lines()
                .any(|l| l.starts_with("watcher event: ") && l.contains(&about))
        },
        || spyc.text(),
    );
}

/// Whether SGR parameter `p` sets a colour. `39`, `49` and `59` set the
/// terminal's own.
fn sets_a_colour(p: &str) -> bool {
    let n = p.parse().unwrap_or(0);
    matches!(n, 30..=38 | 40..=48 | 58 | 90..=97 | 100..=107)
}

/// The SGR sequences in `frame` that set a colour.
fn colours_set(frame: &str) -> Vec<&str> {
    frame
        .split("\x1b[")
        .skip(1)
        .filter_map(|rest| rest.split_once('m').map(|(params, _)| params))
        .filter(|params| params.chars().all(|c| c.is_ascii_digit() || c == ';'))
        .filter(|params| params.split(';').any(sets_a_colour))
        .collect()
}

/// #2601: with `NO_COLOR` set spyc draws with no colour, and what mono marks
/// with an attribute still shows: the list's cursor is in reverse video, not
/// undone by an SGR with nothing in it, which is a reset.
#[test]
fn no_color_draws_a_frame_with_no_colour_and_a_cursor_that_shows() {
    let (_dir, root) = scratch();
    let vars = [("NO_COLOR", "1"), ("COLORTERM", "truecolor")];
    let spyc = Spyc::start(&root, Kind::KeepsRgb, &vars);
    let frame = spyc.frames_until("config");
    assert!(colours_set(&frame).is_empty(), "a colour: {frame:?}");
    assert!(frame.contains("\x1b[7m"), "no reverse video: {frame:?}");
    assert!(!frame.contains("\x1b[;m"), "an empty SGR: {frame:?}");
}

/// `NO_COLOR` set to nothing is `NO_COLOR` not set (<https://no-color.org>).
#[test]
fn an_empty_no_color_says_nothing() {
    let (_dir, root) = scratch();
    let vars = [("NO_COLOR", ""), ("COLORTERM", "truecolor")];
    let spyc = Spyc::start(&root, Kind::NoDcs, &vars);
    assert!(spyc.first_frame_in_truecolor(), "{:?}", spyc.text());
}

/// A depth asked for by name with `--color` wins over `NO_COLOR`.
#[test]
fn a_depth_named_by_color_wins_over_no_color() {
    let (_dir, root) = scratch();
    let args = ["--color", "truecolor"];
    let spyc = Spyc::start_args(&root, Kind::NoDcs, &[("NO_COLOR", "1")], &args);
    assert!(spyc.first_frame_in_truecolor(), "{:?}", spyc.text());
}

/// So does one the user's configuration names in `[layout] color_depth`.
#[test]
fn a_depth_the_configuration_names_wins_over_no_color() {
    let (_dir, root) = scratch();
    std::fs::create_dir_all(root.join("home")).unwrap();
    let rc = "[layout]\ncolor_depth = \"256\"\n";
    std::fs::write(root.join("home/.spycrc.toml"), rc).unwrap();
    let spyc = Spyc::start(&root, Kind::NoDcs, &[("NO_COLOR", "1")]);
    assert!(!spyc.first_frame_in_truecolor(), "{:?}", spyc.text());
}

/// A session is drawn as the terminal attached now has it: attached from one
/// with `NO_COLOR` set, it has no colour, though it started in colour.
#[test]
fn a_session_attached_with_no_color_set_is_drawn_with_no_colour() {
    let (_dir, root) = scratch();
    let _jars = Jars(root.clone());
    let mut first = Spyc::start(&root, Kind::KeepsRgb, &[]);
    assert!(first.first_frame_in_truecolor(), "{:?}", first.text());
    first.type_keys(b"\x04\x04");
    patience::until(
        "the first spyc to hand its session over and end",
        Duration::from_millis(50),
        || first.exited(),
    );
    let vars = [("NO_COLOR", "1")];
    let back = Spyc::start_args(&root, Kind::KeepsRgb, &vars, &["attach"]);
    let frame = back.first_frame();
    assert!(colours_set(&frame).is_empty(), "a colour: {frame:?}");
}
