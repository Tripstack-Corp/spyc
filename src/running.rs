//! Whether a process runs: the one place that says so (#1968), for spyc and
//! its tests alike.
//!
//! A zombie has ended, but `kill(pid, 0)` finds it until its parent reaps
//! it, and in a container with no init, nothing reaps an orphan. So a process
//! `kill` finds has its state read as well: `Z` (zombie) or `X` (dead) in
//! Linux's `/proc/<pid>/stat`, `SZOMB` in macOS's `proc_bsdinfo`. One whose
//! state can't be read is as `kill` says: the read only ever turns running
//! into ended, and only for a process it sees as a zombie.
//!
//! Linux's state is the first thread's. A program whose first thread has
//! called `pthread_exit` shows `Z` for as long as its other threads run, and
//! it has not ended: taken for ended, a second copy could start beside it. So
//! the same line's thread count decides with the state. macOS sets `SZOMB` as
//! the whole process exits, never for a thread.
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
    let said = match rustix::process::test_kill_process(pid) {
        Ok(()) => Signalable::Yes,
        Err(rustix::io::Errno::PERM) => Signalable::NotPermitted,
        Err(_) => Signalable::NoSuchProcess,
    };
    if said != Signalable::NoSuchProcess && is_zombie(pid) {
        return Signalable::NoSuchProcess;
    }
    said
}

/// Whether `pid` is a process of this user's that runs.
pub fn runs(pid: impl TryInto<i32>) -> bool {
    signalable(pid) == Signalable::Yes
}

/// Whether a `/proc/<pid>/stat` line is a process's that has ended: its first
/// thread is a zombie (`Z`) or being reaped (`X`, `x` in some older kernels),
/// and no other thread is left. A line without a thread count says nothing.
/// The state follows the name, which is in parentheses and may hold anything:
/// it is read after the last `)`.
pub fn stat_has_ended(stat: &str) -> bool {
    let Some((_, rest)) = stat.rsplit_once(')') else {
        return false;
    };
    let mut fields = rest.split_whitespace();
    // SPYC-TRAP(first-thread-gone-is-not-ended): `Z` alone is also a running
    // program's whose first thread has ended.
    matches!(fields.next(), Some("Z" | "X" | "x"))
        // The 20th field, `num_threads`: 1 for a zombie, 0 once it is reaped.
        && fields
            .nth(16)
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
