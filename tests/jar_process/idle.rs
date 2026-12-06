//! An idle jar sleeps (issue #1425, review finding B4): each of its threads
//! waits on what it waits for, with no timer, or with a timeout set by a
//! deadline that can be named, a second or more away. Read on Linux from
//! `/proc/PID/task/*/syscall`, the system call each thread waits in and its
//! arguments, and from `/proc/PID/mem`, the timeout a `ppoll` was given.

use super::*;

/// One thread's wait: its name, the system call it waits in, and when that
/// call ends by itself.
#[derive(Debug)]
struct Wait {
    #[expect(
        dead_code,
        reason = "read only through `Debug`, in the failure message"
    )]
    thread: String,
    call: &'static str,
    /// Whether the call ends by itself after a time.
    timed: bool,
    /// A `ppoll`'s timeout, as the thread asked for it.
    timeout: Option<Duration>,
}

impl Wait {
    /// A wait on an event, or on a deadline a second or more away: a
    /// deadline a jar can name (its look at its socket's path, an owner's
    /// lease), never a tick.
    fn sleeps(&self) -> bool {
        !self.timed
            || (self.call == "ppoll" && self.timeout.is_some_and(|t| t >= Duration::from_secs(1)))
    }
}

/// The system calls a thread may wait in, by number, and whether this one
/// has a timeout: `args` are the call's six arguments.
fn wait_of(nr: u64, args: &[u64]) -> (&'static str, bool) {
    #[cfg(target_arch = "aarch64")]
    const CALLS: [(u64, &str); 8] = [
        (73, "ppoll"),
        (98, "futex"),
        (95, "waitid"),
        (260, "wait4"),
        (115, "clock_nanosleep"),
        (101, "nanosleep"),
        (63, "read"),
        (72, "pselect6"),
    ];
    #[cfg(target_arch = "x86_64")]
    const CALLS: [(u64, &str); 9] = [
        (7, "poll"),
        (271, "ppoll"),
        (202, "futex"),
        (247, "waitid"),
        (61, "wait4"),
        (230, "clock_nanosleep"),
        (35, "nanosleep"),
        (0, "read"),
        (270, "pselect6"),
    ];
    let call = CALLS
        .iter()
        .find(|(n, _)| *n == nr)
        .map_or("another", |(_, c)| *c);
    let arg = |i: usize| args.get(i).copied().unwrap_or(0);
    let timed = match call {
        // The timeout's address, or none.
        "ppoll" | "pselect6" => arg(2) != 0 || (call == "pselect6" && arg(4) != 0),
        // A timeout in milliseconds, negative for none.
        "poll" => (arg(2) as u32).cast_signed() >= 0,
        // FUTEX_WAIT(_BITSET)'s timeout is its fourth argument.
        "futex" => arg(3) != 0,
        "clock_nanosleep" | "nanosleep" | "another" => true,
        _ => false,
    };
    (call, timed)
}

/// The `timespec` at `address` in process `pid`'s memory.
fn timespec_at(pid: u32, address: u64) -> Option<Duration> {
    use std::io::{Seek, SeekFrom};
    let mut mem = std::fs::File::open(format!("/proc/{pid}/mem")).ok()?;
    mem.seek(SeekFrom::Start(address)).ok()?;
    let mut raw = [0u8; 16];
    mem.read_exact(&mut raw).ok()?;
    let secs = u64::from_ne_bytes(raw[..8].try_into().ok()?);
    let nanos = u32::try_from(u64::from_ne_bytes(raw[8..].try_into().ok()?)).ok()?;
    Some(Duration::new(secs, nanos))
}

/// Every thread of process `pid` and its wait, once all of them are in one.
fn waits(pid: u32) -> Option<Vec<Wait>> {
    let mut all = Vec::new();
    for task in std::fs::read_dir(format!("/proc/{pid}/task")).ok()? {
        let task = task.ok()?.path();
        let thread = std::fs::read_to_string(task.join("comm"))
            .ok()?
            .trim()
            .to_string();
        let line = std::fs::read_to_string(task.join("syscall")).ok()?;
        let mut fields = line.split_whitespace();
        let nr: u64 = fields.next()?.parse().ok()?;
        let args: Vec<u64> = fields
            .take(6)
            .filter_map(|a| u64::from_str_radix(a.trim_start_matches("0x"), 16).ok())
            .collect();
        let (call, timed) = wait_of(nr, &args);
        let timeout = (call == "ppoll" && timed)
            .then(|| timespec_at(pid, args[2]))
            .flatten();
        all.push(Wait {
            thread,
            call,
            timed,
            timeout,
        });
    }
    Some(all)
}

/// The waits of an idle jar's threads that don't sleep: none, once every
/// thread sleeps. A wait on a deadline that has nearly come, read in its
/// last second, is read again once it has been set anew; a tick never is.
fn timers(jar: &Jar) -> Vec<Wait> {
    let pid = jar.process.id();
    let mut patience = Patience::new("every thread of the jar to wait on an event");
    let mut last = None;
    loop {
        if let Some(all) = waits(pid) {
            assert!(
                all.len() >= 5,
                "premise: the jar's threads were read: {all:?}"
            );
            let awake: Vec<Wait> = all.into_iter().filter(|w| !w.sleeps()).collect();
            if awake.is_empty() {
                return awake;
            }
            last = Some(awake);
        }
        if patience.over() {
            return last.expect("premise: the jar's threads were read");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Issue #1425: an idle jar with no owner sets no timer: every thread waits
/// on an event, the acceptor until its next look at its socket's path, a
/// minute off.
#[test]
fn an_idle_jar_with_no_owner_sets_no_timer() {
    let jar = Jar::start(&[], &sh(&test_programs::says_then_idles("idle")));
    // Read once it answers: a jar answers only from its accept loop, which
    // runs once every thread of its has started (#1491).
    describe_within(&jar.socket).expect("the jar answers");
    let found = timers(&jar);
    assert!(
        found.is_empty(),
        "threads of an idle jar wait on a timer: {found:?}"
    );
}

/// Issue #1425: an idle jar with an owner wakes only for its owner: the
/// owner's reader waits until its owner's deadline, which a ping moves.
#[test]
fn an_idle_jar_with_an_owner_waits_only_on_its_owners_deadline() {
    let mut jar = Jar::start(&[], &sh(&test_programs::says_then_idles("idle")));
    let owner = jar.connect(Role::Owner);
    owner.send(&Msg::Replay { from: 0 }).expect("replay");
    let found = timers(&jar);
    assert!(
        found.is_empty(),
        "threads of an idle jar wait on a timer: {found:?}"
    );
    drop(owner);
}
