#![cfg(unix)]
//! What a panic leaves behind where nothing but a bug could make one, and
//! what spyc does with keys typed while it starts: each test runs spyc on a
//! PTY of its own with `SPYC_PANIC_AT` or `SPYC_PAUSE_AT` naming a point
//! (`spyc_jar::panic_at`, a debug build's seam), every directory the test's.
// Helpers outside `#[test]` fns, where `clippy.toml`'s test allowance stops.
#![allow(clippy::unwrap_used)]

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use portable_pty::{CommandBuilder, PtySize, native_pty_system};

/// The bound on every wait for a state. Only a bound: no wait concludes.
const WAIT: Duration = Duration::from_secs(60);

/// The queries spyc makes of its terminal, and what this one answers.
const ANSWERS: &[(&[u8], &[u8])] = &[
    (b"\x1b[6n", b"\x1b[1;1R"),
    (b"\x1b[5n", b"\x1b[0n"),
    (b"\x1b[16t", b"\x1b[6;16;8t"),
    (b"\x1b[?u", b"\x1b[?0u"),
    (b"\x1b[c", b"\x1b[?62;22c"),
    (b"\x1b[0c", b"\x1b[?62;22c"),
];

/// spyc on a PTY, its home and state in `root`, and `vars` set.
struct Spyc {
    child: Box<dyn portable_pty::Child + Send + Sync>,
    seen: Arc<Mutex<Vec<u8>>>,
    keys: Arc<Mutex<Box<dyn Write + Send>>>,
}

impl Spyc {
    fn start(root: &Path, point: &str) -> Self {
        Self::start_with(root, &[("SPYC_PANIC_AT", point)])
    }

