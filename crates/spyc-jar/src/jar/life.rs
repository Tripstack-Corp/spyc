//! The program's life in the jar: its output into the log, its exit, the
//! linger that ends it when no owner comes back, and the signals an owner sends
//! it.

use std::fs::File;
use std::io::Read;
use std::sync::atomic::Ordering;
use std::sync::{Arc, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use rustix::process::{Pid, WaitOptions};

use super::{PTY_READ, Shared, Who, Woke, readable, wait_for};
use crate::proto::JarSignal;
use crate::record::Ended;
use crate::state::{Event, State};

/// How long a program has to end on `SIGHUP` before it gets `SIGKILL`.
const END_GRACE: Duration = Duration::from_secs(2);
/// How often the end looks for the program's exit.
const END_POLL: Duration = Duration::from_millis(20);

/// How long a jar with a finite linger waits for its first owner: the spyc
/// that spawned it connects within milliseconds.
const FIRST_OWNER_GRACE: Duration = Duration::from_secs(10);

/// End the jar, having started nothing, when no owner has come within `wait`.
/// Under the state's lock, so an owner being welcomed either started the
/// program first or finds no jar.
pub(super) fn await_first_owner(shared: &Shared, wait: Duration) {
    thread::sleep(wait);
    let st = shared.lock();
    if shared.child_pid() == 0 && st.owner.is_none() {
        super::end::end(&shared.cfg.socket, 0, "no first owner came");
    }
}

/// Answer the program's detach (`super::Drain`) once the PTY is empty: here,
/// between reads, everything the pump has read is in the log.
fn answer_drain(shared: &Shared, st: &MutexGuard<'_, State>, reader: &File) {
    let mut drain = shared.drain();
    if drain.answered < drain.asked && !readable(reader, Duration::ZERO) {
        drain.answered = drain.asked;
        drain.head = st.log.head;
        drop(drain);
        shared.wake_held(st);
    }
}

/// Copy the program's output into the log, pausing while a live owner is a
/// window behind.
pub(super) fn pump_pty(shared: &Shared, mut reader: File) {
    // The window is checked before each read, so a live owner can be a
    // window plus one read behind: keep reads small.
    let mut buf = vec![0u8; PTY_READ];
    let mut kitty = super::kitty::KittyKeys::default();
    loop {
        if shared.upgrading() {
            shared.park(Who::Pty);
            continue;
        }
        let st = shared.lock();
        answer_drain(shared, &st, &reader);
        let unread = st.log.head - st.acked;
        let full = if st.owner.is_some() {
            unread >= shared.cfg.window
        } else {
            // The next read must fit in the ring beside all that's unread.
            shared.cfg.blocks_when_full() && unread + PTY_READ as u64 > shared.cfg.ring_cap as u64
        };
        if full {
            // Looked at under the lock the upgrade's wake takes; an ack, the
            // owner's going and a park each wake it.
            if !shared.upgrading() {
                drop(shared.cv.wait(st).unwrap_or_else(PoisonError::into_inner));
            }
            continue;
        }
        // An exit with nothing left to read ends the output, as end-of-file
        // would: on Linux a process the program left in a group of its own
        // keeps the terminal open, and end-of-file never comes while it runs.
        // SPYC-TRAP(jar-exit-without-eof): the exit is sent once the program
        // is reaped and the PTY is empty, never only at end-of-file.
        if st.exit.is_some() && !readable(&reader, Duration::ZERO) {
            break;
        }
        drop(st);
        // Until the program prints, a park, or the pump's own bell: the
        // program's exit, or a detach waiting for its answer, each looked at
        // above once the bell is quiet again.
        let woke = wait_for(
            &reader,
            rustix::event::PollFlags::IN,
            &[&shared.park_bell, &shared.pump_bell],
            None,
        );
        if woke != Woke::Ready {
            shared.pump_bell.hush();
            continue;
        }
        let n = match reader.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted
                ) =>
            {
                continue;
            }
            Err(_) => break,
        };
        let mut st = shared.lock();
        // A job's start shows as output, or as an owner's question.
        read_foreground(shared, &mut st);
        // Who turned the kitty keyboard flags on: the group in front as the
        // jar read them.
        kitty.read(&buf[..n], st.fg);
        kitty.note(&mut st.info);
        let (at, acked) = (st.log.head, st.acked);
        st.log.make_room(n, acked);
        st.log.push(Event::Out(at, buf[..n].to_vec()));
        if let Some(keep) = st.snapshots.iter().map(|s| s.offset).min() {
            st.log.trim(keep);
        }
        drop(st);
        shared.wake();
        // Between two reads: all it has read is in the log.
        crate::pause::at_once_ready("output-logged");
    }
    let mut st = shared.lock();
    st.pty_eof = true;
    shared.pty_done.store(true, Ordering::SeqCst);
    shared.wake_held(&st);
    drop(st);
    shared.wake_parked();
}

