//! No process forks while a program a test starts is open for writing
//! (#1883, #1891). Linux refuses to `exec` a file any process holds open
//! for writing (`ETXTBSY`), and a process another thread forks while a
//! program is written holds it open too, until that process execs or ends:
//! a test that writes a script and starts it, or spyc's store copying its jar
//! and running the copy, meets the refusal when another test's thread forks
//! in that moment.
//!
//! In tests one lock is held for writing while a program is written, and for
//! reading while a process is started, at every start spyc makes and every
//! one its tests make, so no fork holds a program open for writing. The lock
//! itself is `spyc_jar::fork_gate`, one for a test's process: an integration
//! test calls the library in its own process, and spyc's `ssh` started there
//! forks as a test's program does. Outside a test's process nothing is held.
//!
//! A start may return, and the lock be let go, a moment before its child has
//! let go of its copies of this process's descriptors:
//!
//! - glibc's `posix_spawn`, which std starts with, returns when the child's
//!   `exec` lets go of this process's memory, and Linux closes the child's
//!   descriptors after that: under load 2 to 5 closes in 1,000 found a copy
//!   left, one for 72 ms;
//! - where std forks, for a `pre_exec`, and in musl's `posix_spawn`, the
//!   start returns as a pipe of its own closes in the child, which closes its
//!   descriptors in turn: one with a higher number may go after it;
//! - macOS's `posix_spawnp` leaves a process for a moment for each directory
//!   it finds no program in, so an integration test names a program by its
//!   full path, found with [`tool`] (#2561).
//!
//! Such a copy never holds what is opened later: a child gets its copies as
//! it is forked, inside the start. So a program written under the lock, and a
//! pipe, a connection or a terminal made under it, is in no child whose start
//! has returned. What the copy can hold is an end that was open before, so the
//! lock can't say that an end just closed is gone. [`close_unforked`] asks the
//! other end, and [`hang_up`] ends a connection for every copy at once. An end
//! whose close is waited for, as by a read to its end, needs neither: the
//! child lets go as it runs its program.
//!
//! On macOS a start in a test takes the lock for writing too, so no two
//! overlap: std makes a start's pipes and marks them close-on-exec a moment
//! later, and a program started in between holds them for its life. A test's
//! jar could hold the pipe on which std waits for another start's `exec`, and that
//! start, and every test behind it, would wait until the jar ended. spyc itself
//! holds nothing there: a jar, a tab's program, the editor and `$` keep no
//! descriptor they weren't handed (`spyc_jar::spawn`, `pty_host::native`,
//! `pty_host::own_fds`). A clipboard command that stays running can.
//!
//! The write side also covers a test's accept of a connection, so no process
//! started meanwhile keeps the new end open ([`accept_unforked`], #2187), and
//! its opening of a terminal ([`openpty_unforked`]).
//!
//! Nothing but the write or the start runs while the lock is held, so no
//! lock order can invert: a holder waits on nothing in this process. A test
//! hands its path, bytes or built command to [`write_file`],
//! [`append_file`], [`write_program`], [`copy_program`], [`close_unforked`],
//! [`hang_up`], [`drop_unforked`], [`pipe_unforked`], [`accept_unforked`],
//! [`openpty_unforked`], [`spawn_on`], [`spawn_as_a_jar`] or a [`Fork`]
//! method, each argument made before the lock is taken; never a closure.
//! [`writing`] and [`forking`] take one for spyc's own code alone, a closure
//! that does the write or the start and nothing more (#1891: a closure that
//! named this build's jar took another lock, held by a thread waiting to
//! fork). A thread that takes the lock while it holds it panics:
//! std's `RwLock` makes a new reader wait behind a waiting writer, so it
//! would wait for ever. `test_programs_guard` keeps every write and start to
//! these.
//!
//! One file for every test crate, as `crate::patience` is: the library
//! reaches it as `crate::fork_lock`, an integration test includes it with
//! `#[path = "../src/fork_lock.rs"] mod fork_lock;`.
#![allow(
    dead_code,
    reason = "each test crate that includes this file uses only part of it"
)]

// By its path, as a test crate that includes this file by one looks beside it.
#[cfg(test)]
#[path = "no_agents.rs"]
pub mod no_agents;

