//! The members of a process group, read from the OS: what a pane's foreground
//! job is running (#544). A job-control shell runs each job in its own group
//! and hands that group the terminal, so the group the pty's foreground points
//! at is what the user is running now.
//!
//! - **Membership**: macOS lists a group's pids through `libproc`
//!   (`pids_by_type(ByProgramGroup)`); Linux reads each `/proc/<pid>/stat`,
//!   whose fifth field is the group.
//! - **What each member runs**: `sysinfo`, scoped to those pids: the kernel's
//!   name for it and its argv; its start time is [`start_of`]'s.
//!
//! Empty on any failure (the group is gone, permission denied).
//!
//! [`left_of`] finds what a lost jar's program left running (#1582) by its
//! session and group: a descendant that called `setsid` to leave both isn't
//! found, so a restart can start beside it. While the program runs and after,
//! a process counts only when the machine booted no later than the program
//! started and the process started no earlier than it, each within
//! [`START_SLACK_SECS`]; a boot time that can't be read passes the boot
//! check, and a process whose start can't be read is counted ([`left_by`]):
//! a restart refuses rather than guess. A later group of the same boot whose
//! leader reused the program's pid still counts, so a restart can refuse
//! when nothing of the program is left, but only what is tied to the
//! program's own group by start time is named ([`Left::named`], #2048). A
//! program that runs as saved is of this boot, so passes the boot check
//! whatever a clock step did to the boot time.
//!
//! [`start_of`] reads a start that no clock step moves: macOS keeps the time
//! a process forked, and Linux counts ticks after boot from the boot's start
//! as `boot.rs` keeps it (#1697). Where that start can't be kept, every
//! Linux start reads as unreadable, never as one a step could move:
//! `boot.rs` says what that holds, and what a step still moves.

#[cfg(any(target_os = "linux", test))]
mod boot;
pub mod exact;
mod left_running;
mod looks;
#[cfg(target_os = "macos")]
mod others_start;
#[cfg(target_os = "macos")]
pub mod own_args;
pub mod stopping;
pub mod table;
#[cfg(not(all(test, target_os = "linux")))]
use crate::running::signalable;
pub use crate::running::{Signalable, runs as alive};
pub use exact::{Exact, same as exact_same};
pub use left_running::left_running;
#[cfg(target_os = "macos")]
pub use others_start::terminal_device;
#[cfg(test)]
pub mod exact_tests;
#[cfg(test)]
mod look_again_tests;
#[cfg(test)]
pub mod other_user_tests;
#[cfg(all(test, target_os = "linux"))]
mod unseen_tests;
#[cfg(test)]
pub mod zombie_tests;

/// One process in a group.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Member {
    pub pid: u32,
    /// The kernel's name for it (`comm`).
    pub comm: String,
    pub argv: Vec<String>,
    /// When it started, in seconds since the epoch.
    pub started_epoch_secs: u64,
}

/// Every process in group `pgid`.
pub fn members(pgid: u32) -> Vec<Member> {
    use sysinfo_crate::{Pid, ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};
    crate::reads_here::reading();
    let pids: Vec<Pid> = group_pids(pgid).into_iter().map(Pid::from_u32).collect();
    if pids.is_empty() {
        return Vec::new();
    }
    let mut sys = System::new();
    sys.refresh_processes_specifics(
        ProcessesToUpdate::Some(&pids),
        true,
        ProcessRefreshKind::nothing().with_cmd(UpdateKind::Always),
    );
    let unread = argv_reads_empty();
    pids.iter()
        .filter_map(|pid| {
            let process = sys.process(*pid)?;
            Some(Member {
                pid: pid.as_u32(),
                comm: process.name().to_string_lossy().into_owned(),
                argv: if unread {
                    Vec::new()
                } else {
                    read_argv(process)
                },
                // Unreadable sorts as the oldest; a member's start orders and
                // ages, and never tells one process from another.
                started_epoch_secs: started_epoch_secs(pid.as_u32()).unwrap_or(0),
            })
        })
        .collect()
}

/// Whether a process in group `pgid` is stopped by a signal.
pub fn any_stopped(pgid: u32) -> bool {
    group_pids(pgid).into_iter().any(stopped)
}

/// Whether `pid` is stopped by a signal, or has ended.
#[cfg(test)]
pub fn has_stopped(pid: u32) -> bool {
    stopped(pid) || !alive(pid)
}

/// `T` in `/proc/<pid>/stat`: stopped by a signal. A debugger's stop is `t`.
#[cfg(target_os = "linux")]
fn stopped(pid: u32) -> bool {
    read_stat(pid).is_ok_and(|stat| {
        stat.rfind(')')
            .is_some_and(|end| stat[end + 1..].trim_start().starts_with('T'))
    })
}

#[cfg(target_os = "macos")]
pub fn stopped(pid: u32) -> bool {
    /// `SSTOP` in `sys/proc.h`.
    const SSTOP: u32 = 4;
    i32::try_from(pid).is_ok_and(|pid| {
        libproc::proc_pid::pidinfo::<libproc::bsd_info::BSDInfo>(pid, 0)
            .is_ok_and(|info| info.pbi_status == SSTOP)
    })
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
const fn stopped(_pid: u32) -> bool {
    false
}

/// The argv `process` was last read with.
fn read_argv(process: &sysinfo_crate::Process) -> Vec<String> {
    process
        .cmd()
        .iter()
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect()
}

/// Whether a test has this read of argvs come back empty ([`ARGV_UNREAD`]).
#[cfg(test)]
fn argv_reads_empty() -> bool {
    let left = ARGV_UNREAD.get();
    ARGV_UNREAD.set(left.saturating_sub(1));
    left > 0
}

#[cfg(not(test))]
const fn argv_reads_empty() -> bool {
    false
}

/// How many times [`commands`] reads an argv that reads empty.
const ARGV_READS: u32 = 3;

/// What each of `pids` runs, as its argv joined by spaces, in `pids`' order;
/// `None` for one gone since. An empty argv may be that of a process
/// mid-`exec`, so it is read again, [`ARGV_READS`] times in all with no wait
/// between; one empty each time is the process's name, said to be unread.
pub fn commands(pids: &[u32]) -> Vec<(u32, Option<String>)> {
    use sysinfo_crate::{Pid, ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};
    let mut sys = System::new();
    let mut found: Vec<(u32, Option<String>)> = pids.iter().map(|pid| (*pid, None)).collect();
    let mut unread: Vec<usize> = (0..found.len()).collect();
    for _ in 0..ARGV_READS {
        let wanted: Vec<Pid> = unread.iter().map(|i| Pid::from_u32(found[*i].0)).collect();
        sys.refresh_processes_specifics(
            ProcessesToUpdate::Some(&wanted),
            true,
            ProcessRefreshKind::nothing().with_cmd(UpdateKind::Always),
        );
        let reads_empty = argv_reads_empty();
        unread.retain(|i| {
            let (pid, command) = &mut found[*i];
            let Some(process) = sys.process(Pid::from_u32(*pid)) else {
                *command = None;
                return false;
            };
            let argv = read_argv(process);
            let empty = reads_empty || argv.is_empty();
            *command = Some(if empty {
                format!("{} (arguments unread)", process.name().to_string_lossy())
            } else {
                argv.join(" ")
            });
            empty
        });
        if unread.is_empty() {
            break;
        }
    }
    found
}

/// Whether `pid` or any process above it matches `matches`, given each one's
/// pid and argv. Walks parents until the root, or a process that can't be read.
pub fn has_ancestor(pid: u32, matches: impl Fn(u32, &[String]) -> bool) -> bool {
    let mut sys = sysinfo_crate::System::new();
    let mut current = Some(pid);
    // A cycle can't occur, but a pid reused mid-walk could make one look like it.
    for _ in 0..64 {
        let Some(pid) = current else {
            return false;
        };
        let Some((argv, parent)) = read_process(&mut sys, pid) else {
            return false;
        };
        if matches(pid, &argv) {
            return true;
        }
        current = parent.filter(|parent| *parent != pid);
    }
    false
}

/// `pid`'s command line; `None` when no process has it or it can't be read.
pub fn argv_of(pid: u32) -> Option<Vec<String>> {
    read_process(&mut sysinfo_crate::System::new(), pid)
        .map(|(argv, _)| argv)
        .filter(|argv| !argv.is_empty())
}

/// `pid`'s argv and parent. A lookup can miss on a process that is busy, and
/// a miss ends the walk, so a live process of ours that can't be read yet is
/// tried again before the walk gives up on it.
fn read_process(sys: &mut sysinfo_crate::System, pid: u32) -> Option<(Vec<String>, Option<u32>)> {
    use sysinfo_crate::{Pid, ProcessRefreshKind, ProcessesToUpdate, UpdateKind};
    let target = Pid::from_u32(pid);
    for attempt in 0..3_u32 {
        sys.refresh_processes_specifics(
            ProcessesToUpdate::Some(&[target]),
            true,
            ProcessRefreshKind::nothing().with_cmd(UpdateKind::Always),
        );
        if let Some(process) = sys.process(target) {
            return Some((read_argv(process), process.parent().map(Pid::as_u32)));
        }
        if !alive(pid) {
            return None;
        }
        std::thread::sleep(std::time::Duration::from_millis(10 << attempt));
    }
    None
}

/// When `pid` started, in seconds since the epoch; `None` when no process
/// has it or its start time can't be read.
pub fn started_epoch_secs(pid: u32) -> Option<u64> {
    match start_of(pid) {
        Start::At(secs) => Some(secs),
        Start::Gone | Start::Unreadable => None,
    }
}

/// What can be read of when a process started.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Start {
    /// No process has the pid.
    Gone,
    /// A process has it, but its start time can't be read (#1352), as where
    /// Linux hides another user's (`hidepid`).
    Unreadable,
    /// It started then, in seconds since the epoch.
    At(u64),
}

