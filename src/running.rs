//! Whether a process runs: the one place that says so (#1968), for spyc and
//! its tests alike.
//!
//! A zombie has ended, but `kill(pid, 0)` finds it until its parent reaps
//! it, and in a container with no init, nothing reaps an orphan. So a process
//! `kill` finds has its state read as well: `Z` (zombie) or `X` (dead) in
//! Linux's `/proc/<pid>/stat`, `SZOMB` in macOS's `proc_bsdinfo`. One whose
//! state can't be read is as `kill` says, asked again: a zombie reaped before
//! the read has none, and has gone.
//!
//! Linux's state is the first thread's. A program whose first thread has
//! called `pthread_exit` shows `Z` for as long as its other threads run, and
//! it has not ended: taken for ended, a second copy could start beside it. So
//! the same line's thread count decides with the state. macOS sets `SZOMB` as
//! the whole process exits, never for a thread. A spyc is the exception: its
//! first thread ends only with the process, so a pid known to be a spyc's is
//! judged by that thread alone ([`spyc_has_ended`]).
//!
//! This judges a pid. Whether the process at it is the one saved is
//! `proc_group`'s to say, by its start.
//!
//! One file for every test crate, as `crate::patience` is: an integration
//! test includes it with `#[path = "../src/running.rs"] mod running;`.
//! `running_guard` keeps every other file from asking for itself.
#![allow(
    dead_code,
    reason = "each test crate that includes this file uses only part of it"
)]

use rustix::process::Pid;

/// What `kill(pid, 0)` answers of a pid, a zombie being no process.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Signalable {
    Yes,
    NoSuchProcess,
    NotPermitted,
}

/// Whether `pid` runs and may be signalled. A number no process can have
/// names none.
pub fn signalable(pid: impl TryInto<i32>) -> Signalable {
    let Some(pid) = pid
        .try_into()
        .ok()
        .filter(|pid| *pid > 0)
        .and_then(Pid::from_raw)
    else {
        return Signalable::NoSuchProcess;
    };
    signalable_by(
        || match rustix::process::test_kill_process(pid) {
            Ok(()) => Signalable::Yes,
            Err(rustix::io::Errno::PERM) => Signalable::NotPermitted,
            Err(_) => Signalable::NoSuchProcess,
        },
        || is_zombie(pid),
    )
}

/// [`signalable`], by what `kill` says of the process and whether its state
/// is seen to be a zombie's.
pub fn signalable_by(
    kill_says: impl Fn() -> Signalable,
    is_zombie: impl FnOnce() -> bool,
) -> Signalable {
    if kill_says() == Signalable::NoSuchProcess || is_zombie() {
        return Signalable::NoSuchProcess;
    }
    // Asked again: a zombie reaped since has no state left to read.
    kill_says()
}

/// Whether `pid` is a process of this user's that runs.
pub fn runs(pid: impl TryInto<i32>) -> bool {
    signalable(pid) == Signalable::Yes
}

/// Whether `pid`, saved or named as a spyc's, has ended, by its first thread
/// alone: that thread runs spyc's loop, and ends only as the whole process
/// does. A killed spyc whose other thread is in a sync the disk holds up shows
/// `Z` with two threads until the sync returns, and runs nothing more of
/// spyc's. For a spyc's pid only: ask [`runs`] of a program's.
//
// SPYC-TRAP(spyc-ends-with-its-first-thread): counted as running, its session
// is restored as a copy and its agents start twice.
#[cfg(target_os = "linux")]
pub fn spyc_has_ended(pid: u32) -> bool {
    std::fs::read_to_string(format!("/proc/{pid}/stat"))
        .is_ok_and(|stat| stat_first_thread_ended(&stat))
}

/// Whether `pid`, saved or named as a spyc's, has ended: elsewhere than on
/// Linux a zombie's state is its whole process's.
#[cfg(not(target_os = "linux"))]
pub fn spyc_has_ended(pid: u32) -> bool {
    signalable(pid) == Signalable::NoSuchProcess
}

/// The fields of a `/proc/<pid>/stat` line from the state on. They follow the
/// name, which is in parentheses and may hold anything: read after the last
/// `)`.
fn stat_fields(stat: &str) -> impl Iterator<Item = &str> {
    (stat.rsplit_once(')').map_or("", |(_, rest)| rest)).split_whitespace()
}

/// Whether a `/proc/<pid>/stat` line is a process's whose first thread has
/// ended: a zombie (`Z`) or being reaped (`X`, `x` in some older kernels).
pub fn stat_first_thread_ended(stat: &str) -> bool {
    matches!(stat_fields(stat).next(), Some("Z" | "X" | "x"))
}

/// Whether a `/proc/<pid>/stat` line is a process's that has ended: its first
/// thread has, and no other is left. A line without a thread count says
/// nothing.
pub fn stat_has_ended(stat: &str) -> bool {
    // SPYC-TRAP(first-thread-gone-is-not-ended): `Z` alone is also a running
    // program's whose first thread has ended.
    stat_first_thread_ended(stat)
        // The 20th field, `num_threads`: 1 for a zombie, 0 once it is reaped.
        && stat_fields(stat)
            .nth(17)
            .and_then(|threads| threads.parse::<u32>().ok())
            .is_some_and(|threads| threads < 2)
}

/// Whether `pid` is seen to be a zombie, false when its state can't be read.
#[cfg(target_os = "linux")]
fn is_zombie(pid: Pid) -> bool {
    std::fs::read_to_string(format!("/proc/{}/stat", pid.as_raw_nonzero()))
        .is_ok_and(|stat| stat_has_ended(&stat))
}

/// Whether `pid` is seen to be a zombie, false when its state can't be read.
/// The kernel finds a zombie only when asked for one, by an argument of 1.
#[cfg(target_os = "macos")]
fn is_zombie(pid: Pid) -> bool {
    /// `SZOMB`, from `<sys/proc.h>`.
    const SZOMB: u32 = 5;
    libproc::proc_pid::pidinfo::<libproc::bsd_info::BSDInfo>(pid.as_raw_nonzero().get(), 1)
        .is_ok_and(|info| info.pbi_status == SZOMB)
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
const fn is_zombie(_: Pid) -> bool {
    false
}
