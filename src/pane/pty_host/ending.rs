//! How a [`PtyHost`] ends its program: asked to end, given a moment to, then
//! killed, its output read to the end and thrown away.
//!
//! A program is asked with `SIGTERM`, which a shell at its prompt ignores. So
//! a shell that is itself in front is asked with `SIGHUP` too, as its closing
//! terminal would ask it: it saves its history and hangs up its jobs (#2650).
//! It goes at once then, its jar with it, and no kill follows. So with another
//! program in front the shell isn't hung up on: that program, should it ignore
//! the hangup its shell passes on, would run on where nobody sees it. The
//! `SIGTERM` and the kill that reach them both end it. The `SIGTERM` before a
//! hangup is for what a shell runs in its own group, as in `x=$(server)`. One
//! that ignores both goes on where the shell doesn't wait for it, as bash 5
//! doesn't: a job the user let go of may be in that group too, so nothing is
//! killed there once the shell has ended.
//!
//! A line of several commands (`cd api && npm run dev; b`) has a shell that
//! ignores the `SIGTERM` too, and what it runs is a group of its own. That is
//! asked, so a server can clean up (#2843), with the shell stopped first: it
//! would go on to `b`. A stopped shell doesn't end, so the kill always follows,
//! at once where the user leaves the wait for it; where spyc or the link goes
//! first, the jar sends it (`spyc_jar`'s `life`).
//! Only a jar does this: a tab runs in one.
//!
//! A program that `^z` or `:pause` stopped acts on no `SIGTERM` until it goes on, and
//! was killed as it stood. So a `SIGCONT` follows what asks it, in the same write to its
//! jar, and its handler is the first thing it runs (#2865). spyc sends it, for a jar of
//! an earlier spyc has to work too, and only where the tab is stopped: a program
//! that runs may act on one. A shell with another group in front stays stopped, or it
//! would go on to its next command; its jar wakes that group alone.
//!
//! The loop alone takes a capture's and a task's output, and at a quit it has
//! stopped; a tab being closed has lost its parser. Left at a full channel,
//! the reader would keep the program's exit from spyc, with a jar or without:
//!
//! - a jar sends the exit behind the output, and keeps one nobody
//!   acknowledged, so it would stay for good;
//! - macOS holds a program on spyc's own PTY in its exit, killed or not, until
//!   its terminal's output is read, so the wait for it wouldn't return. A
//!   program that prints before it ends stands at a full terminal anywhere.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::task::Poll;
use std::time::{Duration, Instant};

use spyc_jar::proto::JarSignal;

use super::reap::END_GRACE;
use super::{ProgramEnd, PtyHost};
use crate::pane::jar::{FrontAsked, Lost};

/// What asks a pane's program to end, by which process group is in front of its
/// terminal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Asks {
    /// The program's own.
    itself: &'static [JarSignal],
    /// Another: what a shell runs, with job control.
    another: &'static [JarSignal],
    /// It is known to be one program, and no shell that would go on to a next command,
    /// as the one of `zsh -ic 'a; b'` would.
    is_one: bool,
}

impl Asks {
    /// Of a program that may be anything, a `!` command's line of several too: the same
    /// whichever is in front.
    pub const ANY: Self = Self {
        itself: &[JarSignal::Terminate],
        another: &[JarSignal::Terminate],
        is_one: false,
    };

    /// Of a tab that runs `command`. A shell at a prompt is hung up on; fish,
    /// which a `SIGTERM` ends before it hangs up its jobs, gets the hangup
    /// alone. The shell of a line only it can run is stopped first.
    pub fn of(command: &str) -> Self {
        if crate::shell::command_is_shell_prompt(command) {
            let itself: &[JarSignal] = if crate::shell::command_is_fish(command) {
                &[JarSignal::Hangup]
            } else {
                &[JarSignal::Terminate, JarSignal::Hangup]
            };
            Self {
                itself,
                ..Self::ANY
            }
        } else if crate::shell::assignments::is_one_program(command) {
            Self {
                is_one: !crate::shell::names_an_rc_shell(command),
                ..Self::ANY
            }
        } else {
            Self {
                another: &[JarSignal::Stop, JarSignal::Terminate],
                ..Self::ANY
            }
        }
    }