#[cfg(test)]
use std::io;
#[cfg(test)]
use std::path::Path;

/// Run `write`, which writes a program that is started later and does
/// nothing else: in tests, while no process forks. spyc's own code only.
#[cfg(test)]
pub fn writing<T>(write: impl FnOnce() -> T) -> T {
    spyc_jar::fork_gate::writing(write)
}

/// [`writing`] outside this crate's tests: under the same lock in an
/// integration test's process, else `write` and nothing else.
#[cfg(not(test))]
pub fn writing<T>(write: impl FnOnce() -> T) -> T {
    spyc_jar::fork_gate::writing_in_spyc(write)
}

/// Run `start`, which starts a process and does nothing else: in tests,
/// while no program is open for writing, and on macOS while no other process
/// is started. spyc's own code only.
#[cfg(test)]
pub fn forking<T>(start: impl FnOnce() -> T) -> T {
    no_agents::in_place();
    spyc_jar::fork_gate::forking(start)
}

/// [`forking`] outside this crate's tests: under the same lock in an
/// integration test's process, else `start` and nothing else.
#[cfg(not(test))]
pub fn forking<T>(start: impl FnOnce() -> T) -> T {
    spyc_jar::fork_gate::forking_in_spyc(start)
}

/// Write `contents` to `path`, a program or a file a program is made from,
/// while no process forks.
#[cfg(test)]
pub fn write_file(path: impl AsRef<Path>, contents: impl AsRef<[u8]>) -> io::Result<()> {
    writing(|| std::fs::write(path, contents))
}

/// Add `contents` to the end of `path`, a program, while no process forks.
#[cfg(test)]
pub fn append_file(path: impl AsRef<Path>, contents: impl AsRef<[u8]>) -> io::Result<()> {
    use std::io::Write;
    writing(|| {
        std::fs::OpenOptions::new()
            .append(true)
            .open(path)?
            .write_all(contents.as_ref())
    })
}

/// Copy the program at `from` to `to`, while no process forks.
#[cfg(test)]
pub fn copy_program(from: impl AsRef<Path>, to: impl AsRef<Path>) -> io::Result<u64> {
    writing(|| std::fs::copy(from, to))
}

/// Write `contents` to `path` and make it executable, while no process
/// forks.
#[cfg(test)]
pub fn write_program(path: impl AsRef<Path>, contents: impl AsRef<[u8]>) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    writing(|| {
        std::fs::write(&path, contents)?;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))
    })
}

/// The full path of the program `name`, for a test to start: the first on
/// `PATH`. Started by its bare name on macOS, std's `posix_spawnp` makes a
/// process for each directory it tries. One that finds nothing there ends a
/// moment after the start has returned, the lock let go, and until then keeps
/// a copy of every descriptor (#2561). A name `PATH` doesn't have is given
/// back as it is, for the start to refuse.
#[cfg(test)]
pub fn tool(name: &str) -> std::path::PathBuf {
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path)
        .map(|dir| dir.join(name))
        .find(|at| at.is_file())
        .unwrap_or_else(|| name.into())
}

/// Return once every start under way has returned.
#[cfg(test)]
pub fn starts_over() {
    writing(|| ());
}

/// Drop `held` while no process is started. A child whose start has just
/// returned may keep a copy of a descriptor in it a moment longer:
/// [`close_unforked`] and [`hang_up`] are for one that must be gone.
#[cfg(test)]
pub fn drop_unforked<T>(held: T) {
    writing(|| drop(held));
}

/// Close `held`, an end of a pipe or of a socketpair, and return once no
/// process has it open. `other`, its other end or a copy of that, says so: it
/// hangs up when the last copy of `held` is closed. For a connection whose
/// other end the test hasn't got, [`hang_up`].
#[cfg(test)]
pub fn close_unforked<T>(held: T, other: impl std::os::fd::AsFd) {
    drop_unforked(held);
    spyc_jar::patience::until(
        "every copy of an end a test closed to be closed",
        std::time::Duration::from_micros(200),
        || hung_up(other.as_fd()),
    );
}

