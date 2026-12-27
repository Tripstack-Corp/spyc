#![cfg(unix)]
//! #2726: connecting an agent, in the real spyc on a PTY, with a script
//! standing in for agy. The user may be writing to the agent all the while:
//! only the answer to the question is spyc's, and nothing restarts the agent
//! but `^a R`.
// Helpers outside `#[test]` fns, where `.config/clippy.toml`'s test allowance stops.
#![allow(clippy::unwrap_used)]

use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use portable_pty::{PtySize, native_pty_system};

#[path = "../src/fork_lock.rs"]
mod fork_lock;
#[path = "../src/patience.rs"]
mod patience;
#[path = "../src/running.rs"]
mod running;
#[path = "common/screen.rs"]
mod screen;
#[path = "../src/test_jars.rs"]
mod test_jars;
use fork_lock::{pty_command, spawn_on, write_program};

const SIZE: (u16, u16) = (40, 120);

/// spyc's questions of its terminal, and the answers of one with the kitty
/// keyboard protocol.
const ANSWERS: &[(&[u8], &[u8])] = &[
    (b"\x1b[6n", b"\x1b[1;1R"),
    (b"\x1b[5n", b"\x1b[0n"),
    (b"\x1b[16t", b"\x1b[6;16;8t"),
    (b"\x1b[?u", b"\x1b[?0u"),
    (b"\x1b[c", b"\x1b[?62;22c"),
];

/// `y` sent as a repeat and as let go, by a terminal asked to report them.
const Y_REPEATS: &str = "\x1b[121;1:2u";
const Y_LET_GO: &str = "\x1b[121;1:3u";

struct Spyc {
    _dir: tempfile::TempDir,
    home: PathBuf,
    child: Box<dyn portable_pty::Child + Send + Sync>,
    keys: Arc<Mutex<Box<dyn Write + Send>>>,
    seen: Arc<Mutex<Vec<u8>>>,
}

impl Spyc {
    /// spyc, and in it agy's stand-in in a tab, the question up over it.
    fn asking() -> Self {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::Builder::new()
            .prefix("ca")
            .permissions(std::fs::Permissions::from_mode(0o700))
            .tempdir_in("/tmp")
            .unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        let home = root.join("h");
        for d in ["h/p", "bin"] {
            std::fs::create_dir_all(root.join(d)).unwrap();
        }
        std::fs::write(home.join("p/notes.txt"), "notes\n").unwrap();
        std::fs::write(home.join(".spycrc.toml"), "[pane]\njars = false\n").unwrap();
        // It notes each start, then each byte it is sent, which it echoes.
        write_program(
            root.join("bin/agy"),
            "#!/bin/sh\necho $$ >> \"$HOME/starts\"\nstty raw -echo\n\
             printf 'stand-in agy\\r\\n'\nexec tee -a \"$HOME/got\"\n",
        )
        .unwrap();
        let pair = native_pty_system()
            .openpty(PtySize {
                rows: SIZE.0,
                cols: SIZE.1,
                pixel_width: 0,
                pixel_height: 0,
            })
            .unwrap();
        let mut cmd = pty_command(env!("CARGO_BIN_EXE_spyc"));
        cmd.env_clear();
        cmd.env(test_jars::LIFELINE, test_jars::lifeline());
        for (k, d) in [
            ("HOME", "h"),
            ("XDG_STATE_HOME", "s"),
            ("XDG_CONFIG_HOME", "c"),
            ("XDG_RUNTIME_DIR", "r"),
            ("TMPDIR", "t"),
        ] {
            std::fs::create_dir_all(root.join(d)).unwrap();
            cmd.env(k, root.join(d));
        }
        cmd.env("PATH", format!("{}/bin:/usr/bin:/bin", root.display()));
        cmd.env("SHELL", "/bin/sh");
        cmd.env("TERM", "xterm-256color");
        cmd.env("LANG", "en_CA.UTF-8");
        cmd.env("SPYC_PANE_CMD", "agy");
        if let Some(profile) = std::env::var_os("LLVM_PROFILE_FILE") {
            cmd.env("LLVM_PROFILE_FILE", profile);
        }
        cmd.cwd(home.join("p"));
        let child = spawn_on(&*pair.slave, cmd).unwrap();
        drop(pair.slave);
        let keys = Arc::new(Mutex::new(pair.master.take_writer().unwrap()));
        let seen = Arc::new(Mutex::new(Vec::new()));
        let mut reader = pair.master.try_clone_reader().unwrap();
        let (answers, screen) = (Arc::clone(&keys), Arc::clone(&seen));
        std::thread::spawn(move || {
            let _master = pair.master;
            let mut buf = [0u8; 8192];
            while let Ok(n) = reader.read(&mut buf) {
                if n == 0 {
                    break;
                }
                for (asked, answer) in ANSWERS {
                    for _ in buf[..n].windows(asked.len()).filter(|w| w == asked) {
                        let _ = answers.lock().unwrap().write_all(answer);
                    }
                }
                screen.lock().unwrap().extend_from_slice(&buf[..n]);
            }
        });
        let spyc = Self {
            _dir: dir,
            home,
            child,
            keys,
            seen,
        };
        spyc.until_shown("notes.txt");
        spyc.types("\x01c");
        spyc.until_shown("pane command: agy");
        spyc.types("\r");
        spyc.until_shown("stand-in agy");
        spyc.until_shown("live status on its tab");
        spyc
    }