/// Record the program's exit, waiting for it with no timer (issue #1425),
/// but for a look now and then while macOS says it is stopped.
/// While it waits it holds nothing an upgrade carries, so it counts as
/// parked; an exit that comes while an upgrade runs is left unreaped, for
/// the new image, which keeps the pid and its children across the `exec`.
///
/// How the program ended is read without reaping it. Its exit is kept and
/// it is reaped under one hold of the state's lock, so a sender that holds
/// the lock and finds no exit has the program's own pid, the program running
/// or a zombie (issue #2083). Only an end is one: asked for an end alone,
/// macOS's `waitid` answers for a stopped program too, which may go on, or be
/// killed, and is waited for still.
pub(super) fn wait_child(shared: &Shared) {
    // A program held for its first owner has no pid yet: its start wakes
    // this.
    drop(
        shared
            .cv
            .wait_while(shared.lock(), |_| shared.child_pid() == 0)
            .unwrap_or_else(PoisonError::into_inner),
    );
    let pid = i32::try_from(shared.child_pid())
        .ok()
        .and_then(Pid::from_raw);
    let raw = pid.map_or(0, |p| p.as_raw_nonzero().get());
    shared.parked().insert(Who::Waiter);
    shared.wake_parked();
    reap_first_if_asked(pid);
    // Returns at the exit, leaving it to be reaped, and never at a stop.
    let seen = pid
        .map_or(Err(rustix::io::Errno::CHILD), crate::child_end::wait)
        .map(|status| Ended::from(&status));
    {
        let mut parked = shared.parked();
        while shared.upgrading() {
            parked = shared
                .park_cv
                .wait(parked)
                .unwrap_or_else(PoisonError::into_inner);
        }
        parked.remove(&Who::Waiter);
    }
    let (exit, how, kind) = match seen {
        Ok(ended) => {
            let line = crate::record::program_ended(raw, ended);
            (kept(ended), line, crate::record::Kind::ProgramEnd)
        }
        // How the program ended is unknown, and the exit kept for it
        // made up: the jar failed to learn it.
        Err(e) => {
            let line = format!("its program, pid {raw}, couldn't be reaped: {e}");
            ((-1, false), line, crate::record::Kind::Failure)
        }
    };
    // Before the exit is kept, so whoever sees the exit finds the line.
    crate::record::note(&shared.cfg.socket, kind, &how);
    // The record written, the exit not yet kept.
    crate::pause::at("program-noted");
    let mut st = shared.lock();
    st.exit = Some(exit);
    // SPYC-TRAP(jar-pid-held-until-exit-kept): reaped here, under the lock
    // the exit is kept under, never before: a reaped pid is anyone's, and a
    // signal goes to it while no exit is kept.
    if pid.is_some() {
        // At once: `waitid` has seen it end.
        let _ = rustix::process::waitpid(pid, WaitOptions::NOHANG);
    }
    shared.waiter_done.store(true, Ordering::SeqCst);
    shared.wake_held(&st);
    drop(st);
    shared.wake_parked();
    shared.pump_bell.ring();
}

/// A debug build reaps the program here, its exit thrown away, when
/// `SPYC_JAR_REAP_FAULT` is set, so the jar's own wait finds no child
/// (`ECHILD`) and the jar can't learn how its program ended.
#[cfg(debug_assertions)]
fn reap_first_if_asked(pid: Option<Pid>) {
    if pid.is_some() && crate::knobs::var_os("SPYC_JAR_REAP_FAULT").is_some() {
        let _ = rustix::process::waitpid(pid, WaitOptions::empty());
    }
}

