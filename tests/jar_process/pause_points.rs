//! A debug build's pause points, as the jar tests drive them.

use super::*;
use crate::fork_lock::Fork;

/// A debug build's pause points for one jar (`SPYC_JAR_PAUSE`): a FIFO for
/// each, which the jar opens at that point and waits on until the test lets
/// it go.
pub struct Pause {
    pub dir: tempfile::TempDir,
    names: PathBuf,
}

impl Pause {
    pub fn new(names: &[&str]) -> Self {
        let dir = socket_dir();
        for name in names {
            let made = Command::new("mkfifo")
                .arg(dir.path().join(name))
                .fork_status()
                .expect("mkfifo");
            assert!(made.success(), "mkfifo {name}");
        }
        Self {
            dir,
            names: PathBuf::from(names.join(",")),
        }
    }

    /// [`Pause::new`] for `now`, with `later` named too: the jar passes each
    /// of those freely until the test makes its FIFO ([`Pause::make`]). For
    /// a point the jar stops at each time its FIFO is there
    /// (`pause::at_once_ready`).
    pub fn with_later(now: &[&str], later: &[&str]) -> Self {
        let made = Self::new(now);
        let names: Vec<&str> = now.iter().chain(later).copied().collect();
        Self {
            names: PathBuf::from(names.join(",")),
            ..made
        }
    }

    /// Make the FIFO for `name`, one of [`Pause::with_later`]'s `later`.
    pub fn make(&self, name: &str) {
        let made = Command::new("mkfifo")
            .arg(self.dir.path().join(name))
            .fork_status()
            .expect("mkfifo");
        assert!(made.success(), "mkfifo {name}");
    }

    /// What the jar's environment needs to pause.
    pub fn env(&self) -> [(&str, &std::path::Path); 2] {
        [
            ("SPYC_JAR_PAUSE", self.names.as_path()),
            ("SPYC_JAR_PAUSE_DIR", self.dir.path()),
        ]
    }

    /// [`Pause::new`] for points the jar may reach with no descriptor to
    /// spare: each gets an `.at` and a `.go` FIFO, which the jar opens as it
    /// starts.
    pub fn prepared(names: &[&str]) -> Self {
        let dir = socket_dir();
        for name in names {
            for end in ["at", "go"] {
                let made = Command::new("mkfifo")
                    .arg(dir.path().join(format!("{name}.{end}")))
                    .fork_status()
                    .expect("mkfifo");
                assert!(made.success(), "mkfifo {name}.{end}");
            }
        }
        Self {
            dir,
            names: PathBuf::from(names.join(",")),
        }
    }

    /// Wait until the jar is at `name`. It stays there until the returned
    /// end is dropped.
    pub fn reached(&self, name: &str) -> std::fs::File {
        let fifo = self.dir.path().join(name);
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(std::fs::OpenOptions::new().write(true).open(fifo));
        });
        super::received(&rx, &format!("the jar's pause at {name}")).expect("open the pause's FIFO")
    }

    /// Whether the jar is at `name` now, without waiting: if so, the end
    /// [`Pause::reached`] returns, which holds it there until dropped.
    pub fn at_now(&self, name: &str) -> Option<std::fs::File> {
        use std::os::unix::fs::OpenOptionsExt;
        let nonblocking =
            i32::try_from(rustix::fs::OFlags::NONBLOCK.bits()).expect("an open flag fits");
        std::fs::OpenOptions::new()
            .write(true)
            .custom_flags(nonblocking)
            .open(self.dir.path().join(name))
            .ok()
    }

    /// [`Pause::reached`] for a point `jar` may end before it reaches: the
    /// end that holds it there, or `None` once the jar has ended. Each is
    /// seen, never concluded from the time taken.
    pub fn reached_or_ended(&self, name: &str, jar: &mut Jar) -> Option<std::fs::File> {
        let what = format!("the jar's pause at {name}, or its end");
        let mut patience = Patience::new(&what);
        loop {
            if let Some(at) = self.at_now(name) {
                return Some(at);
            }
            if jar.process.try_wait().ok().flatten().is_some() {
                return None;
            }
            patience.tick(String::new);
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// [`Pause::reached`], waiting up to `wait`: for a point the jar reaches
    /// only after work a bound of its own covers, such as an upgrade's first
    /// run.
    pub fn reached_within(&self, name: &str, wait: Duration) -> std::fs::File {
        let fifo = self.dir.path().join(name);
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(std::fs::OpenOptions::new().write(true).open(fifo));
        });
        rx.recv_timeout(wait)
            .unwrap_or_else(|_| panic!("the jar never reached its pause at {name}"))
            .expect("open the pause's FIFO")
    }
}
