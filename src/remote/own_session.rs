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
//!   ([`end_from_a_signal_handler`]). It waits for a master that is being
//!   started until that one has said which process it is ([`NOTED`]), and no
//!   other starts after it;
//! - its link's end, or its keepalive's.
//!
//! A spyc ended by `SIGKILL` or a crash that runs no handler leaves its
//! masters running until the next spyc to make a connection ends them
//! (`super::control`).

use std::marker::PhantomData;
use std::process::{Child, Command};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, Ordering};
use std::time::{Duration, Instant};

use rustix::process::{Pid, Signal, WaitId, WaitIdOptions};

/// The most masters spyc runs at once: [`LEADERS`] can't grow, as a signal
/// handler reads it.
pub const MOST: usize = 64;

/// The process group of each master that runs, 0 where there is none and
/// [`TAKEN`] for one about to start.
static LEADERS: Places = [const { AtomicI32::new(0) }; MOST];
/// A place in [`LEADERS`] taken by a master not started yet.
const TAKEN: i32 = -1;

type Places = [AtomicI32; MOST];

/// Beside each place of [`LEADERS`], the process that starts there, noted by that
/// process itself in memory it shares with spyc. The thread that starts it may never
/// come to noting it: where one lock serves all of a process's `malloc`, as musl's
/// does, the handler may have stopped another thread that holds it. An `ssh` that
/// couldn't be run is reaped a moment before its note goes, so the handler asks whether
/// a number is still its child's.
static NOTED: Noted = OnceLock::new();
type Noted = OnceLock<Option<&'static Places>>;

fn shared() -> Option<&'static Places> {
    // SAFETY: a mapping of its own, aligned to a page and never taken away. It is all
    // zeroes, which are a value of the type, and only atomics read or write it.
    unsafe {
        let page = libc::mmap(
            std::ptr::null_mut(),
            size_of::<Places>(),
            libc::PROT_READ | libc::PROT_WRITE,
            libc::MAP_SHARED | libc::MAP_ANONYMOUS,
            -1,
            0,
        );
        (page != libc::MAP_FAILED).then(|| &*page.cast::<Places>())
    }
}

/// Set as the signal handler begins: no place is given after it.
static ENDING: AtomicBool = AtomicBool::new(false);
/// The process whose masters [`LEADERS`] holds. One forked from it has a copy
/// in which a start under way never ends.
static OURS: AtomicU32 = AtomicU32::new(0);

/// How often the signal handler looks again at a master being started.
static LOOK_AGAIN: libc::timespec = libc::timespec {
    tv_sec: 0,
    tv_nsec: 5_000_000,
};
/// How many times: two seconds, which a start takes only when something is
/// wrong.
const LOOKS: usize = 400;
/// What the handler leaves in spyc's log when it gave up on a start.
const LEFT: &[u8] =
    b"spyc: ended while an ssh to a remote host was still being started: it may run on\n";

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

/// Why there is no [`Place`].
pub enum NoPlace {
    /// [`MOST`] masters run.
    Full,
    /// A signal is ending spyc.
    Ending,
}

/// What is said of [`NoPlace::Full`].
pub(super) fn full() -> String {
    format!("spyc keeps {MOST} connections at most")
}

/// A place in [`LEADERS`] for a master about to start, given back when
/// dropped unused.
pub struct Place {
    at: &'static AtomicI32,
    noted: Option<&'static AtomicI32>,
    signals: ElsewhereSignals,
}

impl Place {
    /// A free place.
    pub fn take() -> Result<Self, NoPlace> {
        OURS.store(std::process::id(), Ordering::SeqCst);
        let noted = *NOTED.get_or_init(shared);
        Self::take_from(&LEADERS, noted, &ENDING)
    }

