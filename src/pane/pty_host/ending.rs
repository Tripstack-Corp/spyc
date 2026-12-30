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
//! hangup is for what a shell runs in its own group, as in `x=$(server)`.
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
use std::time::{Duration, Instant};

use spyc_jar::proto::JarSignal;

use super::reap::END_GRACE;
use super::{ProgramEnd, PtyHost};
use crate::pane::jar::Lost;

/// What asks the program of a pane that runs `command` to end while it is a
/// shell itself in front of its terminal: empty when it is no shell at a
/// prompt. fish, which a `SIGTERM` ends before it hangs up its jobs, gets the
/// hangup alone.
pub(in crate::pane) fn asks_at_prompt(command: &str) -> &'static [JarSignal] {
    if !crate::shell::command_is_shell_prompt(command) {
        &[]
    } else if crate::shell::command_is_fish(command) {
        &[JarSignal::Hangup]
    } else {
        &[JarSignal::Terminate, JarSignal::Hangup]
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
        let asks: &[JarSignal] = if outlived {
            &[JarSignal::Hangup]
        } else if self.shell_is_in_front(grace) {
            self.at_prompt
        } else {
            &[JarSignal::Terminate]
        };
        #[cfg(unix)]
        for signal in asks {
            self.signal_group(pid, *signal);
        }
        if self.ends_within(grace, on_linger) {
            return;
        }
        #[cfg(unix)]
        self.signal_group(pid, JarSignal::Kill);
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

    /// Whether the program is a shell the user types at and is itself in front
    /// of its terminal, as its jar, asked for at most `wait`, says it is now.
    /// "Can't tell" is no.
    fn shell_is_in_front(&self, wait: Duration) -> bool {
        if self.at_prompt.is_empty() {
            return false;
        }
        if let Some(jar) = &self.jar {
            return jar.program_is_in_front(wait);
        }
        let front = self.foreground_pgrp();
        front.is_some() && front == self.process_id()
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

/// How long a child may linger after SIGTERM before
/// [`PtyHost::shutdown_reporting`] fires its `on_linger` hook. Above the
/// common case (well-behaved children exit within a few ms of SIGTERM) so a
/// clean exit narrates nothing, but well under the 250 ms grace so a genuine
/// staller is named with time to read it.
const LINGER_NARRATE_AFTER: Duration = Duration::from_millis(50);

/// How long [`PtyHost::shutdown_or_leave`] waits for the exit of a program it
/// killed: as long as a jar's host does (`jar::link`'s `EXIT_WAIT`).
const KILLED_WAIT: Duration = Duration::from_secs(2);
