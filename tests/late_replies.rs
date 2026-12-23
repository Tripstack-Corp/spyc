#![cfg(unix)]
//! #2208: a terminal's reply that comes after spyc's startup probe stopped
//! reading is never typed into spyc as keys. Its DCS (`ESC P … ESC \`) and
//! APC (`ESC _ … ESC \`) strings reach the input reader whole, or split
//! across reads, and it drops them. Each test runs spyc on a PTY of its own,
//! every directory the test's, with the test playing a terminal that answers
//! every query of the probe late, then types one key; spyc's key trace must
//! show that key and nothing before it.
//!
//! With every answer in on time, no reply is due: keys that start like a
//! reply's string go as typed.
// Helpers outside `#[test]` fns, where `.config/clippy.toml`'s test allowance stops.
#![allow(clippy::unwrap_used)]

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use portable_pty::{CommandBuilder, PtySize, native_pty_system};

#[path = "../src/patience.rs"]
mod patience;
#[path = "../src/test_jars.rs"]
mod test_jars;

#[path = "../src/fork_lock.rs"]
mod fork_lock;
use fork_lock::spawn_on;

/// The queries the terminal answers before the probe, at once.
const AT_ONCE: &[(&[u8], &[u8])] = &[
    (b"\x1b[6n", b"\x1b[1;1R"),
    (b"\x1b[5n", b"\x1b[0n"),
    (b"\x1b[?u", b"\x1b[?0u"),
    (b"\x1b[c", b"\x1b[?62;22c"),
];

/// The image probe's queries, and a terminal's answers: the kitty graphics
/// query (an APC answer), the cell size, XTGETTCAP for `RGB` and `Tc` and
/// DECRQSS for the pen (DCS answers), and DA1.
const KITTY_QUERY: &[u8] = b"\x1b_Gi=31,s=1,v=1,a=q,t=d,f=24;AAAA\x1b\\";
const PROBE: &[(&[u8], &[u8], Answers)] = &[
    (KITTY_QUERY, b"\x1b_Gi=31;OK\x1b\\", Answers::Kitty),
    (b"\x1b[16t", b"\x1b[6;16;8t", Answers::Always),
    (
        b"\x1bP+q524742\x1b\\",
        b"\x1bP1+r524742=382F382F38\x1b\\",
        Answers::Dcs,
    ),
    (b"\x1bP+q5463\x1b\\", b"\x1bP1+r5463\x1b\\", Answers::Dcs),
    (
        b"\x1bP$qm\x1b\\",
        b"\x1bP1$r0;38:2::1:2:3m\x1b\\",
        Answers::Dcs,
    ),
    (b"\x1b[c", b"\x1b[?62;22c", Answers::Always),
];

/// Which of the probe's queries a terminal answers.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Answers {
    Always,
    Kitty,
    Dcs,
}

/// How the terminal under test answers the probe.
#[derive(Clone, Copy)]
struct Terminal {
    /// It answers the kitty graphics query.
    kitty: bool,
    /// It answers XTGETTCAP and DECRQSS.
    dcs: bool,
    /// How long after the probe asks it answers.
    late: Duration,
    /// How it writes each late DCS or APC answer.
    split: Split,
    /// It answers on time, but spyc is stopped (`SIGSTOP`) from the probe's
    /// questions until `late` has passed.
    stall: bool,
    /// It answers DA1.
    da1: bool,
}

/// How a terminal writes a DCS or APC answer, so how spyc's reads split it.
#[derive(Clone, Copy)]
enum Split {
    /// In one write.
    Whole,
    /// A byte at a time, 10 ms apart.
    Bytes,
    /// Its `ESC`, then its start and body, then the `ESC` and the `\` of its
    /// end, `gap` apart: a busy machine's pause between a reply's reads.
    Parts(Duration),
}

impl Split {
    fn parts(self, answer: &[u8]) -> Vec<&[u8]> {
        match self {
            Self::Whole => vec![answer],
            Self::Bytes => answer.chunks(1).collect(),
            Self::Parts(_) => {
                let end = answer.len() - 2;
                vec![
                    &answer[..1],
                    &answer[1..end],
                    &answer[end..=end],
                    &answer[end + 1..],
                ]
            }
        }
    }

