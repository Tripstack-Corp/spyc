//! A debug build's pause points, as the jar tests drive them.

use super::*;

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
                .status()
                .expect("mkfifo");
            assert!(made.success(), "mkfifo {name}");
        }
        Self {
            dir,
            names: PathBuf::from(names.join(",")),
        }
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
                    .status()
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