/// What a read of a process says of its start: in seconds, and exactly
/// (#1708). The boot's id is this boot's whatever the read found, since a
/// process saved in another boot is none of this one's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Read {
    pub start: Start,
    pub exact: Exact,
}

/// When process `pid` started, as far as it can be read. Read from the
/// system directly (macOS's `proc_bsdinfo`, Linux's `/proc/<pid>/stat`):
/// `sysinfo` drops a live process whose path or arguments it can't read,
/// which load makes happen, and a live jar read as gone could be started
/// beside (#1602's probe).
pub fn start_of(pid: u32) -> Start {
    read_of(pid).start
}

/// [`start_of`], for a pid known to be a spyc's, which has gone once its first
/// thread has ended ([`crate::running::spyc_has_ended`]).
pub fn start_of_spyc(pid: u32) -> Start {
    if crate::running::spyc_has_ended(pid) {
        return Start::Gone;
    }
    start_of(pid)
}

/// [`start_of`], with the process's exact start beside it.
pub fn read_of(pid: u32) -> Read {
    #[cfg(test)]
    if let Some(errno) = READ_FAILS.get() {
        return start_from(Err(errno));
    }
    start_from(read_start(pid))
}

/// A read of a process's start: its second since the epoch (0 or none is
/// unread) and its exact start.
struct Raw {
    secs: Option<u64>,
    exact: Exact,
}

/// What a read of a process's start says, or the `errno` the read failed
/// with. Only `ESRCH`, no such process, is a process gone; any other failure
/// is a start unread.
fn start_from(read: Result<Raw, i32>) -> Read {
    let (start, exact) = match read {
        Ok(Raw {
            secs: Some(secs),
            exact,
        }) if secs != 0 => (Start::At(secs), exact),
        Ok(Raw { exact, .. }) => (Start::Unreadable, exact),
        Err(errno) if errno == rustix::io::Errno::SRCH.raw_os_error() => (Start::Gone, Exact::NONE),
        Err(_) => (Start::Unreadable, Exact::NONE),
    };
    let boot_id = exact.boot_id.or_else(exact::this_boot);
    Read {
        start,
        exact: Exact { boot_id, ..exact },
    }
}

/// `pid`'s start, or the `errno` its read failed with: its second, and in
/// microseconds as the kernel stores it, which no clock step moves.
#[cfg(target_os = "macos")]
fn read_start(pid: u32) -> Result<Raw, i32> {
    let pid = i32::try_from(pid).map_err(|_| rustix::io::Errno::SRCH.raw_os_error())?;
    let (secs, usecs) = match others_start::by_libproc(pid) {
        Ok(info) => (info.pbi_start_tvsec, info.pbi_start_tvusec),
        Err(errno) => match (errno, others_start::start_of(pid)) {
            (errno, _) if errno != rustix::io::Errno::PERM.raw_os_error() => return Err(errno),
            (_, others_start::Told::At(secs, usecs)) => (secs, usecs),
            (_, others_start::Told::Gone) => return Err(rustix::io::Errno::SRCH.raw_os_error()),
            (errno, others_start::Told::Unread) => return Err(errno),
        },
    };
    let start_us = (secs != 0)
        .then(|| secs.checked_mul(1_000_000)?.checked_add(usecs))
        .flatten();
    Ok(Raw {
        secs: Some(secs),
        exact: Exact {
            start_us,
            ..Exact::NONE
        },
    })
}

/// The `errno` a `libproc` error names ("…, errno = N, …"), 0 when it names
/// none: a change of that format reads no process as gone, which
/// `a_reused_ids_orphaned_group_is_no_programs_but_its_own_survivor_is`
/// catches.
#[cfg(target_os = "macos")]
fn errno_in(why: &str) -> i32 {
    why.split("errno = ")
        .nth(1)
        .and_then(|rest| rest.split(',').next())
        .and_then(|n| n.trim().parse().ok())
        .unwrap_or(0)
}

/// `pid`'s start, or the `errno` its read failed with: a process that has
/// ended ([`crate::running`]) reads as no such process, as macOS's does. Its
/// ticks after boot are exact whether or not the boot's start is kept.
#[cfg(target_os = "linux")]
fn read_start(pid: u32) -> Result<Raw, i32> {
    let srch = rustix::io::Errno::SRCH.raw_os_error();
    let stat = read_stat(pid).map_err(|e| {
        // `/proc` may not show a process that runs: not mounted, or hiding
        // what spyc may not look at (`hidepid`). One a signal finds hasn't
        // gone (#2533).
        if e.kind() != std::io::ErrorKind::NotFound {
            e.raw_os_error().unwrap_or(0)
        } else if signalable(pid) == Signalable::NoSuchProcess {
            srch
        } else {
            0
        }
    })?;
    // `comm` is parenthesized and may hold anything: count from the last `)`.
    let rest = &stat[stat.rfind(')').ok_or(0)? + 1..];
    if crate::running::stat_has_ended(&stat) {
        return Err(srch);
    }
    // The 22nd field, `starttime`: clock ticks after boot.
    let ticks: u64 = rest
        .split_whitespace()
        .nth(19)
        .and_then(|t| t.parse().ok())
        .ok_or(0)?;
    let per_second = rustix::param::clock_ticks_per_second();
    // SPYC-TRAP(start-counts-from-a-kept-boot): counted from the boot's kept
    // start, which a clock step doesn't move, and never from `btime` read
    // now: none kept is a start unread (#1697).
    let secs = boot::epoch().and_then(|boot| Some(boot + ticks.checked_div(per_second)?));
    Ok(Raw {
        secs,
        exact: Exact {
            boot_id: exact::this_boot(),
            start_ticks: Some(ticks),
            start_us: None,
        },
    })
}