    const fn gap(self) -> Duration {
        match self {
            Self::Parts(gap) => gap,
            Self::Whole | Self::Bytes => Duration::from_millis(10),
        }
    }
}

impl Terminal {
    fn answers(self, which: Answers) -> bool {
        match which {
            Answers::Always => true,
            Answers::Kitty => self.kitty,
            Answers::Dcs => self.dcs,
        }
    }
}

/// The earliest query of `queries` in `bytes` from `from` on: where it
/// ends, and its index.
fn next_of<T>(
    queries: &[T],
    query: impl Fn(&T) -> &[u8],
    bytes: &[u8],
    from: usize,
) -> Option<(usize, usize)> {
    queries
        .iter()
        .enumerate()
        .filter_map(|(i, q)| {
            let q = query(q);
            bytes[from..]
                .windows(q.len())
                .position(|w| w == q)
                .map(|at| (from + at, i, q.len()))
        })
        .min_by_key(|(at, _, _)| *at)
        .map(|(at, i, len)| (at + len, i))
}

/// spyc on a PTY, its home and state in `root`, keys traced, with
/// `terminal` answering it.
struct Spyc {
    child: Box<dyn portable_pty::Child + Send + Sync>,
    keys: Arc<Mutex<Box<dyn Write + Send>>>,
    /// Set once the terminal has written every late answer.
    answered: Arc<AtomicBool>,
    state: PathBuf,
}

impl Spyc {
    fn start(root: &Path, terminal: Terminal) -> Self {
        Self::start_named(root, terminal, &[])
    }