/// Whether no process has the other end of `end` open.
#[cfg(test)]
fn hung_up(end: std::os::fd::BorrowedFd<'_>) -> bool {
    use rustix::event::{PollFd, PollFlags, Timespec, poll};
    // macOS says nothing of a hang-up unless asked for more than that.
    let mut ends = [PollFd::from_borrowed_fd(
        end,
        PollFlags::IN | PollFlags::OUT,
    )];
    let now = Timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    match poll(&mut ends, Some(&now)) {
        Ok(_) => ends[0]
            .revents()
            .intersects(PollFlags::HUP | PollFlags::ERR),
        Err(rustix::io::Errno::INTR) => false,
        Err(e) => panic!("poll the other end of what a test closed: {e}"),
    }
}

/// Close `conn`, whose other end the test hasn't got, so that its peer meets
/// the end at once, whoever still has a copy: a shutdown is the connection's
/// own, and every copy shares it. On Linux the peer's reads end and its writes
/// fail. On macOS only its reads end here: a shutdown of the reading half there
/// has every later write taken without a word (#2187), so a write fails once
/// the last copy is closed, which a child std forked can put off a moment.
#[cfg(test)]
pub fn hang_up(conn: std::os::unix::net::UnixStream) {
    let ways = if cfg!(target_os = "macos") {
        std::net::Shutdown::Write
    } else {
        std::net::Shutdown::Both
    };
    // Refused only where the peer has gone: the end it is for is there.
    let _ = conn.shutdown(ways);
    drop_unforked(conn);
}

/// A socketpair, made while no process forks: macOS has no `SOCK_CLOEXEC`, so
/// a process forked as it is made would keep both ends open.
#[cfg(test)]
pub fn pair_unforked() -> io::Result<(
    std::os::unix::net::UnixStream,
    std::os::unix::net::UnixStream,
)> {
    writing(std::os::unix::net::UnixStream::pair)
}

/// A pipe made while no process is started: macOS makes its ends close-on-exec
/// a moment after it makes them, and a program started in that moment keeps
/// them.
#[cfg(test)]
pub fn pipe_unforked() -> io::Result<(io::PipeReader, io::PipeWriter)> {
    writing(io::pipe)
}

/// A terminal of `size` for a test's program, opened while no process is
/// started: portable-pty makes its ends close-on-exec a moment after it opens
/// them, and a program started in that moment keeps the terminal open for its
/// life, so whoever reads the terminal never reaches its end.
#[cfg(test)]
pub fn openpty_unforked(size: portable_pty::PtySize) -> anyhow::Result<portable_pty::PtyPair> {
    let system = portable_pty::native_pty_system();
    writing(|| system.openpty(size))
}

/// The next connection to `listener`, accepted while no process is started.
/// macOS has no `accept4`: std's `accept` makes the new end close-on-exec a
/// moment after the accept, and a process another thread starts in that
/// moment keeps the end open for as long as it lives, so the connection
/// never closes at every end (#2187). The wait for a connection takes no
/// lock; only an accept that doesn't wait does.
#[cfg(test)]
pub fn accept_unforked(
    listener: &std::os::unix::net::UnixListener,
) -> io::Result<std::os::unix::net::UnixStream> {
    use rustix::event::{PollFd, PollFlags, poll};
    listener.set_nonblocking(true)?;
    loop {
        match poll(&mut [PollFd::new(listener, PollFlags::IN)], None) {
            Ok(_) | Err(rustix::io::Errno::INTR) => {}
            Err(e) => return Err(e.into()),
        }
        match writing(|| listener.accept()) {
            Ok((conn, _)) => {
                // macOS hands the listener's `O_NONBLOCK` on to the new end.
                conn.set_nonblocking(false)?;
                return Ok(conn);
            }
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
            Err(e) => return Err(e),
        }
    }
}

/// Held while portable-pty may look the user up: making a command does for a
/// missing `SHELL`, and starting one for a missing `SHELL` or `HOME`. It calls
/// `getpwuid`, whose answer lies in a buffer every caller shares, and on musl
/// two test threads there at once crash the test binary (#1325). Taken before
/// the fork lock and never while that is held, so the two can't invert.
#[cfg(test)]
static LOOKUPS: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(test)]
fn lookups() -> std::sync::MutexGuard<'static, ()> {
    LOOKUPS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// portable-pty's command for `program`, for [`spawn_on`], made while no other