    /// Whether they differ by which group is in front, for a program that is `stopped`,
    /// or isn't.
    pub fn by_front(self, stopped: bool) -> bool {
        self.itself != self.another || (stopped && !self.is_one)
    }

    /// Whether the program is hung up on while it is itself in front.
    pub fn hang_up(self) -> bool {
        self.itself.contains(&JarSignal::Hangup)
    }

    /// Those for a program that is `itself` in front, or isn't; `None` where
    /// that can't be told.
    const fn given(self, itself: Option<bool>) -> &'static [JarSignal] {
        match itself {
            Some(true) => self.itself,
            Some(false) => self.another,
            None => Self::ANY.itself,
        }
    }

    /// [`Self::given`] for a program that is `stopped`, or isn't. A stopped one goes on
    /// behind them, but for what may be a shell with another group in front.
    pub fn given_to(self, itself: Option<bool>, stopped: bool) -> Vec<JarSignal> {
        let mut asks = self.given(itself).to_vec();
        if stopped && (itself == Some(true) || self.is_one) {
            asks.push(JarSignal::Continue);
        }
        asks
    }
}

/// While it lives, the reader of a host whose output nobody takes reads on.
/// It goes once the program has ended: a job the program left on its terminal
/// may print for as long as it runs, and is nobody's to read.
struct ReadsOn(Arc<AtomicBool>);

impl Drop for ReadsOn {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

impl PtyHost {
    /// Take no more of the program's output: what still comes is read and
    /// dropped, up to a jarred program's exit, and for a program on a PTY of
    /// spyc's own while the guard lives. The mark goes first: a reader held at
    /// the channel finds it as the receiver goes. At a quit a tab's parser
    /// still holds the receiver, and takes the output as before.
    fn drop_output(&mut self) -> ReadsOn {
        if let Some(jar) = &self.jar {
            jar.drop_output();
        } else {
            self.untaken.store(true, Ordering::Release);
        }
        self.event_rx = None;
        ReadsOn(Arc::clone(&self.untaken))
    }

    /// Orderly shutdown: SIGTERM the child's process group (SIGHUP for a
    /// shell that is itself in front, and for a program whose terminal has
    /// closed, which it outlived), wait up to `grace` for voluntary exit, then
    /// SIGKILL the group and reap. The negative-pid signal reaches grandchildren too
    /// (`native::spawn` calls `setsid`, so child PID == process-group
    /// leader on Unix).
    pub fn shutdown(&mut self, grace: Duration) {
        self.shutdown_reporting(grace, || {});
    }

    /// Like [`Self::shutdown`], but invokes `on_linger` **once** if the child is
    /// still alive a short beat after SIGTERM — i.e. it's about to hold the
    /// caller for up to `grace`. `run_teardown` uses this to name which child
    /// is stalling the exit. `on_linger` never fires on a fast path
    /// (already ended, no PID, or a child that exits promptly on SIGTERM).
    pub fn shutdown_reporting(&mut self, grace: Duration, on_linger: impl FnOnce()) {
        self.end(grace, None, on_linger);
    }

    /// [`Self::shutdown_reporting`] for a caller no program may hold for
    /// ever: one of spyc's own whose exit hasn't come [`KILLED_WAIT`] after the
    /// kill (it stands in a call nothing interrupts) is left with no exit and
    /// `closed` false, so the host's drop has it reaped. A jarred program's
    /// wait has a limit already.
    pub fn shutdown_or_leave(&mut self, grace: Duration, on_linger: impl FnOnce()) {
        self.end(grace, Some(KILLED_WAIT), on_linger);
    }

