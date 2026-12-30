//! The real spyc on a PTY, in a folder and with a home of its own, for the integration
//! tests that type at it and read its screen. `agy` on its `PATH` is a stand-in that notes
//! what it is sent.

use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use portable_pty::PtySize;

use crate::fork_lock::{openpty_unforked, pty_command, spawn_on, write_program};
use crate::{patience, screen, test_jars};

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

/// spyc in `h/p`, a folder with `notes.txt`, with every folder of its own.
pub struct Spyc {
    _dir: tempfile::TempDir,
    pub home: PathBuf,
    child: Box<dyn portable_pty::Child + Send + Sync>,
    keys: Arc<Mutex<Box<dyn Write + Send>>>,
    seen: Arc<Mutex<Vec<u8>>>,
}

impl Spyc {
    /// Started, and its list drawn.
    pub fn started() -> Self {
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
        std::fs::write(home.join(".spycrc.toml"), "").unwrap();
        // It notes each start, then each byte it is sent, which it echoes.
        write_program(
            root.join("bin/agy"),
            "#!/bin/sh\necho $$ >> \"$HOME/starts\"\nstty raw -echo\n\
             printf 'stand-in agy\\r\\n'\nexec tee -a \"$HOME/got\"\n",
        )
        .unwrap();
        let pair = openpty_unforked(PtySize {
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
        spyc
    }

    pub fn types(&self, keys: &str) {
        let mut w = self.keys.lock().unwrap();
        w.write_all(keys.as_bytes()).unwrap();
        w.flush().unwrap();
    }

    pub fn screen(&self) -> String {
        let seen = self.seen.lock().unwrap();
        screen::shown(
            &String::from_utf8_lossy(&seen),
            (SIZE.0.into(), SIZE.1.into()),
        )
    }

    pub fn until(&self, what: &str, holds: impl Fn(&Self) -> bool) {
        let mut patience = patience::Patience::new(what.to_string());
        while !holds(self) {
            patience.tick(|| format!("got {:?}; it shows\n{}", self.file("got"), self.screen()));
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    pub fn until_shown(&self, text: &str) {
        self.until(&format!("{text:?} on the screen"), |s| {
            s.screen().contains(text)
        });
    }

    /// A file of the stand-in's or of agy's configuration, "" with none.
    pub fn file(&self, name: &str) -> String {
        std::fs::read_to_string(self.home.join(name)).unwrap_or_default()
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