/// `/proc/<pid>/stat`'s text.
#[cfg(target_os = "linux")]
fn read_stat(pid: u32) -> std::io::Result<String> {
    #[cfg(test)]
    if PROC_HIDDEN.get() {
        return Err(std::io::ErrorKind::NotFound.into());
    }
    #[cfg(test)]
    if let Some(shown) = SHOWN_ONCE.take() {
        return Ok(shown);
    }
    #[cfg(test)]
    if let Some(shown) = SHOWN_STAT.with_borrow(|s| shown_to(s.as_ref(), pid)) {
        return Ok(shown);
    }
    std::fs::read_to_string(format!("/proc/{pid}/stat"))
}

/// The text a test shows of `pid`, when `shown` is of it.
#[cfg(all(test, target_os = "linux"))]
fn shown_to(shown: Option<&(u32, String)>, pid: u32) -> Option<String> {
    shown.filter(|(p, _)| *p == pid).map(|(_, s)| s.clone())
}

/// [`crate::running::signalable`], a process a test shows being judged by what
/// it is shown as, its pid still there for a signal. Pid 1 is another user's
/// here even in a container whose init runs as this user, or the tests that take
/// it for one ([`other_user_tests`]) would check nothing there.
#[cfg(all(test, target_os = "linux"))]
fn signalable(pid: u32) -> Signalable {
    if pid == 1 || NOT_PERMITTED.get() == Some(pid) {
        return Signalable::NotPermitted;
    }
    match SHOWN_STAT.with_borrow(|s| shown_to(s.as_ref(), pid)) {
        Some(stat) if crate::running::stat_has_ended(&stat) => Signalable::NoSuchProcess,
        Some(_) => Signalable::Yes,
        None => crate::running::signalable(pid),
    }
}

/// `pid`'s `stat` line now, its state's letter replaced by `state` and its
/// count of threads by `threads`, for [`SHOWN_STAT`].
#[cfg(all(test, target_os = "linux"))]
pub fn stat_in_state(pid: u32, state: char, threads: u32) -> String {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).expect("its stat reads");
    let (name, rest) = stat.rsplit_once(") ").expect("comm is parenthesized");
    let mut fields: Vec<String> = rest.split_whitespace().map(str::to_owned).collect();
    fields[0] = state.to_string();
    fields[17] = threads.to_string();
    format!("{name}) {}\n", fields.join(" "))
}

/// When the machine booted, in seconds since the epoch, 0 when unread: on
/// Linux the boot's kept start, which a clock step doesn't move.
#[cfg(target_os = "linux")]
fn boot_time() -> u64 {
    boot::epoch().unwrap_or(0)
}

/// When the machine booted, in seconds since the epoch, 0 when unread:
/// macOS's `kern.boottime`, which a clock step moves by the step.
#[cfg(not(target_os = "linux"))]
fn boot_time() -> u64 {
    read_boot_time()
}

/// Whether a process's start, as [`start_of`] reads it, and a time that process
/// noted itself as it started are by one clock.
pub fn starts_hold() -> bool {
    clock_unmoved(boot_time(), read_boot_time())
}

/// Whether the clock is as it was when the boot's start was `kept`: that start
/// reads the same `now`. Starts on Linux are counted from the kept one, so once
/// the clock was set back or forward each is as much later or earlier than what
/// its process noted. 0 is unread.
const fn clock_unmoved(kept: u64, now: u64) -> bool {
    kept != 0 && kept == now
}