#[cfg(not(debug_assertions))]
const fn reap_first_if_asked(_: Option<Pid>) {}

/// How the program ended, as the jar keeps it: its code, or the signal
/// that ended it.
const fn kept(ended: Ended) -> (i32, bool) {
    match ended {
        Ended::Code(code) => (code, false),
        // As the frozen `exited` fixture has it: the code is the signal's
        // number.
        Ended::Signal { number, .. } => (number, true),
        Ended::Other(_) => (-1, false),
    }
}

/// End the jar once its program has ended and the exit was collected, or
/// nobody came back for it within the linger time.
///
/// That time runs from the later of the exit and the owner's going: a program
/// that ends long after spyc crashed keeps its exit and its last output for the
/// spyc that comes back.
pub(super) fn reap(shared: &Shared) {
    // When this thread first saw the exit: an upgrade starts the hold again.
    let mut exited_at: Option<Instant> = None;
    let mut st = shared.lock();
    loop {
        read_foreground(shared, &mut st);
        // A program held for its first owner has nothing to end: its wait is
        // the start's hold, and ending it here would spin, the pid being 0.
        if st.exit.is_none()
            && shared.child_pid() != 0
            && !shared.upgrading()
            && lingered(shared, &st)
        {
            drop(st);
            end_program(shared);
            st = shared.lock();
            continue;
        }
        if st.exit.is_some() && !shared.upgrading() {
            let exited = *exited_at.get_or_insert_with(Instant::now);
            let alone_too_long = st
                .ownerless_since
                .is_some_and(|t| t.max(exited).elapsed() >= shared.cfg.linger_after_exit);
            if st.exit_acked || alone_too_long {
                super::end::end(&shared.cfg.socket, 0, "its program ended");
            }
        }
        // Until something changes, or the next linger runs out: no timer
        // of its own (issue #1425).
        st = match next_deadline(shared, &st, exited_at) {
            Some(at) => {
                shared
                    .cv
                    .wait_timeout(
                        st,
                        at.saturating_duration_since(Instant::now())
                            .max(crate::limits::SHORTEST_WAIT),
                    )
                    .unwrap_or_else(PoisonError::into_inner)
                    .0
            }
            None => shared.cv.wait(st).unwrap_or_else(PoisonError::into_inner),
        };
    }
}

/// When the reaper next has something to end: the program's linger with no
/// owner, or its exit's; `None` when no clock runs.
fn next_deadline(shared: &Shared, st: &State, exited_at: Option<Instant>) -> Option<Instant> {
    if shared.upgrading() {
        return None;
    }
    if st.exit.is_none() {
        let (linger, since) = (shared.cfg.linger?, st.ownerless_since?);
        if shared.child_pid() == 0 {
            return None;
        }
        let allowed = if st.had_owner {
            linger
        } else {
            linger.max(FIRST_OWNER_GRACE)
        };
        return since.checked_add(allowed);
    }
    let since = st.ownerless_since?;
    since
        .max(exited_at.unwrap_or(since))
        .checked_add(shared.cfg.linger_after_exit)
}