    /// [`Self::shutdown_or_leave`] for `pane::closes`: whether its program
    /// ran and no end of it was seen, or `None` when a restart holds its jar's
    /// connection, which ends the program itself. One that let go of its
    /// terminal has a jar's grace.
    pub fn end_unless_restarted(&mut self, grace: Duration) -> Option<bool> {
        if self.handed_to_restart() {
            self.closed = true;
            return None;
        }
        // A look at spyc's own program would take its exit, and its group is
        // then signalled no more; a jar's exit is only read.
        let ran = if let Some(jar) = &self.jar {
            !jar.severed() && matches!(self.child.try_wait(), Ok(None))
        } else if self.closed {
            self.outlived_its_terminal()
        } else {
            self.child.process_id().is_some()
        };
        let grace = if self.closed { END_GRACE } else { grace };
        self.shutdown_or_leave(grace, || {});
        Some(ran && self.may_run_on())
    }

    /// Whether the program's own exit came, or its jar's word that it ended.
    pub fn saw_program_end(&self) -> bool {
        (self.exit_status.as_ref())
            .is_some_and(|status| !matches!(ProgramEnd::of(status), ProgramEnd::Lost(_)))
    }

    /// Whether the program of a host that was ended may run on: no exit came,
    /// or its jar let spyc go or can't be reached.
    pub fn may_run_on(&mut self) -> bool {
        // The look at one with no jar's connection takes its end, which for a
        // stand-in may be that its jar let spyc go.
        let runs = self.jar.is_some() || self.outlived_its_terminal();
        match self.exit_status.as_ref().map(ProgramEnd::of) {
            Some(end) => matches!(end, ProgramEnd::Lost(Lost::Held | Lost::Unreached)),
            None => runs,
        }
    }

    fn end(&mut self, grace: Duration, killed_wait: Option<Duration>, on_linger: impl FnOnce()) {
        if self.handed_to_restart() {
            self.closed = true;
            return;
        }
        let outlived = self.closed;
        if outlived && !self.outlived_its_terminal() {
            return;
        }
        // Its reader has gone, and macOS holds a program that prints to its
        // terminal again in its exit until that is read: never wait for it
        // without a limit.
        let killed_wait = if outlived {
            Some(KILLED_WAIT)
        } else {
            killed_wait
        };
        #[cfg(test)]
        let grace = self.end_grace.unwrap_or(grace);
        let pid = self.child.process_id();
        // A program on another host has no pid here: its jar signals it, and
        // says when it has ended.
        if pid.is_none() && self.jar.is_none() {
            // No PID. Best-effort: ask portable-pty to kill the
            // immediate child and move on.
            let _ = self.child.kill();
            self.closed = true;
            return;
        }

        // The jar's answer comes behind the output, which is read on for it.
        let _reads_on = self.drop_output();
        let stopped = self.is_stopped_within(grace);
        let asks = if outlived {
            let wakes = stopped.then_some(JarSignal::Continue);
            std::iter::once(JarSignal::Hangup).chain(wakes).collect()
        } else {
            let itself = (self.asks.by_front(stopped)).then(|| self.itself_in_front(grace));
            self.asks.given_to(itself.flatten(), stopped)
        };
        self.ask(pid, &asks);
        if self.ends_within(grace, on_linger) {
            return;
        }
        self.ask(pid, &[JarSignal::Kill]);
        if self.jar.is_none()
            && let Some(wait) = killed_wait
        {
            self.ends_within(wait, || {});
            return;
        }
        if let Ok(status) = self.child.wait() {
            self.exit_status = Some(status);
        }
        self.closed = true;
    }

    /// The pid of a program of spyc's own whose exit hasn't been taken: once
    /// it has, the pid may be another process's.
    pub(super) fn unreaped(&self) -> anyhow::Result<u32> {
        anyhow::ensure!(self.exit_status.is_none(), "the program has ended");
        self.process_id()
            .ok_or_else(|| anyhow::anyhow!("no process to signal"))
    }

    /// The groups `signal` goes to for a program of spyc's own, led by `pid`:
    /// its own, and for a kill the one in front too, as from a jar, so a job
    /// that ignores its shell's hangup doesn't outlive it. None once its exit
    /// was taken.
    pub(super) fn groups_for(
        &self,
        signal: JarSignal,
        pid: Option<u32>,
    ) -> impl Iterator<Item = u32> + use<> {
        let pid = pid.filter(|_| self.exit_status.is_none());
        let front = self
            .foreground_pgrp()
            .filter(|front| signal == JarSignal::Kill && pid.is_some_and(|pid| pid != *front))
            .filter(|front| self.front_is_there(*front));
        pid.into_iter().chain(front)
    }