/// When the machine booted, as `sysinfo` reads it now, 0 when unread:
/// Linux's `btime` (read only to keep the boot's start) and macOS's
/// `kern.boottime`, each of which a clock step moves by the step; a test's
/// [`CLOCK_STEP`] moves it.
fn read_boot_time() -> u64 {
    let boot = sysinfo_crate::System::boot_time();
    #[cfg(test)]
    let boot = boot.saturating_add_signed(CLOCK_STEP.get());
    boot
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
const fn read_start(_pid: u32) -> Result<Raw, i32> {
    Err(0)
}

#[cfg(test)]
thread_local! {
    /// How many of the next reads of argvs on this thread come back empty, as
    /// Linux's do of a process mid-`exec` (#1733).
    pub static ARGV_UNREAD: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
    /// A test's failure of every start read on this thread, as the `errno`
    /// it fails with: a live process misread, as load made one (#1602).
    pub static READ_FAILS: std::cell::Cell<Option<i32>> = const { std::cell::Cell::new(None) };
    /// A test's step of the wall clock on this thread, in seconds, as the
    /// boot time a read on it sees: Linux's boot time is the wall clock less
    /// the time since boot, so a step moves it by as much (#1697).
    pub static CLOCK_STEP: std::cell::Cell<i64> = const { std::cell::Cell::new(0) };
    /// What happens as the next looks on this thread for what a program left
    /// have listed its processes and not yet read them, a step for each look
    /// (#2659).
    pub static AS_LISTED: std::cell::RefCell<std::collections::VecDeque<Box<dyn FnOnce()>>> =
        const { std::cell::RefCell::new(std::collections::VecDeque::new()) };
    /// Whether this thread can't list the processes that run, as when no file
    /// can be opened for it.
    pub static NONE_LISTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// A process as a test shows it to this thread: its pid, which a signal
    /// still reaches, and its `/proc/<pid>/stat`. It stands for one the
    /// kernel is reaping, a moment no test can hold.
    #[cfg(target_os = "linux")]
    pub static SHOWN_STAT: std::cell::RefCell<Option<(u32, String)>> =
        const { std::cell::RefCell::new(None) };
    /// Whether `/proc` shows this thread no process, as where it isn't
    /// mounted, or hides those spyc may not look at (`hidepid`, #2533).
    #[cfg(target_os = "linux")]
    pub static PROC_HIDDEN: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// A pid this thread may not signal, as another user's is.
    #[cfg(target_os = "linux")]
    pub static NOT_PERMITTED: std::cell::Cell<Option<u32>> = const { std::cell::Cell::new(None) };
    /// What the next read on this thread finds in a `/proc/<pid>/stat`: a
    /// program's that ends right after that read (#2533).
    #[cfg(target_os = "linux")]
    pub static SHOWN_ONCE: std::cell::RefCell<Option<String>> =
        const { std::cell::RefCell::new(None) };
    /// A process `libproc` tells this thread nothing of, as of another user's.
    #[cfg(target_os = "macos")]
    pub static ANOTHERS: std::cell::Cell<Option<u32>> = const { std::cell::Cell::new(None) };
    /// A test's failure to keep the boot's start, on this thread (#1697).
    pub static KEEP_FAILS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// How far a running process's start time may drift from the one saved for
/// it: one saved by an older spyc, which counted from Linux's boot time as it
/// read then, and the clock's slewing moves that by a second now and then.
pub const START_SLACK_SECS: u64 = 2;

/// What became of a process saved as a pid and its start time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Saved {
    /// This user's, alive, and the one saved: its start reads within
    /// [`START_SLACK_SECS`] of the saved one.
    Ours,
    /// No process has the pid, or a later one does.
    Gone,
    /// A process of another user's (`kill(pid, 0)` answers `EPERM`).
    NotOurs,
    /// This user's and alive, but its start can't be read just now: it may
    /// be the one saved. Taken for it wherever a second copy could start
    /// beside it (#1602's probe).
    Unconfirmed,
}

/// The one judge of a saved process, a jar or a spyc (#1352): the process
/// saved as `pid` started at `started`, as it is now, by its seconds alone (a
/// record without an exact start).
#[cfg(test)]
pub fn saved(pid: u32, started: u64) -> Saved {
    saved_exactly(pid, started, Exact::NONE)
}

/// [`saved`], for a record that may carry the process's exact start
/// (#1708), which decides where both it and the read now have one.
pub fn saved_exactly(pid: u32, started: u64, exact: Exact) -> Saved {
    match signalable(pid) {
        Signalable::Yes => judge_exactly(Signalable::Yes, read_of(pid), started, exact),
        other => judge(other, Start::Gone, started),
    }
}

/// What became of a tab's program, saved as `pid`: as [`saved_exactly`] says,
/// but never [`Saved::NotOurs`]. A program may run as another user, as one
/// behind `sudo` does, so a signal refused says nothing of whose the pid is
/// now: its start does, and one that can't be read is [`Saved::Unconfirmed`].
// SPYC-TRAP(another-users-program-runs): taken for ended, it is started twice.
pub fn saved_program(pid: u32, started: u64, exact: Exact) -> Saved {
    // Read before the signal: a program that ends between them has gone (#2533).
    let read = read_of(pid);
    program_as_read(signalable(pid), read, started, exact)
}

/// [`saved_program`], given what a signal answered and what was read before it.
fn program_as_read(answered: Signalable, read: Read, started: u64, exact: Exact) -> Saved {
    let there = match answered {
        Signalable::Yes | Signalable::NotPermitted => Signalable::Yes,
        Signalable::NoSuchProcess => Signalable::NoSuchProcess,
    };
    judge_exactly(there, read, started, exact)
}

/// [`saved`] for a process saved with no seconds, which a spyc that couldn't
/// read its own saves: alive and this user's is [`Saved::Unconfirmed`],
/// held rather than guessed, unless its exact start, where saved, decides.
pub fn saved_without_start(pid: u32, exact: Exact) -> Saved {
    match signalable(pid) {
        Signalable::Yes => {
            let now = read_of(pid);
            let unread = Read {
                start: match now.start {
                    Start::Gone => Start::Gone,
                    Start::At(_) | Start::Unreadable => Start::Unreadable,
                },
                ..now
            };
            judge_exactly(Signalable::Yes, unread, 0, exact)
        }
        other => judge(other, Start::Gone, 0),
    }
}

/// What became of a spyc saved as `pid`, with its start in seconds where it
/// was read, and its exact start: gone once its first thread has ended
/// ([`crate::running::spyc_has_ended`]), else as [`saved_exactly`] and
/// [`saved_without_start`] judge any process.
pub fn saved_spyc(pid: u32, started: Option<u64>, exact: Exact) -> Saved {
    if crate::running::spyc_has_ended(pid) {
        return Saved::Gone;
    }
    started.map_or_else(
        || saved_without_start(pid, exact),
        |started| saved_exactly(pid, started, exact),
    )
}

/// [`saved_exactly`], given what [`signalable`] answered, what
/// [`read_of`] read, and the record's seconds and exact start: another
/// user's process is no one's here; then a boot that differs, or an exact
/// start, decides; then a start unread is unconfirmed; then the seconds,
/// within [`START_SLACK_SECS`].
pub fn judge_exactly(signalable: Signalable, now: Read, started: u64, exact: Exact) -> Saved {
    match (signalable, now.start) {
        (Signalable::NotPermitted, _) => Saved::NotOurs,
        (Signalable::NoSuchProcess, _) | (Signalable::Yes, Start::Gone) => Saved::Gone,
        (Signalable::Yes, start) => match exact::same(exact, now.exact) {
            Some(true) => Saved::Ours,
            Some(false) => Saved::Gone,
            None => judge(signalable, start, started),
        },
    }
}

/// [`saved`], given what [`signalable`] answered and what `start_of` read.
pub const fn judge(signalable: Signalable, start: Start, started: u64) -> Saved {
    match (signalable, start) {
        (Signalable::NotPermitted, _) => Saved::NotOurs,
        (Signalable::Yes, Start::Unreadable) => Saved::Unconfirmed,
        (Signalable::Yes, Start::At(now)) if now.abs_diff(started) <= START_SLACK_SECS => {
            Saved::Ours
        }
        (Signalable::NoSuchProcess, _) | (Signalable::Yes, Start::Gone | Start::At(_)) => {
            Saved::Gone
        }
    }
}

/// This process's exact start (#1708), read once it reads: a read that
/// finds none is tried again at the next ask.
pub fn own_exact() -> Exact {
    static OWN: std::sync::OnceLock<Option<Exact>> = std::sync::OnceLock::new();
    own_exact_from(&OWN, || read_of(std::process::id()).exact)
}

/// [`own_exact`], held in `cell` and read by `read`: held only once whole
/// ([`Exact::is_whole`]), so a read without the boot's id is read again.
fn own_exact_from(
    cell: &std::sync::OnceLock<Option<Exact>>,
    read: impl FnOnce() -> Exact,
) -> Exact {
    let mut now = Exact::NONE;
    exact::held_once_read(cell, || {
        now = read();
        Some(now).filter(Exact::is_whole)
    })
    .unwrap_or(now)
}

/// When this process started, read once it reads: a read that fails is
/// tried again at the next ask, never held as none.
pub fn own_start_secs() -> Option<u64> {
    static OWN: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    if let Some(secs) = OWN.get() {
        return Some(*secs);
    }
    let secs = started_epoch_secs(std::process::id())?;
    Some(*OWN.get_or_init(|| secs))
}

/// Whether process `pid` has started a program (`exec`): not a copy that its
/// parent made to do a part of its own work.
#[cfg(target_os = "macos")]
pub fn became_a_program(pid: u32) -> bool {
    /// `PROC_FLAG_EXEC` of `sys/proc_info.h`.
    const EXEC: u32 = 0x4000;
    bsd_info(pid).is_some_and(|info| info.pbi_flags & EXEC != 0)
}

/// The group in front in the terminal of process `pid`, as the system says now.
#[cfg(target_os = "macos")]
pub fn in_front_of(pid: u32) -> Option<u32> {
    Some(bsd_info(pid)?.e_tpgid)
}

#[cfg(target_os = "macos")]
fn bsd_info(pid: u32) -> Option<libproc::bsd_info::BSDInfo> {
    let pid = i32::try_from(pid).ok()?;
    libproc::proc_pid::pidinfo::<libproc::bsd_info::BSDInfo>(pid, 0).ok()
}

/// The processes in group `pgid`, by pid alone.
#[cfg(target_os = "macos")]
pub fn group_pids(pgid: u32) -> Vec<u32> {
    use libproc::processes::{ProcFilter, pids_by_type};
    pids_by_type(ProcFilter::ByProgramGroup { pgrpid: pgid })
        .unwrap_or_default()
        .into_iter()
        .filter(|pid| *pid != 0)
        .collect()
}

#[cfg(target_os = "linux")]
pub fn group_pids(pgid: u32) -> Vec<u32> {
    let Ok(dir) = std::fs::read_dir("/proc") else {
        return Vec::new();
    };
    dir.flatten()
        .filter_map(|entry| entry.file_name().to_str()?.parse::<u32>().ok())
        .filter(|pid| stat_group(*pid) == Some(pgid))
        .collect()
}

/// The group in `/proc/<pid>/stat`. `comm` is parenthesized and may itself
/// hold spaces or parentheses, so the fields are counted from the last `)`:
/// state, ppid, then the group.
#[cfg(target_os = "linux")]
fn stat_group(pid: u32) -> Option<u32> {
    stat_field(pid, 2)
}

/// The number in field `n` after the `comm` in `/proc/<pid>/stat`.
#[cfg(target_os = "linux")]
fn stat_field(pid: u32, n: usize) -> Option<u32> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let rest = &stat[stat.rfind(')')? + 1..];
    rest.split_whitespace().nth(n)?.parse().ok()
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub fn group_pids(_pgid: u32) -> Vec<u32> {
    Vec::new()
}

/// The processes whose parent is `parent`, and whose group is spyc's.
pub fn children_in_spycs_group(parent: u32) -> Vec<u32> {
    let group = rustix::process::getpgrp().as_raw_nonzero().get();
    let mut children = group_pids(group.unsigned_abs());
    children.retain(|pid| parent_of(*pid) == Some(parent));
    children
}

#[cfg(target_os = "macos")]
fn parent_of(pid: u32) -> Option<u32> {
    let pid = i32::try_from(pid).ok()?;
    let info = libproc::proc_pid::pidinfo::<libproc::bsd_info::BSDInfo>(pid, 0);
    Some(info.ok()?.pbi_ppid)
}

/// The parent is the field before the group ([`stat_group`]).
#[cfg(target_os = "linux")]
fn parent_of(pid: u32) -> Option<u32> {
    stat_field(pid, 1)
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
const fn parent_of(_pid: u32) -> Option<u32> {
    None
}

/// What runs under a program's session and group ids, as
/// [`left_of_exactly`] finds it: every process counted, and whether they
/// are tied to the program's own group by start time, which alone lets them
/// be named (#2048).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Left {
    /// Every process counted, sorted: a start beside any of them is refused.
    pub pids: Vec<u32>,
    /// The program itself runs at its pid, judged the one saved by its start
    /// (`Saved::Ours`). A group or session id can't be another's while its
    /// leader holds the pid, so then every process counted is the program's
    /// own. Otherwise what runs may be a later group's whose leader took the
    /// pid once the program had gone, which nothing that runs now tells apart.
    pub tied: bool,
    /// No look found anything that runs, nor could one say that nothing does
    /// (`looks::running_under`): the program's own pid is counted for it.
    pub unsure: bool,
}

/// Why what is counted of a [`Left`] can't be named.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Untied {
    /// Something runs under the program's ids, and may be a later group's.
    Runs,
    /// Nothing was found, and no look could say that nothing runs.
    Unsure,
}