/// Tell the tab, in its PTY, when the program started as `pid` still hasn't
/// started after the start notice's bound (#1473): its helper,
/// `spyc-jar pty-child`, leads a session of its own before anything else, so
/// a `pid` that leads none hasn't run a line of it, and on macOS a new
/// executable's first run can wait on the system's check of it. The line goes
/// to the PTY's slave, as the program's own output would, and every owner
/// reads it in the log; nothing waits on it, and the jar waits on for the
/// program. One wait, a `poll` of no descriptor, then the thread ends.
///
/// The line is decided under the state's lock, the one the PTY pump takes to
/// log what it reads: it isn't written once the program's exit is recorded
/// (its pid may be another process's by now), nor once anything has been
/// read from the PTY since the program was started at `head` (the program
/// has started, and the line would land among its output). Only bytes the
/// program writes between that look and the line's write, still unread, can
/// come before it.
// SPYC-TRAP(jar-start-told-never-concluded): a slow start is reported, never
// taken for a failed one; nothing ends the program or its tab on this clock.
pub(super) fn watch_start(shared: &Arc<Shared>, pid: u32, head: u64) {
    let Some(slave) = rustix::pty::ptsname(&shared.master, Vec::new())
        .ok()
        .and_then(|name| name.into_string().ok())
        .map(std::path::PathBuf::from)
    else {
        return;
    };
    let shared = Arc::clone(shared);
    let _ = crate::threads::start("jar-start-watch", move || {
        let after = crate::pty::start_notice_after();
        let until = Instant::now() + after;
        loop {
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break;
            }
            let ts = rustix::event::Timespec {
                tv_sec: i64::try_from(left.as_secs()).unwrap_or(i64::MAX),
                tv_nsec: i64::from(left.subsec_nanos()),
            };
            let _ = rustix::event::poll(&mut [], Some(&ts));
        }
        let Some(p) = i32::try_from(pid).ok().and_then(Pid::from_raw) else {
            return;
        };
        if crate::process::session_of(p).is_none_or(|sid| sid == p.as_raw_nonzero().get()) {
            return;
        }
        // Found not started, the line not yet written.
        crate::pause::at("start-checked");
        let st = shared.lock();
        if st.exit.is_none() && st.log.head == head {
            write_start_notice(&slave, after);
        }
        drop(st);
        // Done with the start.
        crate::pause::at("start-watched");
    });
}

/// Write the start notice to the PTY's slave at `slave`, without waiting:
/// one the program's side can't take now is left unwritten.
fn write_start_notice(slave: &std::path::Path, after: Duration) {
    use std::io::Write as _;
    use std::os::unix::fs::OpenOptionsExt as _;
    let flags = rustix::fs::OFlags::NOCTTY | rustix::fs::OFlags::NONBLOCK;
    if let Ok(mut tty) = std::fs::OpenOptions::new()
        .write(true)
        .custom_flags(i32::try_from(flags.bits()).unwrap_or(0))
        .open(slave)
    {
        let _ = tty
            .write_all(crate::pty::start_notice(after.as_secs(), "spyc-jar pty-child").as_bytes());
    }
}

/// The PTY's foreground process group, read here because only the master's
/// holder can, and the writers woken when it changed.
pub(super) fn read_foreground(shared: &Shared, st: &mut MutexGuard<'_, State>) {
    let fg = rustix::termios::tcgetpgrp(&shared.master)
        .ok()
        .and_then(|p| u32::try_from(p.as_raw_nonzero().get()).ok())
        .unwrap_or(0);
    if fg != st.fg {
        st.fg = fg;
        shared.wake_held(st);
    }
}

/// Whether the program has been without an owner for longer than its linger
/// policy allows.
fn lingered(shared: &Shared, st: &State) -> bool {
    let (Some(linger), Some(since)) = (shared.cfg.linger, st.ownerless_since) else {
        return false;
    };
    let allowed = if st.had_owner {
        linger
    } else {
        linger.max(FIRST_OWNER_GRACE)
    };
    since.elapsed() >= allowed
}

/// End the program as closing its terminal would: `SIGHUP` to its process
/// group, then `SIGKILL` if it hasn't gone within two seconds. The reaper ends
/// the jar once the exit is recorded, no owner being there to collect it.
/// Each signal goes under the state's lock, and only while no exit is kept,
/// so the pid is still the program's (issue #2083).
pub(super) fn end_program(shared: &Shared) {
    use rustix::process::Signal;
    let Some(pid) = i32::try_from(shared.child_pid())
        .ok()
        .and_then(Pid::from_raw)
    else {
        return;
    };
    // Nothing sent, and nothing looked at under the lock.
    crate::pause::at("end-begins");
    let st = shared.lock();
    if st.exit.is_none() {
        signal_group(&st, pid, Some(pid), Signal::HUP);
    }
    drop(st);
    let until = Instant::now() + END_GRACE;
    while shared.lock().exit.is_none() && Instant::now() < until {
        thread::sleep(END_POLL);
    }
    // Looked at the exit, the kill not yet sent.
    crate::pause::at("end-kills");
    let mut st = shared.lock();
    if st.exit.is_none() {
        signal_group(&st, pid, Some(pid), Signal::KILL);
    }
    // No owner will come for the exit: don't linger for one.
    st.exit_acked = true;
}