/// thread's command looks the user up.
#[cfg(test)]
pub fn pty_command(program: impl AsRef<std::ffi::OsStr>) -> portable_pty::CommandBuilder {
    let _one = lookups();
    portable_pty::CommandBuilder::new(program)
}

/// portable-pty's start of `command` on the PTY whose slave is `slave`,
/// while no program is open for writing.
#[cfg(test)]
pub fn spawn_on(
    slave: &dyn portable_pty::SlavePty,
    mut command: portable_pty::CommandBuilder,
) -> anyhow::Result<Box<dyn portable_pty::Child + Send + Sync>> {
    for (key, value) in no_agents::vars(command.get_env("PATH")) {
        command.env(key, value);
    }
    let _one = lookups();
    forking(|| slave.spawn_command(command))
}

/// A jar's start of `command` (`spyc_jar::spawn`), while no program is open
/// for writing.
#[cfg(test)]
pub fn spawn_as_a_jar(command: spyc_jar::spawn::Spawn) -> io::Result<spyc_jar::spawn::Child> {
    forking(|| command.spawn())
}

/// std's `spawn`, `status` and `output`, each started while no program is
/// open for writing.
#[cfg(test)]
pub trait Fork {
    fn fork_spawn(&mut self) -> io::Result<std::process::Child>;
    fn fork_status(&mut self) -> io::Result<std::process::ExitStatus>;
    fn fork_output(&mut self) -> io::Result<std::process::Output>;
}

#[cfg(test)]
impl Fork for std::process::Command {
    fn fork_spawn(&mut self) -> io::Result<std::process::Child> {
        no_agents::told(self);
        forking(|| self.spawn())
    }

    /// Only the start holds the lock: std's `status` is a `spawn` and a
    /// wait, with the same streams.
    fn fork_status(&mut self) -> io::Result<std::process::ExitStatus> {
        no_agents::told(self);
        forking(|| self.spawn())?.wait()
    }

    /// Only the start holds the lock, so no writer waits for the child to
    /// end. The streams are std's `output` defaults, set here: stdin empty,
    /// stdout and stderr read back. A test that wants others uses
    /// [`Fork::fork_spawn`].
    fn fork_output(&mut self) -> io::Result<std::process::Output> {
        use std::process::Stdio;
        self.stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        no_agents::told(self);
        forking(|| self.spawn())?.wait_with_output()
    }
}

#[cfg(test)]
mod nesting_tests {
    /// A thread that holds the lock and takes it again would wait for ever on
    /// itself, or, made reentrant, hide user code under the lock (#1891).
    #[test]
    #[should_panic(expected = "taken again")]
    fn the_lock_taken_again_by_its_holder_panics_rather_than_waits() {
        super::writing(|| super::forking(|| ()));
    }
}

#[cfg(test)]
#[cfg(target_os = "macos")]
mod overlap_tests {
    use std::sync::Barrier;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// No two starts overlap on macOS. std makes a start's pipes and marks
    /// them close-on-exec a moment later, so a program started in between
    /// holds them for its life: a jar could hold the pipe std reads for
    /// another start's `exec`, and that start would wait until the jar ended.
    #[test]
    fn no_start_begins_inside_another() {
        const THREADS: usize = 8;
        let (inside, most) = (AtomicUsize::new(0), AtomicUsize::new(0));
        let together = Barrier::new(THREADS);
        std::thread::scope(|s| {
            for _ in 0..THREADS {
                s.spawn(|| {
                    together.wait();
                    for _ in 0..10 {
                        super::forking(|| {
                            let now = inside.fetch_add(1, Ordering::SeqCst) + 1;
                            most.fetch_max(now, Ordering::SeqCst);
                            // Long enough for a start let in to be seen.
                            std::thread::sleep(std::time::Duration::from_millis(1));
                            inside.fetch_sub(1, Ordering::SeqCst);
                        });
                    }
                });
            }
        });
        assert_eq!(most.load(Ordering::SeqCst), 1, "starts at once");
    }
}