impl Left {
    /// Why nothing counted may be named; `None` when it may be.
    pub const fn untied(&self) -> Option<Untied> {
        match (self.tied, self.unsure) {
            (true, _) => None,
            (false, true) => Some(Untied::Unsure),
            (false, false) => Some(Untied::Runs),
        }
    }

    /// Whether nothing is counted.
    pub const fn is_empty(&self) -> bool {
        self.pids.is_empty()
    }

    /// What may be named, with the `kill` that ends it: every process
    /// counted when tied to the program, else none.
    pub const fn named(&self) -> &[u32] {
        if self.tied { self.pids.as_slice() } else { &[] }
    }

    /// Whether another user runs any of what may be named, as `sudo`'s root
    /// does: this user's `kill` is refused there.
    pub fn named_is_anothers(&self) -> bool {
        let refused = |pid: &u32| signalable(*pid) == Signalable::NotPermitted;
        self.named().iter().any(refused)
    }
}

/// What still runs of a program that led its own session and group, saved as
/// `pid` started at `started` (#1582): every process in that session or
/// group, the program too while it is the one saved, whichever user it runs as
/// ([`saved_program`]), or may be, its start unread. Nothing when the pid is a
/// later process's now: a session or group id isn't reused while a process of
/// it lives, so once the program has gone its id still names what it left.
/// Its id can also name a later group whose leader took the pid and exited:
/// one from an earlier boot, or one that started before the program, isn't
/// counted ([`left_by`]), but one of the same boot is, so a restart can
/// refuse when nothing of the program is left. By seconds alone: a record
/// without an exact start. The pids counted.
#[cfg(test)]
pub fn left_of(pid: u32, started: u64) -> Vec<u32> {
    left_of_exactly(pid, started, Exact::NONE).pids
}

/// [`left_of`], for a record that may carry the program's exact start
/// (#1708). A program of another boot, by its boot id, left nothing here;
/// one of this boot needs no boot time read; and a process's exact start
/// orders it against the program's ([`left_by_exactly`]). Tied ([`Left`])
/// only while the program runs as saved.
pub fn left_of_exactly(pid: u32, started: u64, exact: Exact) -> Left {
    let read = read_of(pid);
    if exact::other_boot(exact, read.exact) == Some(true) {
        return Left::default();
    }
    // One read, and a look after it: a program that ends between them has
    // gone, and what it left is looked for (#2533).
    let runs = signalable(pid);
    let gone = matches!(read.start, Start::Gone) || runs == Signalable::NoSuchProcess;
    let judged = (!gone).then(|| program_as_read(runs, read, started, exact));
    if judged.is_some_and(|j| !matches!(j, Saved::Ours | Saved::Unconfirmed)) {
        return Left::default();
    }
    // A program that runs as saved, or one of this boot by its id, is of
    // this boot, whatever the boot time reads after a clock step.
    let boot = if judged == Some(Saved::Ours) || exact::other_boot(exact, read.exact).is_some() {
        0
    } else {
        boot_time()
    };
    let found = looks::running_under(pid, |p| left_by_exactly(boot, started, exact, read_of(p)));
    let unsure = found.is_err();
    let mut left = found.unwrap_or_else(|looks::Unsure| vec![pid]);
    // Alive, its start unread just now: the program, as far
    // as can be told, and never a reason to start beside it.
    if judged == Some(Saved::Unconfirmed) {
        left.push(pid);
    }
    left.sort_unstable();
    left.dedup();
    Left {
        pids: left,
        tied: judged == Some(Saved::Ours),
        unsure,
    }
}

/// [`left_by`], with the program's exact start and the process's read:
/// where both carry exact starts, the process counts when it started no
/// earlier than the program (macOS's within the slack), the machine having
/// booted no later; otherwise as [`left_by`] says.
pub fn left_by_exactly(boot: u64, started: u64, exact: Exact, now: Read) -> bool {
    if matches!(now.start, Start::Gone) {
        return false;
    }
    match exact::no_earlier(exact, now.exact) {
        Some(later) => later && boot <= started.saturating_add(START_SLACK_SECS),
        None => left_by(boot, started, now.start),
    }
}

/// Whether a process that carries a program's session or group id, and
/// started at `start`, can be one it left, while the program runs or after:
/// the machine booted (at `boot`, 0 when unread, which passes) no later than
/// the program started at `started`, and the process started no earlier,
/// each within [`START_SLACK_SECS`]. A process whose start can't be read
/// may be one, so it counts, and a restart refuses rather than start beside
/// it. A later group of the same boot whose leader reused the pid still
/// passes.
pub const fn left_by(boot: u64, started: u64, start: Start) -> bool {
    let this_boot = boot <= started.saturating_add(START_SLACK_SECS);
    match start {
        Start::At(at) => this_boot && at.saturating_add(START_SLACK_SECS) >= started,
        Start::Unreadable => this_boot,
        Start::Gone => false,
    }
}

#[cfg(test)]
mod tests {
    use super::{alive, has_ancestor, members, own_start_secs, started_epoch_secs};
    use crate::fork_lock::Fork;
    use std::os::unix::process::CommandExt;

    /// #1582: what still runs of a program that leads its own group is found
    /// while it runs, never once its pid names a later process, and nothing
    /// once it has gone.
    #[test]
    fn what_a_program_left_is_found_but_never_a_later_process_of_its_pid() {
        let mut child = std::process::Command::new("sh")
            .args(["-c", "exec tail -f /dev/null"])
            .process_group(0)
            .fork_spawn()
            .expect("a child starts");
        let pid = child.id();
        let started = match super::start_of(pid) {
            super::Start::At(t) => t,
            other => panic!("premise: the child's start reads: {other:?}"),
        };
        assert_eq!(
            super::left_of(pid, started),
            vec![pid],
            "the program itself"
        );
        assert!(
            super::left_of(pid, started + super::START_SLACK_SECS + 1).is_empty(),
            "a later process given the pid is no program's"
        );
        let _ = child.kill();
        let _ = child.wait();
        assert!(
            super::left_of(pid, started).is_empty(),
            "nothing once it has gone"
        );
    }

