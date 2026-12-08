//! Where an integration test writes a program it starts, and where it starts
//! a process (#1883).
#![allow(
    dead_code,
    reason = "each test crate that includes this file uses only part of it"
)]

use std::io;
use std::path::Path;
use std::process::{Child, Command, ExitStatus, Output};

/// Run `write`, which writes a program a test starts.
pub fn writing<T>(write: impl FnOnce() -> T) -> T {
    write()
}

/// Run `start`, which forks.
pub fn forking<T>(start: impl FnOnce() -> T) -> T {
    start()
}

/// Copy the program at `from` to `to`, through [`writing`].
pub fn copy_program(from: impl AsRef<Path>, to: impl AsRef<Path>) -> io::Result<u64> {
    writing(|| std::fs::copy(from, to))
}

/// Write `contents` to `path` and make it executable, through [`writing`].
pub fn write_program(path: impl AsRef<Path>, contents: impl AsRef<[u8]>) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    writing(|| {
        std::fs::write(&path, contents)?;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))
    })
}

/// std's `spawn`, `status` and `output`, each through [`forking`].
pub trait Fork {
    fn fork_spawn(&mut self) -> io::Result<Child>;
    fn fork_status(&mut self) -> io::Result<ExitStatus>;
    fn fork_output(&mut self) -> io::Result<Output>;
}

impl Fork for Command {
    fn fork_spawn(&mut self) -> io::Result<Child> {
        forking(|| self.spawn())
    }

    fn fork_status(&mut self) -> io::Result<ExitStatus> {
        forking(|| self.status())
    }

    fn fork_output(&mut self) -> io::Result<Output> {
        forking(|| self.output())
    }
}