    fn take_from(
        leaders: &'static Places,
        noted: Option<&'static Places>,
        ending: &AtomicBool,
    ) -> Result<Self, NoPlace> {
        // First: the handler on this thread would wait for a start it keeps
        // from going on.
        let signals = ElsewhereSignals::now();
        let nth = leaders
            .iter()
            .position(|place| {
                place
                    .compare_exchange(0, TAKEN, Ordering::SeqCst, Ordering::SeqCst)
                    .is_ok()
            })
            .ok_or(NoPlace::Full)?;
        let place = Self {
            at: &leaders[nth],
            noted: noted.map(|noted| &noted[nth]),
            signals,
        };
        // Looked at once the place is taken, as the handler looks at the
        // places once this is set: one of the two sees the other.
        if ending.load(Ordering::SeqCst) {
            return Err(NoPlace::Ending);
        }
        Ok(place)
    }

    /// Have `command`, the master's and made [`apart`], take signals as this thread
    /// did before, and note its process in this place.
    pub fn starts(&self, command: &mut Command) {
        use std::os::unix::process::CommandExt as _;
        let before = self.signals.before;
        let noted = self.noted;
        // SAFETY: the closure runs in the forked child before `exec`, where
        // only async-signal-safe calls may run: `pthread_sigmask` and `getpid` are on
        // POSIX's list, `before` is a set the first filled in, and the rest is a
        // store to an atomic.
        unsafe {
            command.pre_exec(move || {
                libc::pthread_sigmask(libc::SIG_SETMASK, &raw const before, std::ptr::null_mut());
                if let Some(noted) = noted {
                    noted.store(libc::getpid(), Ordering::SeqCst);
                }
                Ok(())
            });
        }
    }

    /// `child`, a master just started from a command made [`apart`], in
    /// this place.
    pub fn lead(self, child: Child) -> Leader {
        let group = i32::try_from(child.id())
            .ok()
            .and_then(Pid::from_raw)
            .expect("a child's pid is a positive number");
        // Not where the handler has ended it by its note: `Leader::end` then finds the
        // place without its group and doesn't reap it.
        let _ = self.at.compare_exchange(
            TAKEN,
            group.as_raw_pid(),
            Ordering::SeqCst,
            Ordering::SeqCst,
        );
        Leader {
            place: self.at,
            group,
            child,
        }
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        if let Some(noted) = self.noted {
            noted.store(0, Ordering::SeqCst);
        }
        // Holds nothing once `lead` has put the group there.
        let _ = self
            .at
            .compare_exchange(TAKEN, 0, Ordering::SeqCst, Ordering::SeqCst);
    }
}

/// `SIGTERM` and `SIGHUP` kept off this thread while it lives: another of
/// spyc's takes them.
struct ElsewhereSignals {
    before: libc::sigset_t,
    /// A mask is its thread's.
    _here: PhantomData<*const ()>,
}

impl ElsewhereSignals {
    fn now() -> Self {
        // SAFETY: `sigset_t` is plain data, for which zeroes are a value, and
        // each call is handed sets that live across it. None can fail with
        // these arguments.
        let before = unsafe {
            let mut two: libc::sigset_t = std::mem::zeroed();
            let mut before: libc::sigset_t = std::mem::zeroed();
            libc::sigemptyset(&raw mut two);
            libc::sigaddset(&raw mut two, libc::SIGTERM);
            libc::sigaddset(&raw mut two, libc::SIGHUP);
            libc::pthread_sigmask(libc::SIG_BLOCK, &raw const two, &raw mut before);
            before
        };
        Self {
            before,
            _here: PhantomData,
        }
    }
}