    fn types(&self, keys: &str) {
        let mut w = self.keys.lock().unwrap();
        w.write_all(keys.as_bytes()).unwrap();
        w.flush().unwrap();
    }

    fn screen(&self) -> String {
        let seen = self.seen.lock().unwrap();
        screen::shown(
            &String::from_utf8_lossy(&seen),
            (SIZE.0.into(), SIZE.1.into()),
        )
    }

    fn until(&self, what: &str, holds: impl Fn(&Self) -> bool) {
        let mut patience = patience::Patience::new(what.to_string());
        while !holds(self) {
            patience.tick(|| format!("got {:?}; it shows\n{}", self.file("got"), self.screen()));
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn until_shown(&self, text: &str) {
        self.until(&format!("{text:?} on the screen"), |s| {
            s.screen().contains(text)
        });
    }

    /// A file of the stand-in's or of agy's configuration, "" with none.
    fn file(&self, name: &str) -> String {
        std::fs::read_to_string(self.home.join(name)).unwrap_or_default()
    }

    fn starts(&self) -> usize {
        self.file("starts").lines().count()
    }

    fn connected(&self) -> bool {
        self.file(".gemini/config/hooks.json")
            .contains("--report-status")
    }
}

impl Drop for Spyc {
    /// Ends spyc. Each stand-in is then on a terminal that has closed, which
    /// ends it too.
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// The answer held down reaches nothing. Then a line says what restarts the
/// agent, a message full of `y`s and `n`s goes whole to the agent under it, and
/// `^a R` does restart it.
#[test]
fn a_message_typed_once_an_agent_is_connected_restarts_nothing() {
    let spyc = Spyc::asking();
    spyc.types("y");
    spyc.types(&Y_REPEATS.repeat(5));
    spyc.until_shown("once restarted: `^a R` in its tab");
    spyc.types(&Y_REPEATS.repeat(5));
    spyc.types(Y_LET_GO);
    let message = "why do my tests say no? yes, try any way you can";
    for c in message.chars() {
        spyc.types(&c.to_string());
    }
    spyc.until("the whole message at the agent", |s| {
        s.file("got").ends_with("you can")
    });
    assert_eq!(spyc.file("got"), message);
    assert!(spyc.connected());
    assert_eq!(spyc.starts(), 1, "restarted by a letter");
    spyc.types("\x01R");
    spyc.until_shown("[y/N]");
    spyc.types("y");
    spyc.until("the agent to start again", |s| s.starts() == 2);
}

/// A paste at the question goes whole to the agent, though it begins with a
/// `y`, and connects nothing.
#[test]
fn a_paste_at_the_question_reaches_the_agent() {
    let spyc = Spyc::asking();
    spyc.types("\x1b[200~yes, my paste\x1b[201~");
    spyc.until("the paste at the agent", |s| {
        s.file("got").ends_with("paste")
    });
    assert_eq!(spyc.file("got"), "yes, my paste");
    spyc.until_shown("agy not set up");
    assert!(!spyc.connected());
    assert_eq!(spyc.starts(), 1);
}