/// What became of a signal an owner sent ([`deliver_for`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Sent {
    Yes,
    /// The program has ended, and nothing it left holds its terminal.
    NoneLeft,
    /// Its connection no longer holds the lease.
    NotOwner,
}

/// Deliver owner `id`'s `signal`, while `id` holds the lease: looked at
/// under the state's lock, which is held while the signal goes, so an owner
/// let go meanwhile by another thread sends nothing.
///
/// Once the program has ended, the signal goes to what it left on its
/// terminal: every process group of the program's session that holds the PTY's
/// slave, so never a stranger's, even had the program's pid been taken again;
/// Linux only, as macOS revokes a terminal whose session leader has gone. Those
/// groups are read from `/proc` before the state's lock, which no file-system
/// read is made under.
pub(super) fn deliver_for(shared: &Shared, id: u64, signal: i32) -> Sent {
    let exited = shared.lock().exit.is_some();
    // Looked at the exit, the state's lock not yet taken again.
    crate::pause::at("signal-looked");
    let left = exited.then(|| leftover_groups(shared));
    let st = shared.lock();
    if st.owner != Some(id) {
        return Sent::NotOwner;
    }
    let sent = match left {
        // The program ended after the look: what it left wasn't read, and its
        // pid may be another process's by now, so nothing is sent.
        None if st.exit.is_some() => Sent::NoneLeft,
        Some(groups) if st.exit.is_some() => match JarSignal::from_wire(signal).map(as_signal) {
            Some(sig) if !groups.is_empty() => {
                for group in &groups {
                    signal_group(&st, *group, None, sig);
                }
                Sent::Yes
            }
            _ => Sent::NoneLeft,
        },
        _ => {
            deliver(shared, &st, signal);
            Sent::Yes
        }
    };
    drop(st);
    sent
}

/// The process groups of the program's session holding the PTY's slave.
#[cfg(target_os = "linux")]
fn leftover_groups(shared: &Shared) -> Vec<Pid> {
    let Some(session) = i32::try_from(shared.child_pid())
        .ok()
        .and_then(Pid::from_raw)
    else {
        return Vec::new();
    };
    let Ok(slave) = rustix::pty::ptsname(&shared.master, Vec::new()) else {
        return Vec::new();
    };
    let slave = std::path::PathBuf::from(
        <std::ffi::OsStr as std::os::unix::ffi::OsStrExt>::from_bytes(slave.as_bytes()),
    );
    let mut groups = Vec::new();
    let Ok(procs) = std::fs::read_dir("/proc") else {
        return groups;
    };
    for entry in procs.flatten() {
        // A process's own directory, named by its pid.
        if entry
            .file_name()
            .to_str()
            .and_then(|n| n.parse::<i32>().ok())
            .is_none()
        {
            continue;
        }
        // Read from `/proc`, never asked of the kernel by pid: `getsid` and
        // `getpgid` answer 0 for a kernel thread, which no `Pid` can hold.
        let Some((group, sid)) = std::fs::read_to_string(entry.path().join("stat"))
            .ok()
            .and_then(|stat| group_and_session(&stat))
        else {
            continue;
        };
        if sid != session.as_raw_nonzero().get() {
            continue;
        }
        let holds = std::fs::read_dir(entry.path().join("fd")).is_ok_and(|fds| {
            fds.flatten()
                .any(|fd| std::fs::read_link(fd.path()).is_ok_and(|p| p == slave))
        });
        if holds
            && let Some(group) = Pid::from_raw(group)
            && !groups.contains(&group)
        {
            groups.push(group);
        }
    }
    groups
}

/// A process's group and session from its `/proc/PID/stat` line, read after
/// the last `)`, since its name may hold any bytes.
#[cfg(target_os = "linux")]
fn group_and_session(stat: &str) -> Option<(i32, i32)> {
    let mut fields = stat.get(stat.rfind(')')? + 1..)?.split_whitespace();
    // State, parent, group, session.
    let group = fields.nth(2)?.parse().ok()?;
    let session = fields.next()?.parse().ok()?;
    Some((group, session))
}

