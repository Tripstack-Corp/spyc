#![cfg(unix)]
//! What a panic leaves behind where nothing but a bug could make one, and
//! what spyc does with keys typed while it starts: each test runs spyc on a
//! PTY of its own with `SPYC_PANIC_AT` naming a point to panic at
//! (`spyc_jar::panic_at`, a debug build's seam) or `SPYC_PAUSE` one to wait at
//! (spyc's pause points, the jar's mechanism), every directory the test's.
//! And what spyc does with keys while a file it looks at doesn't answer.
// Helpers outside `#[test]` fns, where `.config/clippy.toml`'s test allowance stops.
#![allow(clippy::unwrap_used)]

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use portable_pty::{PtySize, native_pty_system};

#[path = "../src/patience.rs"]
mod patience;
#[path = "../src/running.rs"]
mod running;
#[path = "../src/test_jars.rs"]
mod test_jars;

#[path = "../src/fork_lock.rs"]
mod fork_lock;
use fork_lock::{Fork, pty_command, spawn_on};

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
        Self::start_in(root, root, vars)
    }

    /// [`Self::start_with`], in the directory `cwd`.
    fn start_in(cwd: &Path, root: &Path, vars: &[(&str, &str)]) -> Self {
        let pair = native_pty_system()
            .openpty(PtySize {
                rows: 30,
                cols: 120,
                pixel_width: 0,
                pixel_height: 0,
            })
            .unwrap();
        let mut cmd = pty_command(env!("CARGO_BIN_EXE_spyc"));
        cmd.cwd(cwd);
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
        patience::until_seen(
            "spyc to draw",
            Duration::from_millis(50),
            || self.text().contains("\x1b[?1049h"),
            || format!("{:?}", self.text()),
        );
        let mut waiting = patience::Patience::new("spyc to end");
        while self.child.try_wait().unwrap().is_none() {
            waiting.tick(|| format!("{:?}", self.text()));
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
        patience::until_seen(
            &format!("spyc to show {needle:?}"),
            Duration::from_millis(50),
            || self.text().contains(needle),
            || format!("{:?}", self.text()),
        );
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
/// as the first F12 arrives: spyc ends, saying its input reader panicked (the
/// error `ReaderDeath` gives a panic, and nothing else does).
#[test]
fn the_input_reader_panics_where_it_is_asked() {
    let (_dir, root) = scratch();
    let mut spyc = Spyc::start(&root, "tui.input");
    spyc.press_until_it_ends(F12);
    spyc.wait_shown("the input reader panicked");
}

/// #1448: a panic in the input reader ends the TUI, and leaves a crash report
/// as any panic that ends the TUI does.
#[test]
fn an_input_reader_panic_leaves_a_crash_report() {
    let (_dir, root) = scratch();
    let mut spyc = Spyc::start(&root, "tui.input");
    spyc.press_until_it_ends(F12);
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
/// spyc's pause point `app.new`, asked for as every pause point of spyc's
/// is (`SPYC_PAUSE`, `SPYC_PAUSE_DIR`): spyc waits there until its FIFO is
/// opened and closed, then goes on.
#[test]
fn spyc_waits_at_a_pause_until_let_go() {
    let (_dir, root) = scratch();
    let (fifo, dir) = pause_at(&root, APP_NEW);
    let spyc = Spyc::start_with(&root, &[("SPYC_PAUSE", APP_NEW), ("SPYC_PAUSE_DIR", &dir)]);
    let gate = standing_at_pause(&spyc, &fifo);
    // Standing there, it has drawn nothing.
    assert!(!spyc.text().contains("\x1b[?2026l"), "{:?}", spyc.text());
    drop(gate);
    spyc.wait_drawn();
}

/// #1448: keys typed while spyc starts, its terminal already taken (here,
/// while it stands at `app.new`), reach it. `:q` and Enter typed then quit
/// it; were they lost, a `?` typed after its first frame would open the help
/// while it ran on.
#[test]
fn keys_typed_while_spyc_starts_reach_it() {
    let (_dir, root) = scratch();
    let (fifo, dir) = pause_at(&root, APP_NEW);
    let mut spyc = Spyc::start_with(&root, &[("SPYC_PAUSE", APP_NEW), ("SPYC_PAUSE_DIR", &dir)]);
    let gate = standing_at_pause(&spyc, &fifo);
    spyc.type_keys(b":q\r");
    drop(gate);
    let mut waiting = patience::Patience::new("spyc to quit or show the help");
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
        waiting.tick(|| format!("{:?}", spyc.text()));
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// #60: spyc starts in a folder whose disk doesn't answer. It draws, says that
/// the folder is opening, and once `Esc` has given it up takes a key and quits.
#[test]
fn a_dead_folder_to_start_in_leaves_no_blank_screen() {
    let (_dir, root) = scratch();
    let (fifo, dir) = pause_at(&root, FOLDER);
    let vars = [("SPYC_PAUSE", FOLDER), ("SPYC_PAUSE_DIR", dir.as_str())];
    let mut spyc = Spyc::start_with(&root, &vars);
    let gate = stands_at(&spyc, &fifo, FOLDER);
    spyc.wait_shown("Esc gives up");
    spyc.type_keys(b"\x1b");
    spyc.wait_shown("gave up opening");
    takes_a_key_and_quits(&mut spyc);
    drop(gate);
}

/// #2558: the user's own excludes file may be on a slow mount, or on one that
/// has gone. While a look at it is held, spyc still takes a key and a quit.
#[test]
fn a_held_look_at_the_excludes_file_holds_up_no_key_and_no_quit() {
    let (_dir, root) = scratch();
    let repo = root.join("repo");
    std::fs::create_dir(&repo).unwrap();
    let excludes = root.join("own-excludes");
    std::fs::write(&excludes, "# nothing\n").unwrap();
    std::fs::write(repo.join("a.txt"), "one\n").unwrap();
    git(&repo, &["init", "-q"]);
    let named = excludes.to_str().unwrap();
    git(&repo, &["config", "core.excludesFile", named]);
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-qm", "c"]);

    let dir = root.join("pauses").display().to_string();
    let vars = [("SPYC_PAUSE", EXCLUDES), ("SPYC_PAUSE_DIR", dir.as_str())];
    let mut spyc = Spyc::start_in(&repo, &root, &vars);
    spyc.wait_drawn();
    let gate = held_from_now_on(&spyc, &root, EXCLUDES);
    takes_a_key_and_quits(&mut spyc);
    drop(gate);
}

/// A repository on a disk that stops answering: while spyc's look at its
/// files is held, it still takes a key and a quit.
#[test]
fn a_held_look_at_the_repository_holds_up_no_key_and_no_quit() {
    let (_dir, root) = scratch();
    let repo = root.join("repo");
    std::fs::create_dir(&repo).unwrap();
    std::fs::write(repo.join("a.txt"), "one\n").unwrap();
    git(&repo, &["init", "-q"]);
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-qm", "c"]);

    let dir = root.join("pauses").display().to_string();
    let vars = [("SPYC_PAUSE", LOOK), ("SPYC_PAUSE_DIR", dir.as_str())];
    let mut spyc = Spyc::start_in(&repo, &root, &vars);
    spyc.wait_drawn();
    let gate = held_from_now_on(&spyc, &root, LOOK);
    takes_a_key_and_quits(&mut spyc);
    drop(gate);
}

/// A folder on a disk that stops answering once it has been listed: while the
/// process's own move there is held, spyc still takes a key and a quit.
#[test]
fn a_held_move_of_the_process_cwd_holds_up_no_key_and_no_quit() {
    let (_dir, root) = scratch();
    let folder = root.join("folder");
    std::fs::create_dir_all(folder.join("sub")).unwrap();

    let dir = root.join("pauses").display().to_string();
    let vars = [("SPYC_PAUSE", MOVE), ("SPYC_PAUSE_DIR", dir.as_str())];
    let mut spyc = Spyc::start_in(&folder, &root, &vars);
    spyc.wait_drawn();
    let (fifo, _) = pause_at(&root, MOVE);
    spyc.type_keys(b"\r");
    let gate = stands_at(&spyc, &fifo, MOVE);
    takes_a_key_and_quits(&mut spyc);
    drop(gate);
}

/// The FIFO of the point `name` made now, so what passed it before the first
/// frame passed freely, and its write end once spyc stands there.
fn held_from_now_on(spyc: &Spyc, root: &Path, name: &str) -> spyc_jar::pause::Gate {
    let (fifo, _) = pause_at(root, name);
    stands_at(spyc, &fifo, name)
}

/// The write end of `fifo`, the point `name`'s, once spyc stands there.
fn stands_at(spyc: &Spyc, fifo: &Path, name: &str) -> spyc_jar::pause::Gate {
    let mut waiting = patience::Patience::new("spyc to stand at the point");
    loop {
        match spyc_jar::pause::Gate::open_now(fifo) {
            Ok(gate) => return gate,
            Err(e) => assert_eq!(e.raw_os_error(), Some(libc::ENXIO), "{e}"),
        }
        waiting.tick(|| format!("{name}: {:?}", spyc.text()));
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// #2614: files change in a repository whose `core.excludesFile` no read
/// comes back from, as on a mount that has gone. spyc still shows them, takes
/// a key and quits.
#[test]
fn a_change_beside_an_excludes_file_that_never_answers_holds_up_nothing() {
    let (_dir, root) = scratch();
    let repo = root.join("repo");
    std::fs::create_dir_all(repo.join("sub/below")).unwrap();
    std::fs::write(repo.join("a.txt"), "one\n").unwrap();
    git(&repo, &["init", "-q"]);
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-qm", "c"]);
    // A FIFO nobody writes to: opening it to read waits for ever.
    let (never, _) = pause_at(&root, "own-excludes");
    let never = never.to_str().unwrap();
    git(&repo, &["config", "core.excludesFile", never]);

    let mut spyc = Spyc::start_in(&repo, &root, &[]);
    spyc.wait_drawn();
    let mut waiting = patience::Patience::new("spyc to show a file made");
    while !spyc.text().contains("made.txt") {
        waiting.tick(|| format!("{:?}", spyc.text()));
        // Each time round, as spyc may not watch the directory yet. The one
        // below first, so spyc has heard of it once it shows the other.
        std::fs::write(repo.join("sub/below/deep.txt"), "x\n").unwrap();
        std::fs::write(repo.join("made.txt"), "x\n").unwrap();
        std::thread::sleep(Duration::from_millis(100));
    }
    takes_a_key_and_quits(&mut spyc);
}

/// Type `?`, wait for the help it opens, then leave with `:q`.
fn takes_a_key_and_quits(spyc: &mut Spyc) {
    spyc.type_keys(b"?");
    spyc.wait_shown("Key tiers");
    spyc.type_keys(b"q:q\r");
    let mut waiting = patience::Patience::new("spyc to quit");
    while spyc.child.try_wait().unwrap().is_none() {
        waiting.tick(|| format!("{:?}", spyc.text()));
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Run `git` in `dir`, with no configuration but the repository's.
fn git(dir: &Path, args: &[&str]) {
    let done = std::process::Command::new(crate::fork_lock::tool("git"))
        .args(["-c", "user.name=t", "-c", "user.email=t@t"])
        .args(args)
        .current_dir(dir)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .fork_status()
        .unwrap();
    assert!(done.success(), "git {args:?}");
}

/// The point a look at the user's own excludes file waits at.
const EXCLUDES: &str = "git.excludes";

/// The point the first folder to be listed waits at.
const FOLDER: &str = "folder.list";

/// The point a look at a repository's own files waits at.
const LOOK: &str = "git.look";

/// The point the process's move to the focused column's folder waits at.
const MOVE: &str = "process.cwd";

/// The point `App::new` waits at.
const APP_NEW: &str = "app.new";

/// F12, the key `tui.input` panics the input reader at.
const F12: &[u8] = b"\x1b[24~";

/// The FIFO of the pause point `name`, made in a directory of `root`'s,
/// and that directory, for `SPYC_PAUSE_DIR`.
fn pause_at(root: &Path, name: &str) -> (PathBuf, String) {
    let dir = root.join("pauses");
    std::fs::create_dir_all(&dir).unwrap();
    let fifo = dir.join(name);
    assert!(
        std::process::Command::new(crate::fork_lock::tool("mkfifo"))
            .arg(&fifo)
            .fork_status()
            .unwrap()
            .success()
    );
    (fifo, dir.display().to_string())
}

/// The FIFO's write end, once spyc stands at its pause: a write end opened
/// without waiting opens only while spyc has the FIFO open to read. spyc
/// drawing a frame first went past the point without stopping.
fn standing_at_pause(spyc: &Spyc, fifo: &Path) -> spyc_jar::pause::Gate {
    let mut waiting = patience::Patience::new("spyc to stand at app.new");
    loop {
        match spyc_jar::pause::Gate::open_now(fifo) {
            Ok(gate) => return gate,
            Err(e) => assert_eq!(e.raw_os_error(), Some(libc::ENXIO), "{e}"),
        }
        assert!(
            !spyc.text().contains("\x1b[?2026l"),
            "spyc went past app.new without stopping there: {:?}",
            spyc.text()
        );
        waiting.tick(|| format!("{:?}", spyc.text()));
        std::thread::sleep(Duration::from_millis(20));
    }
}