    /// Whether the program's own group is in front of its terminal, as its jar,
    /// asked for at most `wait`, says it is now. `None` where that can't be
    /// told, and for another group in front of a PTY of spyc's own.
    fn itself_in_front(&self, wait: Duration) -> Option<bool> {
        if let Some(jar) = &self.jar {
            return jar.itself_in_front(wait);
        }
        let front = self.foreground_pgrp();
        (front.is_some() && front == self.process_id()).then_some(true)
    }

    /// Ask a jarred program to end, as [`Self::shutdown`] does first, and wait for
    /// nothing: [`end_asked`] does. A shell is asked only there, once its jar has
    /// said whether it is itself in front, and so is a program just taken back, whose
    /// jar has yet to say whether it is stopped. `None` where there is none to ask over
    /// a jar's connection.
    pub(crate) fn ask_to_end(&mut self) -> Option<Asking> {
        if self.jar.is_none() || self.closed || self.handed_to_restart() {
            return None;
        }
        // A jarred program's output is dropped until its connection ends: a
        // jar's answer comes behind it.
        drop(self.drop_output());
        let stopped = self.is_stopped_within(Duration::ZERO);
        if self.asks.by_front(stopped) || self.awaits_its_jars_word() {
            return self.jar.as_ref().map(|jar| Asking::Front(jar.ask_front()));
        }
        self.ask(None, &self.asks.given_to(None, stopped));
        Some(Asking::Told {
            until: None,
            stopped: false,
        })
    }

    /// Whether nothing more is to be waited for: the exit is in, and kept.
    fn exit_is_in(&mut self) -> bool {
        match self.child.try_wait() {
            Ok(status) => {
                self.exit_status = self.exit_status.take().or(status);
                self.exit_status.is_some()
            }
            Err(_) => true,
        }
    }

    /// Send the program each of `signals`, to end it: its jar all of them at once.
    fn ask(&self, pid: Option<u32>, signals: &[JarSignal]) {
        #[cfg(test)]
        ASKED.with_borrow_mut(|asked| asked.extend(signals));
        #[cfg(unix)]
        if let Some(jar) = &self.jar {
            if !jar.handed_over() {
                let _ = jar.send_each(signals);
            }
        } else {
            for signal in signals {
                // What it runs in front goes on with it, as at a `^z`.
                if *signal == JarSignal::Continue
                    && let Some(pid) = pid.filter(|_| self.exit_status.is_none())
                {
                    let _ = self.stop_or_continue(pid, *signal);
                } else {
                    self.signal_group(pid, *signal);
                }
            }
        }
    }

    /// Whether the program's exit comes within `wait`, which closes the host;
    /// `on_linger` runs once if it hasn't after [`LINGER_NARRATE_AFTER`].
    fn ends_within(&mut self, wait: Duration, on_linger: impl FnOnce()) -> bool {
        let start = Instant::now();
        let mut on_linger = Some(on_linger);
        while start.elapsed() < wait {
            match self.child.try_wait() {
                Ok(Some(status)) => {
                    self.exit_status = Some(status);
                    self.closed = true;
                    return true;
                }
                Ok(None) => {
                    // Still alive past the linger threshold → tell the caller
                    // once, so a slow child is named before the grace wait.
                    if start.elapsed() >= LINGER_NARRATE_AFTER
                        && let Some(notify) = on_linger.take()
                    {
                        notify();
                    }
                    std::thread::sleep(Duration::from_millis(20));
                }
                // Something else took the exit, and the pid may be another
                // process's: there is nothing left to signal.
                Err(_) => {
                    self.closed = true;
                    return true;
                }
            }
        }
        false
    }

