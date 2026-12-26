//! Every `ssh` of spyc's in a session of its own, and how a master ends.
//!
//! An `ssh` may start another program: a jump host's `ssh` (`ProxyJump`), a
//! `ProxyCommand`. That one gets none of spyc's options, so `BatchMode`
//! doesn't bind it, and with spyc's terminal in reach it asks there and takes
//! spyc's keys. In a session of its own ([`apart`]) neither has a terminal to
//! open, and the variables that make `ssh` ask in a window instead are set so
//! that it doesn't: a question is refused at once, and `ssh` says why.
//!
//! A master leads its session's one process group, so spyc ends the group:
//! the master and what it started, never what a program has since taken out of
//! it (a jump host's own master, kept by the user's `ControlPersist`). The
//! group's number is the master's pid, which is this process's child and
//! not yet reaped at every signal, so it is no one else's.
//!
//! No hangup of the terminal reaches that session. What ends a master:
//!
//! - spyc's end, by a quit, a handover, a lost terminal or a panic
//!   (`Hosts::end_all`);
//! - `SIGTERM` or `SIGHUP` to spyc, a closed window's or a logout's: the
//!   handler, which can take no lock, signals the groups in [`LEADERS`]
//!   ([`end_from_a_signal_handler`]);
//! - its link's end, or its keepalive's.
//!
//! A spyc ended by `SIGKILL` or a crash that runs no handler leaves its
//! masters running until the next spyc to make a connection ends them
//! (`super::control`).

use std::process::{Child, Command};
use std::sync::atomic::{AtomicI32, Ordering};
use std::time::{Duration, Instant};

use rustix::process::{Pid, Signal, WaitId, WaitIdOptions};

/// The most masters spyc runs at once: [`LEADERS`] can't grow, as a signal
/// handler reads it.
pub const MOST: usize = 64;

/// The process group of each master that runs, 0 where there is none and
/// [`TAKEN`] for one about to start.
static LEADERS: [AtomicI32; MOST] = [const { AtomicI32::new(0) }; MOST];
/// A place in [`LEADERS`] taken by a master not started yet.
const TAKEN: i32 = -1;

/// How long a master sent `SIGTERM` has before its group is killed.
const END_WAIT: Duration = Duration::from_secs(2);
/// How often a master sent `SIGTERM` is looked at.
pub(super) const END_POLL: Duration = Duration::from_millis(10);

/// Have `command`, an `ssh`, run in a session of its own, and ask nowhere.
///
/// `SSH_ASKPASS_REQUIRE=never` keeps `ssh` from asking in a window. One
/// before OpenSSH 8.4 doesn't know it and, with a `DISPLAY` and no terminal,
/// runs `SSH_ASKPASS`: `false`, whose failure is a refusal.
pub fn apart(command: &mut Command) {
    use std::os::unix::process::CommandExt as _;
    command
        .env("SSH_ASKPASS_REQUIRE", "never")
        .env("SSH_ASKPASS", "false");
    // SAFETY: the closure runs in the forked child before `exec`, where only
    // async-signal-safe calls may run: `setsid` is on POSIX's list, and
    // `last_os_error` reads `errno` and allocates nothing.
    unsafe {
        command.pre_exec(|| {
            if libc::setsid() == -1 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
}

/// A place in [`LEADERS`] for a master about to start, given back when
/// dropped unused.
pub struct Place(&'static AtomicI32);

impl Place {
    /// A free place; `None` with [`MOST`] masters running.
    pub fn take() -> Option<Self> {
        LEADERS
            .iter()
            .find(|place| {
                place
                    .compare_exchange(0, TAKEN, Ordering::SeqCst, Ordering::SeqCst)
                    .is_ok()
            })
            .map(Self)
    }

    /// `child`, a master just started from a command made [`apart`], in
    /// this place.
    pub fn lead(self, child: Child) -> Leader {
        let group = i32::try_from(child.id())
            .ok()
            .and_then(Pid::from_raw)
            .expect("a child's pid is a positive number");
        self.0.store(group.as_raw_pid(), Ordering::SeqCst);
        Leader {
            place: self.0,
            group,
            child,
        }
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        // Holds nothing once `lead` has put the group there.
        let _ = self
            .0
            .compare_exchange(TAKEN, 0, Ordering::SeqCst, Ordering::SeqCst);
    }
}

/// A master's process, leading a session and a process group of its own,
/// unreaped until [`Leader::end`].
pub struct Leader {
    place: &'static AtomicI32,
    group: Pid,
    child: Child,
}

impl Leader {
    /// Whether it still runs. It is looked at and not reaped, so that its
    /// pid stays the group's.
    pub fn alive(&self) -> bool {
        let look = WaitIdOptions::EXITED | WaitIdOptions::NOHANG | WaitIdOptions::NOWAIT;
        matches!(
            rustix::process::waitid(WaitId::Pid(self.group), look),
            Ok(None)
        )
    }

    /// End it and what it started: `SIGTERM`, which lets ssh take its socket
    /// away, then `SIGKILL` to what is left once it has gone or [`END_WAIT`]
    /// has passed. Then it is reaped.
    pub fn end(mut self) {
        self.signal(Signal::TERM);
        let until = Instant::now() + END_WAIT;
        while self.alive() && Instant::now() < until {
            std::thread::sleep(END_POLL);
        }
        self.signal(Signal::KILL);
        let ours = self.place.compare_exchange(
            self.group.as_raw_pid(),
            0,
            Ordering::SeqCst,
            Ordering::SeqCst,
        );
        // Taken by the signal handler: spyc is going, and the handler signals
        // the number, so it stays unreaped.
        if ours.is_ok() {
            let _ = self.child.wait();
        }
    }

    fn signal(&self, signal: Signal) {
        let _ = rustix::process::kill_process_group(self.group, signal);
    }
}

/// End every master from `SIGTERM`'s and `SIGHUP`'s handler, which ends
/// spyc straight after.
///
/// Async-signal-safe: an atomic swap and a bare system call for each, with no
/// lock and no allocation.
pub fn end_from_a_signal_handler() {
    for place in &LEADERS {
        let group = place.swap(0, Ordering::SeqCst);
        if let Some(group) = Pid::from_raw(group.max(0)) {
            let _ = rustix::process::kill_process_group(group, Signal::TERM);
        }
    }
}