    fn start_with(root: &Path, vars: &[(&str, &str)]) -> Self {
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
        let child = pair.slave.spawn_command(cmd).unwrap();
        drop(pair.slave);
        let keys: Arc<Mutex<Box<dyn Write + Send>>> =
            Arc::new(Mutex::new(pair.master.take_writer().unwrap()));
        let seen = Arc::new(Mutex::new(Vec::new()));
        let mut reader = pair.master.try_clone_reader().unwrap();
        {
            let (seen, keys) = (Arc::clone(&seen), Arc::clone(&keys));
            std::thread::spawn(move || {
                let _master = pair.master;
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
        Self { child, seen, keys }
    }

    fn text(&self) -> String {
        String::from_utf8_lossy(&self.seen.lock().unwrap()).into_owned()
    }

    /// Type `key` until spyc has exited, its screen drawn first.
    fn press_until_it_ends(&mut self, key: &[u8]) {
        let until = Instant::now() + WAIT;
        while !self.text().contains("\x1b[?1049h") {
            assert!(Instant::now() < until, "spyc never drew: {:?}", self.text());
            std::thread::sleep(Duration::from_millis(50));
        }
        while self.child.try_wait().unwrap().is_none() {
            assert!(
                Instant::now() < until,
                "spyc never ended: {:?}",
                self.text()
            );
            let _ = self.keys.lock().unwrap().write_all(key);
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    fn type_keys(&self, keys: &[u8]) {
        let mut w = self.keys.lock().unwrap();
        let _ = w.write_all(keys).and_then(|()| w.flush());
    }

    /// Wait until it has drawn a frame.
    fn wait_drawn(&self) {
        self.wait_shown("\x1b[?2026l");
    }

    /// Wait until it has shown `needle`: what it printed on its way out
    /// reaches the reader a moment after its exit.
    fn wait_shown(&self, needle: &str) {
        let until = Instant::now() + WAIT;
        while !self.text().contains(needle) {
            assert!(
                Instant::now() < until,
                "never shown: {needle}; {:?}",
                self.text()
            );
            std::thread::sleep(Duration::from_millis(50));
        }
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
        .prefix("pp")
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir_in("/tmp")
        .unwrap();
    let root = std::fs::canonicalize(dir.path()).unwrap();
    (dir, root)
}

/// The seam (`SPYC_PANIC_AT`) panics spyc's input reader at `tui.input`,
/// as the first key arrives: spyc ends, saying its input reader panicked (the
/// error `ReaderDeath` gives a panic, and nothing else does).
#[test]
fn the_input_reader_panics_where_it_is_asked() {
    let (_dir, root) = scratch();
    let mut spyc = Spyc::start(&root, "tui.input");
    spyc.press_until_it_ends(b"j");
    spyc.wait_shown("the input reader panicked");
}

/// G8d: a panic in the input reader ends the TUI, and leaves a crash report
/// as any panic that ends the TUI does.
#[test]
fn an_input_reader_panic_leaves_a_crash_report() {
    let (_dir, root) = scratch();
    let mut spyc = Spyc::start(&root, "tui.input");
    spyc.press_until_it_ends(b"j");
    let crash = root.join("state/spyc/crash");
    let reports: Vec<String> = std::fs::read_dir(&crash).map_or_default(|d| {
        d.map(|e| std::fs::read_to_string(e.unwrap().path()).unwrap())
            .collect()
    });
    assert!(
        reports.iter().any(|r| r.contains("a panic at tui.input")),
        "no crash report in {}: {reports:?}; the terminal showed {:?}",
        crash.display(),
        spyc.text()
    );
}
/// The seam's pause (`SPYC_PAUSE_AT`): spyc waits at `app.new` until its FIFO
/// is written to and closed, then goes on.
#[test]
fn spyc_waits_at_a_pause_until_let_go() {
    let (_dir, root) = scratch();
    let fifo = fifo_in(&root);
    let pause = format!("{APP_NEW}:{}", fifo.display());
    let spyc = Spyc::start_with(&root, &[("SPYC_PAUSE_AT", &pause)]);
    // Opening the FIFO to write waits for spyc to stand at the pause.
    let gate = std::fs::OpenOptions::new().write(true).open(&fifo).unwrap();
    // Standing there, it has drawn nothing.
    assert!(!spyc.text().contains("\x1b[?2026l"), "{:?}", spyc.text());
    drop(gate);
    spyc.wait_drawn();
}

/// G8i: keys typed while spyc starts, its terminal already taken (here, while
/// it stands at `app.new`), reach it. `:q` and Enter typed then quit it;
/// were they lost, a `?` typed after its first frame would open the help
/// while it ran on.
#[test]
#[ignore = "red until G8i (#1448), fix/startup-keys-1448"]
fn keys_typed_while_spyc_starts_reach_it() {
    let (_dir, root) = scratch();
    let fifo = fifo_in(&root);
    let pause = format!("{APP_NEW}:{}", fifo.display());
    let mut spyc = Spyc::start_with(&root, &[("SPYC_PAUSE_AT", &pause)]);
    let gate = std::fs::OpenOptions::new().write(true).open(&fifo).unwrap();
    spyc.type_keys(b":q\r");
    drop(gate);
    let until = Instant::now() + WAIT;
    let mut asked_help = false;
    loop {
        if spyc.child.try_wait().unwrap().is_some() {
            return;
        }
        assert!(
            !spyc.text().contains("Key tiers"),
            "keys typed while spyc started were lost: it ran on, and showed the help"
        );
        if !asked_help && spyc.text().matches("\x1b[?2026l").count() > 1 {
            spyc.type_keys(b"?");
            asked_help = true;
        }
        assert!(
            Instant::now() < until,
            "neither quit nor showed the help: {:?}",
            spyc.text()
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// The point `App::new` waits at.
const APP_NEW: &str = "app.new";

/// A FIFO in `root`, to let a pause go.
fn fifo_in(root: &Path) -> PathBuf {
    let fifo = root.join("go");
    assert!(
        std::process::Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .unwrap()
            .success()
    );
    fifo
}