    /// Whether the program of this closed host still runs: one of spyc's own
    /// that let go of its terminal (#1936). Its exit is taken if it has come,
    /// and only a look that finds it running says so, since once its exit is
    /// taken its pid may be another process's. A jarred program's end is its
    /// jar's to give, and a stand-in has no pid.
    pub(in crate::pane) fn outlived_its_terminal(&mut self) -> bool {
        if self.exit_status.is_some() {
            return false;
        }
        match self.child.try_wait() {
            Ok(None) => self.jar.is_none() && self.child.process_id().is_some(),
            Ok(status) => {
                self.exit_status = status;
                false
            }
            Err(_) => false,
        }
    }
}

/// How far the end of a program [asked to end](PtyHost::ask_to_end) is.
pub enum Asking {
    /// A shell's: its jar was asked whether it is itself in front, and it
    /// isn't told to end before that is known. Or a program's whose jar has yet to
    /// say whether it is stopped.
    Front(FrontAsked),
    /// It was told to end, and has until then to; `None` before that wait begins.
    /// One that was `stopped` first ends by its kill alone.
    Told {
        until: Option<Instant>,
        stopped: bool,
    },
    /// It was killed, and is waited for until then.
    Killed { until: Instant },
}

/// A program [`end_asked`] sees out.
pub struct Asked<'a> {
    pub name: String,
    pub host: &'a mut PtyHost,
    pub asking: Asking,
}

impl Asked<'_> {
    /// Whether it was told to end, by any signal.
    pub const fn was_told(&self) -> bool {
        !matches!(self.asking, Asking::Front(_))
    }

    /// How long it has to say who is in front, and to end once told.
    const fn grace(&self) -> Duration {
        #[cfg(test)]
        if let Some(grace) = self.host.end_grace {
            return grace;
        }
        ASKED_GRACE
    }

    /// Tell it to end, if its jar was asked who is in front and has said so by `now`,
    /// or has had its time to, in a wait of `time` that began at `start`: half of a
    /// short one, so the other half is left to end in.
    fn tell_once_known(&mut self, start: Instant, now: Instant, time: Duration) {
        let grace = self.grace();
        let Asking::Front(front) = &mut self.asking else {
            return;
        };
        let waits = now < start + grace.min(time / 2);
        let stopped = self.host.is_stopped_within(Duration::ZERO);
        if waits && self.host.awaits_its_jars_word() {
            return;
        }
        let jar = self.host.jar.as_ref();
        let itself = match jar.map(|jar| jar.front_answer(front)) {
            Some(Poll::Ready(itself)) => itself,
            Some(Poll::Pending) if waits => return,
            Some(Poll::Pending) | None => None,
        };
        let asks = self.host.asks.given_to(itself, stopped);
        self.host.ask(None, &asks);
        self.asking = Asking::Told {
            until: Some(now + grace),
            stopped: asks.contains(&JarSignal::Stop),
        };
    }

    /// Kill it if it was told to end and its time to is up at `now`, or the wait that
    /// began at `start` is `over`: whether there is more to wait for.
    fn goes_on(&mut self, start: Instant, now: Instant, over: bool) -> bool {
        let grace = self.grace();
        if matches!(self.asking, Asking::Front(_)) {
            return true;
        }
        if let Asking::Told { until, .. } = self.asking {
            if !over && now < until.unwrap_or(start + grace) {
                return true;
            }
            self.host.ask(None, &[JarSignal::Kill]);
            let until = now + KILLED_WAIT;
            self.asking = Asking::Killed { until };
        }
        matches!(self.asking, Asking::Killed { until } if now < until)
    }

    /// The user leaves the wait for it. It is told nothing more, unless it was
    /// stopped to be told: it would stand there for good.
    fn leave(&mut self) {
        if matches!(self.asking, Asking::Told { stopped: true, .. }) {
            self.host.ask(None, &[JarSignal::Kill]);
            let until = Instant::now();
            self.asking = Asking::Killed { until };
        }
    }
}

