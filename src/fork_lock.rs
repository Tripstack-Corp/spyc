//! No process forks while a program a test starts is open for writing
//! (#1883, #1891). Linux refuses to `exec` a file any process holds open
//! for writing (`ETXTBSY`), and a process another thread forks while a
//! program is written holds it open too, until that process execs or ends:
//! a test that writes a script and starts it, or spyc's store copying its jar
//! and running the copy, meets the refusal when another test's thread forks
//! in that moment.
//!
//! In tests [`writing`] holds one lock for writing while a program is
//! written ([`copy_program`], [`write_program`]), and [`forking`] holds it
//! for reading while a process is started ([`Fork`]'s methods), at every
//! start spyc makes and every one its tests make, so no fork holds a program
//! open for writing. Outside tests both run what they are given and nothing
//! else. A thread that holds the lock already, a start whose arguments start
//! another (a test's jar checked as it is named) or a write whose text is
//! made by one, goes through without taking it again: std's `RwLock` makes a
//! new reader wait behind a waiting writer, so taking it twice can wait for
//! ever. `test_programs_guard` keeps every test's writes and starts to these.
//!
//! One file for every test crate, as `crate::patience` is: the library
//! reaches it as `crate::fork_lock`, an integration test includes it with
//! `#[path = "../src/fork_lock.rs"] mod fork_lock;`.
#![allow(
    dead_code,
    reason = "each test crate that includes this file uses only part of it"
)]

/// Held for writing while a test's program is open for writing, and for
/// reading while a process is started.
#[cfg(test)]
static PROGRAMS: std::sync::RwLock<()> = std::sync::RwLock::new(());

#[cfg(test)]
thread_local! {
    /// How deep this thread is in [`writing`] and [`forking`].
    static HELD: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

/// Run `f` holding [`PROGRAMS`] as `take` takes it, unless this thread
/// holds it already.
#[cfg(test)]
fn held<G, T>(take: impl FnOnce() -> G, f: impl FnOnce() -> T) -> T {
    struct Depth;
    impl Drop for Depth {
        fn drop(&mut self) {
            HELD.with(|h| h.set(h.get() - 1));
        }
    }
    let guard = (HELD.with(std::cell::Cell::get) == 0).then(take);
    HELD.with(|h| h.set(h.get() + 1));
    let depth = Depth;
    let out = f();
    drop(depth);
    drop(guard);
    out
}

/// Run `write`, which writes a program that is started later: in tests,
/// while no process forks.
#[cfg(test)]
pub fn writing<T>(write: impl FnOnce() -> T) -> T {
    held(
        || {
            PROGRAMS
                .write()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
        },
        write,
    )
}

/// [`writing`] outside tests: `write`, and nothing else.
#[cfg(not(test))]
pub fn writing<T>(write: impl FnOnce() -> T) -> T {
    write()
}

/// Run `start`, which forks: in tests, while no program is open for
/// writing.
#[cfg(test)]
pub fn forking<T>(start: impl FnOnce() -> T) -> T {
    held(
        || {
            PROGRAMS
                .read()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
        },
        start,
    )
}

/// [`forking`] outside tests: `start`, and nothing else.
#[cfg(not(test))]
pub fn forking<T>(start: impl FnOnce() -> T) -> T {
    start()
}

/// Copy the program at `from` to `to`, through [`writing`].
#[cfg(test)]
pub fn copy_program(
    from: impl AsRef<std::path::Path>,
    to: impl AsRef<std::path::Path>,
) -> std::io::Result<u64> {
    writing(|| std::fs::copy(from, to))
}

/// Write `contents` to `path` and make it executable, through [`writing`].
#[cfg(test)]
pub fn write_program(
    path: impl AsRef<std::path::Path>,
    contents: impl AsRef<[u8]>,
) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    writing(|| {
        std::fs::write(&path, contents)?;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))
    })
}

/// std's `spawn`, `status` and `output`, each through [`forking`].
#[cfg(test)]
pub trait Fork {
    fn fork_spawn(&mut self) -> std::io::Result<std::process::Child>;
    fn fork_status(&mut self) -> std::io::Result<std::process::ExitStatus>;
    fn fork_output(&mut self) -> std::io::Result<std::process::Output>;
}

#[cfg(test)]
impl Fork for std::process::Command {
    fn fork_spawn(&mut self) -> std::io::Result<std::process::Child> {
        forking(|| self.spawn())
    }

    /// Only the start holds the lock: std's `status` is a `spawn` and a
    /// wait, with the same streams.
    fn fork_status(&mut self) -> std::io::Result<std::process::ExitStatus> {
        forking(|| self.spawn())?.wait()
    }

    fn fork_output(&mut self) -> std::io::Result<std::process::Output> {
        forking(|| self.output())
    }
}