    /// [`Self::start`], with the variables that name the terminal.
    fn start_named(root: &Path, terminal: Terminal, named: &[(&str, &str)]) -> Self {
        let pair = native_pty_system()
            .openpty(PtySize {
                rows: 30,
                cols: 120,
                pixel_width: 0,
                pixel_height: 0,
            })
            .unwrap();
        let mut cmd = CommandBuilder::new(env!("CARGO_BIN_EXE_spyc"));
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
        cmd.env("SPYC_KEY_TRACE", "1");
        for (k, v) in named {
            cmd.env(k, v);
        }
        if let Some(profile) = std::env::var_os("LLVM_PROFILE_FILE") {
            cmd.env("LLVM_PROFILE_FILE", profile);
        }
        let child = spawn_on(&*pair.slave, cmd).unwrap();
        let pid = i32::try_from(child.process_id().unwrap()).unwrap();
        let pid = rustix::process::Pid::from_raw(pid).unwrap();
        drop(pair.slave);
        let keys: Arc<Mutex<Box<dyn Write + Send>>> =
            Arc::new(Mutex::new(pair.master.take_writer().unwrap()));
        let answered = Arc::new(AtomicBool::new(false));
        let mut reader = pair.master.try_clone_reader().unwrap();
        let late = Arc::new(Mutex::new(Vec::<&'static [u8]>::new()));
        {
            let (keys, late) = (Arc::clone(&keys), Arc::clone(&late));
            std::thread::spawn(move || {
                let _master = pair.master;
                let mut seen = Vec::new();
                let (mut before, mut during) = (0, None::<usize>);
                let mut buf = [0u8; 8192];
                while let Ok(n) = reader.read(&mut buf) {
                    if n == 0 {
                        break;
                    }
                    seen.extend_from_slice(&buf[..n]);
                    // Before the probe, its first query (the kitty graphics
                    // one, else the cell size) unseen: answered at once.
                    let probe_at = [KITTY_QUERY, b"\x1b[16t".as_slice()]
                        .iter()
                        .filter_map(|q| seen.windows(q.len()).position(|w| w == *q))
                        .min();
                    let upto = probe_at.unwrap_or(seen.len());
                    while let Some((end, i)) = next_of(AT_ONCE, |q| q.0, &seen[..upto], before) {
                        before = end;
                        let _ = keys.lock().unwrap().write_all(AT_ONCE[i].1);
                    }
                    let Some(at) = probe_at else { continue };
                    let mut from = during.unwrap_or(at);
                    while let Some((end, i)) = next_of(PROBE, |q| q.0, &seen, from) {
                        from = end;
                        if terminal.answers(PROBE[i].2) {
                            late.lock().unwrap().push(PROBE[i].1);
                        }
                    }
                    during = Some(from);
                }
            });
        }
        {
            let (keys, late, answered) =
                (Arc::clone(&keys), Arc::clone(&late), Arc::clone(&answered));
            std::thread::spawn(move || {
                use rustix::process::{Signal, kill_process};
                // The probe's queries go in one write, DA1 last: once DA1's
                // answer is queued, every answer is.
                patience::until("the probe to ask", Duration::from_millis(10), || {
                    late.lock().unwrap().last() == Some(&&b"\x1b[?62;22c"[..])
                });
                if terminal.stall {
                    kill_process(pid, Signal::STOP).unwrap();
                } else {
                    std::thread::sleep(terminal.late);
                }
                let late = late.lock().unwrap().clone();
                let mut keys = keys.lock().unwrap();
                for answer in late {
                    if answer == b"\x1b[?62;22c" && !terminal.da1 {
                        continue;
                    }
                    // A DCS or APC string, a byte at a time; a CSI answer
                    // split is crossterm's to read, not the input reader's.
                    let parts = terminal.split.parts(answer);
                    if parts.len() > 1 && matches!(answer, [0x1b, b'P' | b'_', ..]) {
                        for part in parts {
                            let _ = keys.write_all(part).and_then(|()| keys.flush());
                            std::thread::sleep(terminal.split.gap());
                        }
                    } else {
                        let _ = keys.write_all(answer).and_then(|()| keys.flush());
                    }
                }
                drop(keys);
                if terminal.stall {
                    std::thread::sleep(terminal.late);
                    kill_process(pid, Signal::CONT).unwrap();
                }
                answered.store(true, Ordering::SeqCst);
            });
        }
        Self {
            child,
            keys,
            answered,
            state: root.join("state"),
        }
    }

    /// Every key spyc's trace has taken in.
    fn traced_keys(&self) -> Vec<String> {
        let mut dirs = vec![self.state.clone()];
        let mut lines = Vec::new();
        while let Some(dir) = dirs.pop() {
            for e in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
                let path = e.path();
                if path.is_dir() {
                    dirs.push(path);
                } else if e
                    .file_name()
                    .to_string_lossy()
                    .starts_with("spyc-key-trace-")
                {
                    let text = std::fs::read_to_string(&path).unwrap_or_default();
                    lines.extend(text.lines().filter(|l| l.contains("RX ")).map(String::from));
                }
            }
        }
        lines
    }

    /// Once the late answers are written, type Down; once spyc has taken a
    /// key in, every key it took.
    fn keys_after_the_late_answers(&self) -> Vec<String> {
        patience::until(
            "the terminal's late answers",
            Duration::from_millis(50),
            || self.answered.load(Ordering::SeqCst),
        );
        {
            let mut w = self.keys.lock().unwrap();
            w.write_all(b"\x1b[B").unwrap();
            w.flush().unwrap();
        }
        patience::until("spyc to take a key in", Duration::from_millis(50), || {
            !self.traced_keys().is_empty()
        });
        self.traced_keys()
    }
}

impl Drop for Spyc {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn scratch() -> (tempfile::TempDir, PathBuf) {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::Builder::new()
        .prefix("lr")
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir_in("/tmp")
        .unwrap();
    let root = std::fs::canonicalize(dir.path()).unwrap();
    (dir, root)
}

impl Spyc {
    fn type_bytes(&self, bytes: &[u8]) {
        let mut w = self.keys.lock().unwrap();
        w.write_all(bytes).unwrap();
        w.flush().unwrap();
    }

    /// Once the terminal has answered, type Down and wait for spyc to take it
    /// in: its input reader is reading.
    fn reading(&self) {
        patience::until("the terminal's answers", Duration::from_millis(50), || {
            self.answered.load(Ordering::SeqCst)
        });
        self.type_bytes(b"\x1b[B");
        patience::until("spyc to take Down in", Duration::from_millis(5), || {
            !self.traced_keys().is_empty()
        });
    }

    /// Type Down until spyc takes one in: a probe that waits out its 2 s
    /// reads those typed meanwhile.
    fn reading_after_the_probe(&self) {
        patience::until("spyc to take Down in", Duration::from_millis(100), || {
            self.type_bytes(b"\x1b[B");
            !self.traced_keys().is_empty()
        });
    }