    /// #1582: once the saved program has gone, its id may name an unrelated
    /// group: one whose leader took the pid after a reboot or a reuse, then
    /// exited. Only what the program could have left is counted: nothing when
    /// the machine booted after the program started, nothing that started
    /// before it, and still a survivor of the same boot started after it.
    #[test]
    fn a_reused_ids_orphaned_group_is_no_programs_but_its_own_survivor_is() {
        use std::io::BufRead;
        let mut leader = std::process::Command::new("sh")
            .args(["-c", "sleep 60 & echo $!; read _"])
            .process_group(0)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .fork_spawn()
            .expect("a leader starts");
        let pgid = leader.id();
        let leader_started = match super::start_of(pgid) {
            super::Start::At(t) => t,
            other => panic!("premise: the leader's start reads: {other:?}"),
        };
        let mut line = String::new();
        std::io::BufReader::new(leader.stdout.take().expect("piped"))
            .read_line(&mut line)
            .expect("the leader names its member");
        let member: u32 = line.trim().parse().expect("a pid");
        // The leader waits on its stdin until here, so its start is read
        // while it runs, never as the zombie it leaves.
        drop(leader.stdin.take());
        let _ = leader.wait();
        let member_started = match super::start_of(member) {
            super::Start::At(t) => t,
            other => panic!("premise: the member's start reads: {other:?}"),
        };
        let before_boot = super::left_of(pgid, 1_000_000_000);
        let after_member = super::left_of(pgid, member_started + 100);
        let same_boot = super::left_of(pgid, leader_started);
        if let Some(p) = rustix::process::Pid::from_raw(i32::try_from(pgid).unwrap()) {
            let _ = rustix::process::kill_process_group(p, rustix::process::Signal::KILL);
        }
        assert!(
            before_boot.is_empty(),
            "a program saved before this boot names its id's group now: {before_boot:?}"
        );
        assert!(
            after_member.is_empty(),
            "a process older than the program is counted as left by it: {after_member:?}"
        );
        assert_eq!(same_boot, vec![member], "its own survivor isn't found");
    }

    /// #2048: what runs under a program's ids is named only while the
    /// program itself runs as saved, by its start. Once its pid reads gone,
    /// what it left reads as a later group's would, one whose leader took
    /// its pid with a later start: both are counted, neither named. A
    /// program whose start can't be read just now is counted, not named.
    #[test]
    fn what_runs_is_named_only_while_the_program_itself_runs_as_saved() {
        use std::io::BufRead;
        let mut program = std::process::Command::new("sh")
            .args(["-c", "sleep 60 & echo $!; read _"])
            .process_group(0)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .fork_spawn()
            .expect("a program starts");
        let pid = program.id();
        let saved = crate::pane::jar::process_of(pid).expect("premise: the program's start reads");
        let mut line = String::new();
        std::io::BufReader::new(program.stdout.take().expect("piped"))
            .read_line(&mut line)
            .expect("the program names its member");
        let member: u32 = line.trim().parse().expect("a pid");
        let runs = super::left_of_exactly(pid, saved.started, saved.exact);
        super::READ_FAILS.set(Some(rustix::io::Errno::PERM.raw_os_error()));
        let unread = super::left_of_exactly(pid, saved.started, saved.exact);
        super::READ_FAILS.set(None);
        // The program waits on its stdin until here, so it runs as saved
        // for each read above, and is reaped, gone, for each below.
        drop(program.stdin.take());
        let _ = program.wait();
        let earlier = crate::pane::jar::process_of(std::process::id())
            .expect("premise: this test's start reads");
        let gone = super::left_of_exactly(pid, saved.started, saved.exact);
        let later = super::left_of_exactly(pid, earlier.started, earlier.exact);
        if let Some(p) = rustix::process::Pid::from_raw(i32::try_from(pid).unwrap()) {
            let _ = rustix::process::kill_process_group(p, rustix::process::Signal::KILL);
        }
        let mut both = vec![pid, member];
        both.sort_unstable();
        assert_eq!(runs.pids, both, "premise: the program and its member");
        assert_eq!(
            runs.named(),
            both.as_slice(),
            "while the program runs as saved, what runs under its ids isn't named: {runs:?}"
        );
        assert!(
            unread.pids.contains(&pid) && unread.named().is_empty(),
            "a program whose start can't be read is named, or not counted: {unread:?}"
        );
        for (left, what) in [
            (&gone, "its own member"),
            (&later, "a later group's member"),
        ] {
            assert_eq!(left.pids, vec![member], "{what} isn't counted");
            assert!(
                left.named().is_empty(),
                "once the program's pid reads gone, {what} is named: {left:?}"
            );
        }
    }

    /// A start and the time its process noted are by one clock only while the
    /// boot's kept start is the one read now, to the second.
    #[test]
    fn starts_hold_only_while_the_clock_is_as_it_was() {
        use super::clock_unmoved;
        assert!(clock_unmoved(1_000, 1_000));
        for now in [999, 1_001, 0] {
            assert!(!clock_unmoved(1_000, now), "set to {now}");
        }
        assert!(!clock_unmoved(0, 0), "neither is known");
    }

