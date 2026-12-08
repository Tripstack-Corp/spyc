//! Where an integration test writes a program it starts, and where it starts
//! a process: never at once (#1883).
//!
//! Linux refuses to `exec` a file any process holds open for writing
//! (`ETXTBSY`). A test writing a program holds it open while it writes, and a
//! process another thread forks meanwhile holds a copy of that descriptor
//! until it closes it or execs. portable-pty's start closes every descriptor
//! above 2 before its `exec`, std's error pipe with them, so a start that
//! meets `ETXTBSY` there reads as a start whose program has already died,
//! and the test waits for a program that never ran.
//!
//! So a test writes a program only in [`writing`] ([`copy_program`],
//! [`write_program`]), which holds [`PROGRAMS`] for writing, and starts a
//! process only in [`forking`] ([`Fork`]'s methods), which holds it for
//! reading: no process forks while a program is open for writing, so no
//! child holds one. `fork_status` and `fork_output` hold it until the child
//! ends, as std's wait; a writer waits for them. Neither nests: std's
//! `RwLock` makes a new reader wait behind a waiting writer, so a fork inside
//! a fork can wait for ever. `test_programs_guard` keeps every write and
//! start in `tests/` to these.
#![allow(
    dead_code,
    reason = "each test crate that includes this file uses only part of it"
)]

use std::io;
use std::path::Path;
use std::process::{Child, Command, ExitStatus, Output};
use std::sync::{PoisonError, RwLock};

/// Held for writing while a program is open for writing, and for reading
/// while a process forks.
static PROGRAMS: RwLock<()> = RwLock::new(());

/// Run `write`, which writes a program a test starts, while no process forks.
pub fn writing<T>(write: impl FnOnce() -> T) -> T {
    let _held = PROGRAMS.write().unwrap_or_else(PoisonError::into_inner);
    write()
}

/// Run `start`, which forks, while no program is open for writing.
pub fn forking<T>(start: impl FnOnce() -> T) -> T {
    let _held = PROGRAMS.read().unwrap_or_else(PoisonError::into_inner);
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