#[cfg(not(target_os = "linux"))]
const fn leftover_groups(_: &Shared) -> Vec<Pid> {
    Vec::new()
}

/// The signal a wire number names.
const fn as_signal(which: JarSignal) -> rustix::process::Signal {
    use rustix::process::Signal;
    match which {
        JarSignal::Interrupt => Signal::INT,
        JarSignal::Terminate => Signal::TERM,
        JarSignal::Kill => Signal::KILL,
        JarSignal::Stop => Signal::STOP,
        JarSignal::Continue => Signal::CONT,
        JarSignal::Hangup => Signal::HUP,
    }
}

/// Deliver an owner's `signal` to the program. Most go to the program's
/// process group. An interrupt goes to the PTY's foreground process group,
/// as the terminal's own `^C` would: a job the program's shell runs apart,
/// a raw-mode reader among them, is the one interrupted. A kill goes to
/// both, so a job that ignores its shell's hangup doesn't outlive it.
///
/// A stop goes to both too (#2789), the program's first, and the other only
/// once that has stopped: a shell that saw its job stop would act on it, and
/// go past `a` in `a && b`. A continue goes the other way round, so the shell
/// wakes to a job that runs. The foreground group is read from the PTY, which
/// only this jar holds, so it is always one of the program's session, never a
/// stranger's.
fn deliver(shared: &Shared, held: &MutexGuard<'_, State>, signal: i32) {
    let Some(which) = JarSignal::from_wire(signal) else {
        return;
    };
    let sig = as_signal(which);
    let program = i32::try_from(shared.child_pid())
        .ok()
        .and_then(Pid::from_raw);
    if which == JarSignal::Stop
        && let Some(program) = program
    {
        signal_group(held, program, Some(program), sig);
        crate::child_end::see_stopped(program);
    }
    // Read once a shell told to stop has: it starts no other job from then on.
    let foreground = rustix::termios::tcgetpgrp(&shared.master)
        .ok()
        .filter(|fg| Some(*fg) != program);
    let groups = match which {
        JarSignal::Interrupt => [foreground.or(program), None],
        JarSignal::Kill => [program, foreground],
        JarSignal::Stop => [foreground, None],
        JarSignal::Continue => [foreground, program],
        JarSignal::Terminate | JarSignal::Hangup => [program, None],
    };
    for group in groups.into_iter().flatten() {
        signal_group(held, group, program, sig);
    }
}

/// Send `sig` to process group `group`, every signal of the jar's to its
/// program's groups. The program's own group (`program`) is no group until
/// `pty-child` makes the program lead one as it starts (issue #1343): until
/// then it goes to the program's pid, the jar's own unreaped child. `_held`
/// is the state's lock, under which the program's group and pid are its own
/// while no exit is kept: SPYC-TRAP `jar-pid-held-until-exit-kept`.
// SPYC-TRAP(jar-signal-before-group): a signal for the program's group sent
// in its first instant goes to its pid, or it is lost.
fn signal_group(
    _held: &MutexGuard<'_, State>,
    group: Pid,
    program: Option<Pid>,
    sig: rustix::process::Signal,
) {
    let sent = rustix::process::kill_process_group(group, sig);
    if sent == Err(rustix::io::Errno::SRCH) && Some(group) == program {
        let _ = rustix::process::kill_process(group, sig);
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::group_and_session;

    /// A process's group and session come from its `stat` line, a kernel
    /// thread's 0s with them, never from a `getsid` whose 0 no `Pid` holds
    /// (a debug build panicked on one; CI's Linux runners list kernel
    /// threads in `/proc`). A name with spaces and parentheses is read past.
    #[test]
    fn a_stat_line_gives_its_group_and_session() {
        assert_eq!(
            group_and_session("2 (kthreadd) S 0 0 0 0 -1 2129984 0 0"),
            Some((0, 0))
        );
        assert_eq!(
            group_and_session("4242 (a (b) c) S 1 4242 4200 34816 4242 4194560"),
            Some((4242, 4200))
        );
        assert_eq!(group_and_session("4242 (no end"), None);
    }
}