    /// The same as asked on Linux, of the boot's kept start.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_clock_step_parts_starts_from_what_a_process_notes() {
        for step in [0, -1, 1, 3_600, 0] {
            super::CLOCK_STEP.set(step);
            let hold = super::starts_hold();
            super::CLOCK_STEP.set(0);
            assert_eq!(hold, step == 0, "a step of {step} s");
        }
    }

    /// #1582: the bounds of what a gone program can have left, each within
    /// the slack a clock step allows.
    #[test]
    fn only_a_process_of_the_programs_boot_started_after_it_is_left_by_it() {
        use super::{START_SLACK_SECS as S, Start, left_by};
        let started = 1_000_000;
        assert!(left_by(started - 50, started, Start::At(started + 10)));
        assert!(left_by(started + S, started, Start::At(started)));
        assert!(!left_by(started + S + 1, started, Start::At(started + 10)));
        assert!(left_by(started - 50, started, Start::At(started - S)));
        assert!(!left_by(started - 50, started, Start::At(started - S - 1)));
        assert!(!left_by(started - 50, started, Start::Gone));
    }

    /// Under load a live process's start read as gone, about once in 20000
    /// reads: `sysinfo` drops a process whose path or arguments it can't
    /// read. A live process of this user's whose start read fails is never
    /// taken for gone, nor for another's, and a jar it names is held.
    #[test]
    fn a_live_process_whose_start_read_fails_is_never_taken_for_gone() {
        let me = std::process::id();
        let started = match super::start_of(me) {
            super::Start::At(t) => t,
            other => panic!("premise: this process's start reads: {other:?}"),
        };
        super::READ_FAILS.set(Some(rustix::io::Errno::AGAIN.raw_os_error()));
        let read = super::start_of(me);
        let judged = super::saved(me, started);
        let held = crate::pane::jar::runs(crate::pane::jar::JarProcess {
            pid: me,
            started,
            exact: super::Exact::NONE,
        });
        super::READ_FAILS.set(None);
        assert_ne!(read, super::Start::Gone, "a live process read as gone");
        assert!(
            !matches!(judged, super::Saved::Gone | super::Saved::NotOurs),
            "a live process of this user's judged {judged:?}"
        );
        assert!(held, "a jar a live process is, misread, isn't held");
    }

    /// #1697: a step of the wall clock, forward (NTP correcting a VM its host
    /// paused) or back (a clock set by hand), moves Linux's boot time by the
    /// step, and no process started again: a live jar's start reads as it
    /// did before the step, and the jar is still the one saved, never one
    /// gone to start beside.
    #[test]
    fn a_clock_step_moves_no_live_process_start() {
        use super::{CLOCK_STEP, Saved, Start, saved, start_of};
        let me = std::process::id();
        let started = match start_of(me) {
            Start::At(t) => t,
            other => panic!("premise: this process's start reads: {other:?}"),
        };
        for step in [30_143, -30_143] {
            CLOCK_STEP.set(step);
            let read = start_of(me);
            let judged = saved(me, started);
            let held = crate::pane::jar::runs(crate::pane::jar::JarProcess {
                pid: me,
                started,
                exact: super::Exact::NONE,
            });
            CLOCK_STEP.set(0);
            assert_eq!(
                read,
                Start::At(started),
                "a clock step of {step} s moved a start"
            );
            assert_eq!(
                judged,
                Saved::Ours,
                "a live jar, after a clock step of {step} s"
            );
            assert!(held, "a live jar isn't held after a clock step of {step} s");
        }
    }

    /// #1697, #1582: a program still runs after a step of the wall clock
    /// far past its start, forward (a machine with no real-time clock,
    /// booted at the epoch, that then sets its clock) or back: a restart
    /// sees it left running rather than booted after it, or gone.
    #[test]
    fn a_clock_step_leaves_a_running_program_counted_as_left() {
        let mut child = std::process::Command::new("sh")
            .args(["-c", "exec tail -f /dev/null"])
            .process_group(0)
            .fork_spawn()
            .expect("a child starts");
        let pid = child.id();
        let started = match super::start_of(pid) {
            super::Start::At(t) => t,
            other => panic!("premise: the child's start reads: {other:?}"),
        };
        let mut left = Vec::new();
        for step in [1_000_000_000, -1_000_000_000] {
            super::CLOCK_STEP.set(step);
            left.push((step, super::left_of(pid, started)));
            super::CLOCK_STEP.set(0);
        }
        let _ = child.kill();
        let _ = child.wait();
        for (step, left) in left {
            assert_eq!(
                left,
                vec![pid],
                "a running program, after a clock step of {step} s"
            );
        }
    }

    /// #1697: where the boot's start can't be kept, a start reads as
    /// unreadable, never as one a step could move. A gone jar still reads
    /// gone (its `/proc` entry is read first), a live one is held, and a
    /// restart beside what a gone program left refuses: its survivors count.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_boot_start_that_cant_be_kept_holds_rather_than_guesses() {
        use super::{KEEP_FAILS, Saved, Start, saved, start_of};
        use std::io::BufRead;
        let me = std::process::id();
        let started = match start_of(me) {
            Start::At(t) => t,
            other => panic!("premise: this process's start reads: {other:?}"),
        };
        let mut gone = std::process::Command::new("true")
            .fork_spawn()
            .expect("spawn true");
        let gone_pid = gone.id();
        let _ = gone.wait();
        let mut leader = std::process::Command::new("sh")
            .args(["-c", "sleep 60 & echo $!; read _"])
            .process_group(0)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .fork_spawn()
            .expect("a leader starts");
        let pgid = leader.id();
        let leader_started = match start_of(pgid) {
            Start::At(t) => t,
            other => panic!("premise: the leader's start reads: {other:?}"),
        };
        let mut line = String::new();
        std::io::BufReader::new(leader.stdout.take().expect("piped"))
            .read_line(&mut line)
            .expect("the leader names its member");
        let member: u32 = line.trim().parse().expect("a pid");
        // The leader waits on its stdin until here, so its start is read
        // while it runs, never as the zombie it leaves.
        drop(leader.stdin.take());
        let _ = leader.wait();

        KEEP_FAILS.set(true);
        let mine = (start_of(me), saved(me, started));
        let held = crate::pane::jar::runs(crate::pane::jar::JarProcess {
            pid: me,
            started,
            exact: super::Exact::NONE,
        });
        let gone_read = (start_of(gone_pid), saved(gone_pid, started));
        let gone_held = crate::pane::jar::runs(crate::pane::jar::JarProcess {
            pid: gone_pid,
            started,
            exact: super::Exact::NONE,
        });
        let own = super::started_epoch_secs(me);
        let left = super::left_of(pgid, leader_started);
        KEEP_FAILS.set(false);
        if let Some(p) = rustix::process::Pid::from_raw(i32::try_from(pgid).unwrap()) {
            let _ = rustix::process::kill_process_group(p, rustix::process::Signal::KILL);
        }

        assert_eq!(mine, (Start::Unreadable, Saved::Unconfirmed), "a live jar");
        assert!(held, "a live jar isn't held");
        assert_eq!(gone_read, (Start::Gone, Saved::Gone), "a gone jar");
        assert!(!gone_held, "a gone jar is held");
        assert_eq!(own, None, "a start made up for this spyc");
        assert_eq!(
            left,
            vec![member],
            "a gone program's survivor isn't counted"
        );
    }

    /// #1697: a process carrying a gone program's id whose start can't be
    /// read may be one it left, so it counts, unless the program was saved
    /// before this boot.
    #[test]
    fn a_process_whose_start_cant_be_read_counts_as_left() {
        use super::{START_SLACK_SECS as S, Start, left_by};
        let started = 1_000_000;
        assert!(left_by(started - 50, started, Start::Unreadable));
        assert!(left_by(0, started, Start::Unreadable));
        assert!(!left_by(started + S + 1, started, Start::Unreadable));
    }

    /// Only no such process is a process gone: any other failed read is a
    /// start unread, and a start of 0 is none.
    #[test]
    fn only_no_such_process_reads_as_gone() {
        use super::{Exact, Raw, Start};
        let start_from = |read| super::start_from(read).start;
        let secs = |secs| {
            Ok(Raw {
                secs,
                exact: Exact::NONE,
            })
        };
        let srch = rustix::io::Errno::SRCH.raw_os_error();
        assert_eq!(start_from(Err(srch)), Start::Gone);
        assert_eq!(
            start_from(Err(rustix::io::Errno::PERM.raw_os_error())),
            Start::Unreadable
        );
        assert_eq!(start_from(Err(0)), Start::Unreadable);
        assert_eq!(start_from(secs(Some(0))), Start::Unreadable);
        assert_eq!(start_from(secs(None)), Start::Unreadable);
        assert_eq!(start_from(secs(Some(42))), Start::At(42));
    }

    /// A process that has ended reads as gone at each step the kernel shows
    /// of it: a zombie (`Z`) of one thread, then, while its parent reaps it,
    /// dead (`X`) with none. One in `Z` with another thread is a program that
    /// runs on past its first thread's end (#1968), and is never gone.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_process_being_reaped_has_ended() {
        use super::{SHOWN_STAT, Saved, read_of, saved_exactly, stat_in_state};
        let me = std::process::id();
        let read = read_of(me);
        let super::Start::At(started) = read.start else {
            panic!("premise: this process's start reads: {read:?}");
        };
        for (state, threads, saved) in [
            ('S', 1, Saved::Ours),
            ('Z', 1, Saved::Gone),
            ('Z', 2, Saved::Ours),
            ('X', 0, Saved::Gone),
            ('x', 0, Saved::Gone),
        ] {
            SHOWN_STAT.set(Some((me, stat_in_state(me, state, threads))));
            let judged = saved_exactly(me, started, read.exact);
            SHOWN_STAT.set(None);
            assert_eq!(
                judged, saved,
                "a process in state {state}, {threads} threads"
            );
        }
    }

    /// A live program of this user's whose start can't be read just now (a
    /// `su` reads `EPERM`) is no program gone, so it is counted among what it
    /// left running: a restart beside it is refused.
    #[test]
    fn a_program_whose_start_cant_be_read_is_counted_as_left() {
        let mut child = std::process::Command::new("sh")
            .args(["-c", "exec tail -f /dev/null"])
            .process_group(0)
            .fork_spawn()
            .expect("a child starts");
        let pid = child.id();
        let started = match super::start_of(pid) {
            super::Start::At(t) => t,
            other => panic!("premise: the child's start reads: {other:?}"),
        };
        super::READ_FAILS.set(Some(rustix::io::Errno::PERM.raw_os_error()));
        let left = super::left_of(pid, started);
        super::READ_FAILS.set(None);
        let _ = child.kill();
        let _ = child.wait();
        assert_eq!(left, vec![pid], "a live program misread isn't counted");
    }

    /// #1352's premise: this user can read the start of any live process of
    /// theirs, a stopped one included, so a pid whose start can't be read is
    /// no spyc of theirs.
    #[test]
    fn this_users_live_and_stopped_processes_have_a_start_that_reads() {
        use rustix::process::{Pid, Signal, kill_process};
        assert!(matches!(
            super::start_of(std::process::id()),
            super::Start::At(_)
        ));
        let mut child = std::process::Command::new("sleep")
            .arg("30")
            .fork_spawn()
            .expect("sleep starts");
        let pid = Pid::from_raw(i32::try_from(child.id()).unwrap()).unwrap();
        assert!(
            matches!(super::start_of(child.id()), super::Start::At(_)),
            "a live process of this user's"
        );
        kill_process(pid, Signal::STOP).unwrap();
        let stopped = super::start_of(child.id());
        let _ = kill_process(pid, Signal::KILL);
        let _ = child.wait();
        assert!(
            matches!(stopped, super::Start::At(_)),
            "a stopped process of this user's: {stopped:?}"
        );
    }

    /// This process has a start time, it is in the past, and a pid no process
    /// holds has none.
    #[test]
    fn a_running_process_has_a_start_time() {
        let own = own_start_secs().expect("this process started");
        assert!(own <= crate::sysinfo::epoch_secs());
        assert_eq!(started_epoch_secs(std::process::id()), Some(own));
        let mut child = std::process::Command::new("true")
            .fork_spawn()
            .expect("spawn true");
        let pid = child.id();
        child.wait().expect("reap");
        assert_eq!(started_epoch_secs(pid), None);
    }

    /// #1352, #1697: no production line of spyc's (its crates included)
    /// calls `sysinfo`'s `start_time`, which says 0 for unreadable and, on
    /// Linux, counts from the boot time as it reads now, which a clock step
    /// moves: every start is [`super::start_of`]'s. Nor does any read the boot
    /// time but [`super::read_boot_time`], which only keeps Linux's boot start
    /// and is macOS's boot time. Fails closed: it must have read `start_of`.
    #[test]
    fn no_start_or_boot_time_is_read_but_start_ofs() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut starts = Vec::new();
        let mut boots = Vec::new();
        let mut read_start_of = false;
        for path in crate::guard_support::repo_files(root, &["rs"]) {
            let test_file = path.split('/').any(|part| {
                let stem = part.strip_suffix(".rs").unwrap_or(part);
                stem == "tests" || stem.ends_with("_tests")
            });
            if !(path.starts_with("src/") || path.starts_with("crates/")) || test_file {
                continue;
            }
            let text = std::fs::read_to_string(root.join(&path)).expect("read a source file");
            for line in crate::guard_support::production_half(&text).lines() {
                let code = line.split("//").next().unwrap_or("");
                read_start_of |= path == "src/proc_group.rs" && code.contains("pub fn start_of(");
                if code.contains("start_time") {
                    starts.push((path.clone(), line.trim().to_string()));
                }
                if code.contains("boot_time") && code.contains("System") {
                    boots.push((path.clone(), line.trim().to_string()));
                }
            }
        }
        assert!(read_start_of, "the guard never read `start_of`");
        assert_eq!(
            starts,
            Vec::<(String, String)>::new(),
            "a start time read from sysinfo: its 0 means unreadable, and a clock step moves it"
        );
        assert_eq!(
            boots,
            [(
                "src/proc_group.rs".to_string(),
                "let boot = sysinfo_crate::System::boot_time();".to_string()
            )],
            "the boot time read outside `read_boot_time`: on Linux a clock step moves it"
        );
    }

    /// An argv that reads empty is read again: the process may be mid-`exec`,
    /// its argv there a moment later (#1733).
    #[test]
    fn an_argv_read_empty_once_is_read_again() {
        let me = std::process::id();
        let read = super::commands(&[me]);
        let argv: Vec<String> = std::env::args().collect();
        assert_eq!(read, [(me, Some(argv.join(" ")))], "premise");
        super::ARGV_UNREAD.set(1);
        assert_eq!(super::commands(&[me]), read);
    }

    /// A process whose argv never reads is named with that said, and the
    /// reads are counted, never waited on (#1733).
    #[test]
    fn an_argv_that_never_reads_is_said_to_be_unread() {
        let me = std::process::id();
        super::ARGV_UNREAD.set(u32::MAX);
        let read = super::commands(&[me]);
        super::ARGV_UNREAD.set(0);
        let said = read[0].1.as_deref().expect("this process, named");
        assert!(said.ends_with(" (arguments unread)"), "{said}");
    }

    /// A process started in a group of its own is that group's member, named
    /// for what it runs, and stops being alive once it is gone.
    #[test]
    fn a_group_lists_the_process_it_runs() {
        let mut child = std::process::Command::new("sleep")
            .arg("30")
            .process_group(0)
            .fork_spawn()
            .expect("spawn sleep");
        let pid = child.id();
        // `spawn` returns once the child's exec is past its point of no
        // return (a vfork's parent is let go there), and the kernel may still
        // be loading `sleep`: its name is set by then, its argv only once
        // loaded, and `/proc/<pid>/cmdline` reads empty until it is (#1728).
        // So the test waits for the argv, as a later read of spyc's sees it.
        let listed = || members(pid).into_iter().find(|m| m.pid == pid);
        let read = |what: &str| {
            std::fs::read(format!("/proc/{pid}/{what}"))
                .map(|b| String::from_utf8_lossy(&b).replace('\0', " "))
        };
        crate::patience::until_seen(
            "the child listed in its own group, running sleep",
            std::time::Duration::from_millis(10),
            || listed().is_some_and(|m| m.argv.first().is_some_and(|a| a.ends_with("sleep"))),
            || {
                format!(
                    "members {:?}; cmdline {:?}; stat {:?}",
                    members(pid),
                    read("cmdline"),
                    read("stat")
                )
            },
        );
        let me = listed().expect("the child, just listed");
        assert!(me.started_epoch_secs > 0);
        assert!(alive(pid));
        child.kill().expect("kill");
        child.wait().expect("reap");
        assert!(!alive(pid));
        assert!(members(pid).is_empty(), "the group is gone");
    }

    /// The walk climbs parents: a child's ancestors include this test
    /// process, and a predicate nothing matches is never satisfied.
    #[test]
    fn a_process_has_its_parent_as_an_ancestor() {
        let mut child = std::process::Command::new("sleep")
            .arg("30")
            .fork_spawn()
            .expect("spawn sleep");
        let me = std::process::id();
        assert!(has_ancestor(child.id(), |pid, _| pid == me));
        assert!(!has_ancestor(child.id(), |_, argv| argv
            .iter()
            .any(|a| a == "no-such-marker")));
        child.kill().expect("kill");
        child.wait().expect("reap");
    }

    /// A process below one running as codex's shared daemon finds it: the
    /// shape `spyc --report-status` and `spyc --mcp` see when the daemon runs
    /// a session's hooks and MCP servers.
    #[test]
    fn a_process_under_a_daemon_shaped_parent_finds_it() {
        let mut daemon = std::process::Command::new("sh")
            .args([
                "-c",
                "sleep 30; :",
                "codex",
                "app-server",
                "--managed-daemon",
            ])
            .process_group(0)
            .fork_spawn()
            .expect("spawn sh");
        let group = daemon.id();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        let sleeper = loop {
            if let Some(m) = members(group).into_iter().find(|m| m.pid != group) {
                break m.pid;
            }
            assert!(std::time::Instant::now() < deadline, "sleep never started");
            std::thread::sleep(std::time::Duration::from_millis(20));
        };
        assert!(has_ancestor(sleeper, |_, argv| {
            crate::agent::is_codex_shared_daemon(argv)
        }));
        daemon.kill().expect("kill");
        daemon.wait().expect("reap");
        let _ = std::process::Command::new("kill")
            .arg(sleeper.to_string())
            .fork_status();
    }
}