/// See out the programs of `asked` side by side, so that none waits for another's
/// jar: a shell's has [`ASKED_GRACE`] to say who is in front, or half of a shorter
/// `time`, each has as long to end once told, and is then killed and waited for as one
/// is. Those due are all told before one is killed. That takes `time` at most, or until
/// `left`, after which none is told, and only a shell that was stopped is killed.
/// `on_linger` is told once who holds the caller up.
pub fn end_asked(
    asked: &mut [Asked<'_>],
    time: Duration,
    left: &dyn Fn() -> bool,
    on_linger: impl FnOnce(&[&str]),
) {
    let start = Instant::now();
    let mut on_linger = Some(on_linger);
    loop {
        let left = left();
        let now = Instant::now();
        let over = now >= start + time;
        let mut going = Vec::new();
        for one in &mut *asked {
            if !left && !one.host.exit_is_in() {
                one.tell_once_known(start, now, time);
            }
        }
        for one in &mut *asked {
            if one.host.exit_is_in() {
                continue;
            }
            if left {
                one.leave();
            } else if one.goes_on(start, now, over) {
                going.push(one.name.as_str());
            }
        }
        if going.is_empty() || over {
            break;
        }
        if start.elapsed() >= LINGER_NARRATE_AFTER
            && let Some(notify) = on_linger.take()
        {
            notify(&going);
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    for one in asked {
        one.host.closed = true;
    }
}

/// How long a program [asked to end](PtyHost::ask_to_end) has to, as a quit gives any.
const ASKED_GRACE: Duration = Duration::from_millis(250);

#[cfg(test)]
thread_local! {
    /// What this thread has sent to end programs, in order.
    static ASKED: std::cell::RefCell<Vec<JarSignal>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// What this thread has sent to end programs since last asked, in order.
#[cfg(test)]
pub fn take_asked() -> Vec<JarSignal> {
    ASKED.take()
}

/// How long a child may linger after SIGTERM before
/// [`PtyHost::shutdown_reporting`] fires its `on_linger` hook. Above the
/// common case (well-behaved children exit within a few ms of SIGTERM) so a
/// clean exit narrates nothing, but well under the 250 ms grace so a genuine
/// staller is named with time to read it.
const LINGER_NARRATE_AFTER: Duration = Duration::from_millis(50);

/// How long [`PtyHost::shutdown_or_leave`] waits for the exit of a program it
/// killed: as long as a jar's host does (`jar::link`'s `EXIT_WAIT`).
const KILLED_WAIT: Duration = Duration::from_secs(2);

#[cfg(test)]
mod tests {
    use std::os::unix::process::CommandExt;
    use std::process::{Child, Command, Stdio};

    use super::*;
    use crate::fork_lock::Fork;
    use crate::patience::Patience;

    /// A host whose program, `cat`, is this process's own child on a PTY.
    fn host() -> PtyHost {
        let mut spec = super::super::stray_tests::spec();
        spec.command = "exec cat";
        PtyHost::spawn(spec).expect("cat on a PTY")
    }

    /// A process that leads a group of its own, and stands for whatever was
    /// given a number that a host's program had.
    struct Stranger(Child);

    impl Stranger {
        fn new() -> Self {
            let mut cat = Command::new("cat");
            cat.stdin(Stdio::piped()).stdout(Stdio::null());
            Self(cat.process_group(0).fork_spawn().expect("a stranger"))
        }
    }

    impl Drop for Stranger {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    /// A job of a test's own, killed as the test ends if it still runs.
    struct Job(u32);

    impl Drop for Job {
        fn drop(&mut self) {
            if crate::sysinfo::pid_alive(self.0) {
                super::super::kill_group(self.0, rustix::process::Signal::KILL);
            }
        }
    }

    /// A child whose exit was taken, its pid another process's since.
    #[derive(Debug)]
    struct Reaped(u32);

    impl portable_pty::ChildKiller for Reaped {
        fn kill(&mut self) -> std::io::Result<()> {
            Ok(())
        }
        fn clone_killer(&self) -> Box<dyn portable_pty::ChildKiller + Send + Sync> {
            Box::new(Self(self.0))
        }
    }

    impl portable_pty::Child for Reaped {
        fn try_wait(&mut self) -> std::io::Result<Option<portable_pty::ExitStatus>> {
            Ok(Some(portable_pty::ExitStatus::with_exit_code(0)))
        }
        fn wait(&mut self) -> std::io::Result<portable_pty::ExitStatus> {
            Ok(portable_pty::ExitStatus::with_exit_code(0))
        }
        fn process_id(&self) -> Option<u32> {
            Some(self.0)
        }
    }

    /// fish ends at a `SIGTERM` before it hangs up its jobs, so it is never
    /// sent one with the hangup; any other shell at a prompt is, for what it
    /// runs in its own group. A program that is no such shell gets no hangup.
    #[test]
    fn each_shell_is_asked_to_end_in_its_own_way() {
        use JarSignal::{Hangup, Terminate};
        let asks_at_prompt = |command| Asks::of(command).given(Some(true));
        for fish in ["fish", "/usr/bin/fish -l", "FOO=1 fish"] {
            assert_eq!(asks_at_prompt(fish), [Hangup], "{fish}");
        }
        for shell in ["bash", "zsh -l", "sh", "/bin/dash"] {
            assert_eq!(asks_at_prompt(shell), [Terminate, Hangup], "{shell}");
        }
        for other in ["claude", "fish -c x", "sudo -s", "bash run.sh"] {
            assert_eq!(asks_at_prompt(other), [Terminate], "{other}");
        }
    }

    /// Once a program's exit was taken, its pid may be another process's: no
    /// signal goes to it, by `:pause`, by `^C` or as the host is dropped.
    #[test]
    fn a_program_whose_exit_was_taken_is_signalled_no_more() {
        let mut stranger = Stranger::new();
        let mut host = host();
        let mut own = std::mem::replace(&mut host.child, Box::new(Reaped(stranger.0.id())));
        own.kill().expect("end cat");
        own.wait().expect("reap cat");
        host.exit_status = Some(portable_pty::ExitStatus::with_exit_code(0));

        let paused = host.signal(JarSignal::Stop);
        let stopped = crate::proc_group::has_stopped(stranger.0.id());
        let interrupted = host.signal_foreground(JarSignal::Interrupt);
        drop(host);
        let killed = stranger.0.try_wait().expect("look at the stranger");
        assert!(!stopped, "the pause stopped another program");
        assert!(killed.is_none(), "another program was ended: {killed:?}");
        assert!(paused.is_err() && interrupted.is_err(), "it said it went");
    }

    /// A kill reaches the job in front too, as a jar's does: one that ignores
    /// the hangup its shell's end sends would run on unseen.
    #[test]
    fn a_kill_reaches_the_job_in_front_of_the_program() {
        let dir = tempfile::tempdir().expect("a directory");
        let (up, job) = (dir.path().join("up"), dir.path().join("job"));
        let body = format!(
            "trap '' HUP TERM\necho $$ > {}\nexec tail -f /dev/null\n",
            up.display()
        );
        crate::fork_lock::write_file(&job, body).expect("write the job");
        let command = format!("exec bash --noprofile --norc -ic 'sh {}; :'", job.display());
        let mut spec = super::super::stray_tests::spec();
        spec.command = &command;
        let mut host = PtyHost::spawn(spec).expect("a shell on a PTY");
        let mut patience = Patience::new("the job to run");
        let job = loop {
            let noted = std::fs::read_to_string(&up).unwrap_or_default();
            if let Some(pid) = noted.strip_suffix('\n').and_then(|p| p.parse().ok()) {
                break pid;
            }
            patience.tick(|| format!("it noted {noted:?}"));
            std::thread::sleep(Duration::from_millis(10));
        };
        let _ends = Job(job);
        assert_ne!(Some(job), host.process_id(), "premise: a job of its own");
        assert_eq!(host.foreground_pgrp(), Some(job), "premise: in front");
        host.shutdown(Duration::from_millis(50));
        let mut patience = Patience::new("the job in front to end with its shell");
        while crate::sysinfo::pid_alive(job) {
            patience.tick(|| format!("{job} runs on"));
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

#[cfg(test)]
#[path = "asked_tests.rs"]
mod asked_tests;