impl Drop for ElsewhereSignals {
    fn drop(&mut self) {
        // SAFETY: `before` is the set `now` had filled in for this thread.
        unsafe {
            libc::pthread_sigmask(
                libc::SIG_SETMASK,
                &raw const self.before,
                std::ptr::null_mut(),
            );
        }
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

    /// Its exit code, if it has ended by itself; it is left unreaped, as by
    /// [`Self::alive`].
    pub fn exited(&self) -> Option<i32> {
        let look = WaitIdOptions::EXITED | WaitIdOptions::NOHANG | WaitIdOptions::NOWAIT;
        let ended = rustix::process::waitid(WaitId::Pid(self.group), look);
        ended.ok().flatten()?.exit_status()
    }

    /// The signal that ended it, if one did; it is left unreaped, as by [`Self::alive`].
    pub fn ended_by(&self) -> Option<i32> {
        let look = WaitIdOptions::EXITED | WaitIdOptions::NOHANG | WaitIdOptions::NOWAIT;
        let ended = rustix::process::waitid(WaitId::Pid(self.group), look);
        ended.ok().flatten()?.terminating_signal()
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
/// spyc straight after. One with no process yet is waited for, two seconds at
/// most; spyc's log says so when that wasn't enough.
///
/// Async-signal-safe: atomics and bare system calls (`waitid`, `kill`, `getpid`,
/// `nanosleep`, `write`), with no lock and no allocation.
pub fn end_from_a_signal_handler() {
    if !end_all_in(&LEADERS, &NOTED, &ENDING, LOOKS) {
        // SAFETY: `write` is handed a constant and its length. A failure can't be
        // told to anyone.
        unsafe { libc::write(libc::STDERR_FILENO, LEFT.as_ptr().cast(), LEFT.len()) };
    }
}

/// Have no more masters start, and end each in `leaders`: whether each had a process
/// within `looks` looks. For the signal handler.
fn end_all_in(leaders: &Places, noted: &Noted, ending: &AtomicBool, looks: usize) -> bool {
    ending.store(true, Ordering::SeqCst);
    // Read after that: whoever has a place by now made the page before.
    let noted = noted.get().copied().flatten();
    for _ in 0..looks {
        let starting = signal_all(leaders, noted);
        if !starting || std::process::id() != OURS.load(Ordering::SeqCst) {
            return true;
        }
        // SAFETY: `nanosleep` reads a constant and writes nothing back.
        unsafe { libc::nanosleep(&raw const LOOK_AGAIN, std::ptr::null_mut()) };
    }
    false
}

/// `SIGTERM` to each master in `leaders`; whether one has no process yet. For the
/// signal handler.
fn signal_all(leaders: &Places, noted: Option<&Places>) -> bool {
    let mut starting = false;
    for (nth, place) in leaders.iter().enumerate() {
        let held = place.load(Ordering::SeqCst);
        let group = match (held, noted) {
            (TAKEN, Some(noted)) => noted[nth].load(Ordering::SeqCst),
            (TAKEN, None) => 0,
            (group, _) => group,
        };
        if held == TAKEN && group == 0 {
            starting = true;
            continue;
        }
        // Zeroed first, which tells `Leader::end` not to reap it.
        let taken = place.compare_exchange(held, 0, Ordering::SeqCst, Ordering::SeqCst);
        if let (Some(group), Ok(_)) = (Pid::from_raw(group), taken)
            && is_unreaped_child(group)
        {
            let _ = rustix::process::kill_process_group(group, Signal::TERM);
        }
    }
    starting
}

/// Whether `pid` is this process's child and not reaped yet, so that no other program
/// has its number. A bare system call.
fn is_unreaped_child(pid: Pid) -> bool {
    let look = WaitIdOptions::EXITED | WaitIdOptions::NOHANG | WaitIdOptions::NOWAIT;
    rustix::process::waitid(WaitId::Pid(pid), look).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Whether this thread takes `SIGTERM` and `SIGHUP`.
    fn takes_them() -> [bool; 2] {
        let now = ElsewhereSignals::now();
        [libc::SIGTERM, libc::SIGHUP].map(|signal| {
            // SAFETY: `sigismember` reads a set `now` filled in.
            unsafe { libc::sigismember(&raw const now.before, signal) == 0 }
        })
    }

    #[test]
    fn no_place_is_given_once_a_signal_is_ending_spyc() {
        static LEADERS: Places = [const { AtomicI32::new(0) }; MOST];
        let ending = AtomicBool::new(false);
        assert!(Place::take_from(&LEADERS, None, &ending).is_ok(), "premise");
        ending.store(true, Ordering::SeqCst);
        let refused = Place::take_from(&LEADERS, None, &ending);
        assert!(matches!(refused, Err(NoPlace::Ending)));
        assert!(
            LEADERS
                .iter()
                .all(|place| place.load(Ordering::SeqCst) == 0),
            "the handler waits for none it was refused"
        );
        assert_eq!(takes_them(), [true, true]);
    }

    /// The handler on the thread that starts a master would wait for a start
    /// that can't go on.
    #[test]
    fn a_thread_starting_a_master_leaves_the_signals_to_others() {
        static LEADERS: Places = [const { AtomicI32::new(0) }; MOST];
        assert_eq!(takes_them(), [true, true], "premise");
        let place = Place::take_from(&LEADERS, None, &AtomicBool::new(false));
        assert_eq!(takes_them(), [false, false]);
        drop(place);
        assert_eq!(takes_them(), [true, true]);
    }

    /// A master whose process is there is ended though the thread that started it
    /// has noted nothing, and a place with no process is waited for.
    #[test]
    fn a_master_that_only_its_own_process_has_noted_is_ended() {
        use crate::fork_lock::Fork as _;
        use std::os::unix::process::ExitStatusExt as _;
        static LEADERS: Places = [const { AtomicI32::new(0) }; MOST];
        let noted = shared();
        assert!(noted.is_some(), "the shared page");
        let place = Place::take_from(&LEADERS, noted, &AtomicBool::new(false))
            .unwrap_or_else(|_| panic!("a place"));
        assert!(signal_all(&LEADERS, noted), "it has no process yet");
        let mut command = Command::new("sleep");
        apart(command.arg("600"));
        place.starts(&mut command);
        let mut child = command.fork_spawn().expect("sleep");
        assert!(!signal_all(&LEADERS, noted), "still waited for");
        let ended = child.wait().expect("its end");
        assert_eq!(ended.signal(), Some(libc::SIGTERM));
        drop(place);
        assert!(noted.is_some_and(|noted| noted[0].load(Ordering::SeqCst) == 0));
    }

    /// What the first signal of two masters started at the same time finds: each is
    /// ended by its own note.
    #[test]
    fn two_masters_started_at_once_are_both_ended() {
        use crate::fork_lock::Fork as _;
        use std::os::unix::process::ExitStatusExt as _;
        static LEADERS: Places = [const { AtomicI32::new(0) }; MOST];
        let noted = shared();
        let (up, both) = std::sync::mpsc::channel();
        // Each on its own thread, as a place takes the signals from the one it is on.
        let start = |up: std::sync::mpsc::Sender<()>| {
            let place = Place::take_from(&LEADERS, noted, &AtomicBool::new(false))
                .unwrap_or_else(|_| panic!("a place"));
            let mut command = Command::new("sleep");
            // One that isn't signalled ends by itself, which fails this test.
            apart(command.arg("60"));
            place.starts(&mut command);
            let mut child = command.fork_spawn().expect("sleep");
            up.send(()).expect("told");
            let ended = child.wait().expect("its end");
            drop(place);
            ended.signal()
        };
        std::thread::scope(|s| {
            let started = [up.clone(), up].map(|up| s.spawn(move || start(up)));
            both.recv().expect("one is up");
            both.recv().expect("the other is up");
            assert!(!signal_all(&LEADERS, noted), "still waited for");
            for one in started {
                assert_eq!(one.join().expect("it ran"), Some(libc::SIGTERM));
            }
        });
    }

    /// The handler gives no place once it has begun, and waits for a start that had one
    /// until its process is there to be ended.
    #[test]
    fn the_handler_waits_for_a_start_and_lets_no_other_begin() {
        use crate::fork_lock::Fork as _;
        use std::os::unix::process::ExitStatusExt as _;
        static LEADERS: Places = [const { AtomicI32::new(0) }; MOST];
        static NOTED: Noted = OnceLock::new();
        OURS.store(std::process::id(), Ordering::SeqCst);
        let (ending, noted) = (AtomicBool::new(false), *NOTED.get_or_init(shared));
        let place =
            Place::take_from(&LEADERS, noted, &ending).unwrap_or_else(|_| panic!("a place"));
        let mut command = Command::new("sleep");
        apart(command.arg("60"));
        place.starts(&mut command);
        std::thread::scope(|s| {
            // A minute, so that a start it never sees fails this test.
            let handler = s.spawn(|| end_all_in(&LEADERS, &NOTED, &ending, 30 * LOOKS));
            crate::patience::until("the handler to begin", END_POLL, || {
                ending.load(Ordering::SeqCst)
            });
            let another = Place::take_from(&LEADERS, noted, &ending);
            assert!(matches!(another, Err(NoPlace::Ending)));
            // Time for a handler that doesn't wait to be done.
            std::thread::sleep(Duration::from_millis(50));
            let waited = !handler.is_finished();
            let mut child = command.fork_spawn().expect("sleep");
            assert!(handler.join().expect("the handler"));
            if !waited {
                let _ = child.kill();
            }
            let ended = child.wait().expect("its end");
            assert_eq!(ended.signal(), Some(libc::SIGTERM), "it didn't wait");
        });
        drop(place);
    }

    /// A start that goes on once the handler has ended its process doesn't reap it: the
    /// number is no one else's for as long as the handler may signal it.
    #[test]
    fn a_master_ended_as_it_starts_is_left_unreaped() {
        use crate::fork_lock::Fork as _;
        static LEADERS: Places = [const { AtomicI32::new(0) }; MOST];
        let noted = shared();
        let place = Place::take_from(&LEADERS, noted, &AtomicBool::new(false))
            .unwrap_or_else(|_| panic!("a place"));
        let mut command = Command::new("sleep");
        apart(command.arg("600"));
        place.starts(&mut command);
        let child = command.fork_spawn().expect("sleep");
        let pid = Pid::from_child(&child);
        assert!(!signal_all(&LEADERS, noted), "premise: ended by its note");
        place.lead(child).end();
        let look = WaitIdOptions::EXITED | WaitIdOptions::NOHANG;
        let left = rustix::process::waitid(WaitId::Pid(pid), look);
        assert!(matches!(left, Ok(Some(_))), "reaped: {left:?}");
    }

    /// The note of an `ssh` that couldn't be run stands for a moment after it is reaped:
    /// its number may be another program's then, whose group is let be.
    #[test]
    fn a_note_of_a_process_that_was_reaped_signals_nobody() {
        use crate::fork_lock::Fork as _;
        use rustix::event::{PollFd, PollFlags, Timespec, poll};
        use std::io::Read as _;
        static LEADERS: Places = [const { AtomicI32::new(0) }; MOST];
        let noted = shared();
        let place = Place::take_from(&LEADERS, noted, &AtomicBool::new(false))
            .unwrap_or_else(|_| panic!("a place"));
        // Its group outlives it, as another program's would be there.
        let mut command = Command::new("/bin/sh");
        apart(command.args(["-c", "sleep 600 & echo up"]));
        command.stdout(std::process::Stdio::piped());
        place.starts(&mut command);
        let mut child = command.fork_spawn().expect("sh");
        let group = Pid::from_child(&child);
        let mut held = child.stdout.take().expect("its output");
        held.read_exact(&mut [0; 3]).expect("it is up");
        child.wait().expect("reaped");
        assert!(!signal_all(&LEADERS, noted), "waited for");
        // The `sleep` holds the pipe for as long as it lives.
        let wait = Timespec {
            tv_sec: 0,
            tv_nsec: 300_000_000,
        };
        let ended = poll(&mut [PollFd::new(&held, PollFlags::IN)], Some(&wait));
        let _ = rustix::process::kill_process_group(group, Signal::KILL);
        assert_eq!(ended, Ok(0), "the group was signalled");
    }
}