    /// Type a lone `Esc`: how long until spyc takes it in, with no key after
    /// it.
    fn esc_held(&self) -> Duration {
        let typed = Instant::now();
        self.type_bytes(b"\x1b");
        patience::until("spyc to take Esc in", Duration::from_millis(5), || {
            self.traced_keys().iter().any(|l| l.contains("code=Esc"))
        });
        typed.elapsed()
    }

    /// Once spyc has taken `n` keys in, every key it took.
    fn keys_once_it_took(&self, n: usize) -> Vec<String> {
        patience::until("spyc to take the keys in", Duration::from_millis(5), || {
            self.traced_keys().len() >= n
        });
        self.traced_keys()
    }
}

/// A terminal that answers every question of the probe on time: no reply is
/// due once spyc reads its keys.
const ON_TIME: Terminal = Terminal {
    kitty: true,
    dcs: true,
    late: Duration::ZERO,
    split: Split::Whole,
    stall: false,
    da1: true,
};

/// With no reply due, a string's start that came in one write with keys that
/// aren't a reply's opening goes as typed, with them, in order.
#[test]
fn a_string_start_in_one_write_with_keys_goes_as_typed() {
    let (_dir, root) = scratch();
    let spyc = Spyc::start(&root, ON_TIME);
    spyc.reading();
    spyc.type_bytes(b"\x1bP1+x\x1b_ab");
    let keys = spyc.keys_once_it_took(8);
    let codes: Vec<&str> = keys[1..]
        .iter()
        .filter_map(|l| l.split(" code=").nth(1)?.split(" pane_focused").next())
        .collect();
    assert_eq!(
        codes,
        [
            "Char('P') mods=KeyModifiers(SHIFT | ALT)",
            "Char('1') mods=KeyModifiers(0x0)",
            "Char('+') mods=KeyModifiers(0x0)",
            "Char('x') mods=KeyModifiers(0x0)",
            "Char('_') mods=KeyModifiers(ALT)",
            "Char('a') mods=KeyModifiers(0x0)",
            "Char('b') mods=KeyModifiers(0x0)",
        ],
        "{keys:#?}"
    );
}

/// The key typed after the late answers, and nothing else, reached spyc.
fn only_the_typed_key(keys: &[String]) {
    assert!(
        keys.len() == 1 && keys[0].contains("code=Down"),
        "a late answer was typed into spyc as keys: {keys:#?}"
    );
}

/// A Ghostty-like terminal (kitty graphics, XTGETTCAP and DECRQSS) answering
/// 2.5 s late, after the probe's 2 s wait.
#[test]
fn a_late_reply_types_no_keys() {
    let (_dir, root) = scratch();
    let spyc = Spyc::start(
        &root,
        Terminal {
            kitty: true,
            dcs: true,
            late: Duration::from_millis(2500),
            split: Split::Whole,
            stall: false,
            da1: true,
        },
    );
    only_the_typed_key(&spyc.keys_after_the_late_answers());
}

/// The kitty graphics answer alone, 2.1 s late: an APC string.
#[test]
fn a_late_kitty_graphics_reply_types_no_keys() {
    let (_dir, root) = scratch();
    let spyc = Spyc::start(
        &root,
        Terminal {
            kitty: true,
            dcs: false,
            late: Duration::from_millis(2100),
            split: Split::Whole,
            stall: false,
            da1: true,
        },
    );
    only_the_typed_key(&spyc.keys_after_the_late_answers());
}

/// The same answers, late, each string a byte at a time, so split across
/// reads, `ESC` from what follows it included.
#[test]
fn a_late_reply_split_across_reads_types_no_keys() {
    let (_dir, root) = scratch();
    let spyc = Spyc::start(
        &root,
        Terminal {
            kitty: true,
            dcs: true,
            late: Duration::from_millis(2100),
            split: Split::Bytes,
            stall: false,
            da1: true,
        },
    );
    only_the_typed_key(&spyc.keys_after_the_late_answers());
}

/// The same answers, late, each string's parts 450 ms apart, as a busy Mac
/// read them (#2310): the reply is still due, so no part of it is a key,
/// however long the next part takes within the wait for it.
#[test]
fn a_late_reply_whose_parts_come_far_apart_types_no_keys() {
    let (_dir, root) = scratch();
    let spyc = Spyc::start(
        &root,
        Terminal {
            kitty: true,
            dcs: true,
            late: Duration::from_millis(2100),
            split: Split::Parts(Duration::from_millis(450)),
            stall: false,
            da1: true,
        },
    );
    only_the_typed_key(&spyc.keys_after_the_late_answers());
}

/// The answers on time, but spyc stopped from the moment it asks until 2.5 s
/// on, past the probe's wait: it wakes to find every answer there.
#[test]
fn a_reply_that_waits_for_a_stalled_spyc_types_no_keys() {
    let (_dir, root) = scratch();
    let spyc = Spyc::start(
        &root,
        Terminal {
            kitty: true,
            dcs: true,
            late: Duration::from_millis(2500),
            split: Split::Whole,
            stall: true,
            da1: true,
        },
    );
    only_the_typed_key(&spyc.keys_after_the_late_answers());
}

/// The stall without the kitty graphics answer: a CSI answer comes first.
#[test]
fn a_reply_without_kitty_that_waits_for_a_stalled_spyc_types_no_keys() {
    let (_dir, root) = scratch();
    let spyc = Spyc::start(
        &root,
        Terminal {
            kitty: false,
            dcs: true,
            late: Duration::from_millis(2500),
            split: Split::Whole,
            stall: true,
            da1: true,
        },
    );
    only_the_typed_key(&spyc.keys_after_the_late_answers());
}

/// How long a lone `Esc` may take where none is held for a reply: far above
/// a loaded machine's delay, and far below the 10 s a reply is waited for.
const NOT_HELD: Duration = Duration::from_secs(5);

/// Once each late string has come, a lone `Esc` goes at once: it isn't kept
/// until the wait for replies ends, though crossterm says nothing of the DA1
/// answer that came last.
#[test]
fn a_lone_esc_goes_at_once_once_the_late_strings_have_come() {
    let (_dir, root) = scratch();
    let spyc = Spyc::start(
        &root,
        Terminal {
            late: Duration::from_millis(2500),
            ..ON_TIME
        },
    );
    spyc.reading();
    let held = spyc.esc_held();
    assert!(held < NOT_HELD, "Esc was held {held:?}");
}

/// Where no string was asked for (WezTerm, its 24-bit colour known by name)
/// and DA1 is never answered, a lone `Esc` goes at once.
#[test]
fn a_lone_esc_goes_at_once_where_only_da1_was_asked_for() {
    let (_dir, root) = scratch();
    let spyc = Spyc::start_named(
        &root,
        Terminal {
            da1: false,
            ..ON_TIME
        },
        &[
            ("WEZTERM_EXECUTABLE", "/usr/bin/wezterm"),
            ("COLORTERM", "truecolor"),
        ],
    );
    spyc.reading_after_the_probe();
    let held = spyc.esc_held();
    assert!(held < NOT_HELD, "Esc was held {held:?}");
}

/// In a tmux that drops what spyc asks the terminal outside it, as is its
/// default, a lone `Esc` goes at once: no answer will come.
#[test]
fn a_lone_esc_goes_at_once_in_a_tmux_that_passes_nothing_on() {
    let (_dir, root) = scratch();
    let spyc = Spyc::start_named(
        &root,
        Terminal {
            late: Duration::from_secs(3600),
            ..ON_TIME
        },
        &[("TERM", "tmux-256color")],
    );
    spyc.reading_after_the_probe();
    let held = spyc.esc_held();
    assert!(held < NOT_HELD, "Esc was held {held:?}");
}

/// Where each string was answered on time and DA1 never is, a lone `Esc`
/// waits a moment for the rest of that answer, not until the wait ends.
#[test]
fn a_lone_esc_waits_a_moment_where_da1_alone_never_comes() {
    let (_dir, root) = scratch();
    let spyc = Spyc::start(
        &root,
        Terminal {
            da1: false,
            ..ON_TIME
        },
    );
    spyc.reading_after_the_probe();
    let held = spyc.esc_held();
    assert!(held < NOT_HELD, "Esc was held {held:?}");
}
