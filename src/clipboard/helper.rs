//! Hands a text to a clipboard helper, and knows when it has it: once the
//! helper has ended well, or, for one that stays to serve the text as an X11
//! helper can, once it has read the last byte. No clock decides either.
//!
//! So a helper that never reads never has it. It runs on until the next copy,
//! which ends it, or the end of spyc: copies take their turn ([`Copies`]), and
//! the clipboard keeps the newest. A helper runs in a process group of its own, so
//! a script ends with the programs it runs, and none of them is left to take
//! the start of a text for all of it.

use std::io::{self, PipeReader, Write as _};
use std::os::unix::process::CommandExt as _;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{Receiver, TryRecvError};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError, mpsc};
use std::time::Duration;

/// Between two looks at a helper: soon after it starts, later less often.
const FIRST_LOOK: Duration = Duration::from_millis(2);
const LAST_LOOK: Duration = Duration::from_millis(50);
/// At one that has read all and stays, perhaps for hours.
const LAST_LOOK_ONCE_READ: Duration = Duration::from_secs(60);

/// How long the end of spyc waits for a helper to read its text, then for one
/// that didn't to be ended.
const AT_THE_END: Duration = Duration::from_millis(300);

/// The copies under way.
#[derive(Default)]
pub struct Copies {
    state: Mutex<State>,
    changed: Condvar,
}

#[derive(Default)]
struct State {
    /// Counts what [`Copies::note`] changed.
    changes: u64,
    /// The number of the newest copy. An older one gives up.
    newest: u64,
    /// A helper runs.
    at_work: bool,
    /// The copies whose helper hasn't read all of its text.
    unread: usize,
    /// spyc ends.
    ending: bool,
}

/// One copy, from the key to its helper's answer.
pub struct Copying {
    copies: Arc<Copies>,
    number: u64,
    unread: bool,
    at_work: bool,
    /// The changes there were as its last wait ended.
    seen: u64,
}

/// What became of a copy.
#[derive(Debug, PartialEq, Eq)]
pub enum Copied {
    /// The helper has the text.
    Taken,
    /// A newer copy took its place, or spyc ends.
    GivenUp,
}

impl Copies {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Change what is known, and tell who waits for it.
    fn note(&self, change: impl FnOnce(&mut State)) {
        let mut state = self.lock();
        change(&mut state);
        state.changes += 1;
        drop(state);
        self.changed.notify_all();
    }

    /// Begin a copy, which takes the place of any other whose helper doesn't
    /// have its text.
    pub fn begin(self: &Arc<Self>) -> Copying {
        let (mut number, mut seen) = (0, 0);
        self.note(|state| {
            state.newest += 1;
            state.unread += 1;
            number = state.newest;
            seen = state.changes + 1;
        });
        Copying {
            copies: Arc::clone(self),
            number,
            unread: true,
            at_work: false,
            seen,
        }
    }

    /// A copy is made without a helper: it takes the place of any other.
    pub fn overtake(&self) {
        self.note(|state| state.newest += 1);
    }

    /// spyc ends: give a helper that reads the time to get all of its text, and
    /// end one that hasn't been sent it all, lest it takes the part it has for
    /// the whole. Whether a helper hasn't read its text.
    pub fn end(&self) -> bool {
        let unread = |state: &mut State| state.unread > 0;
        let wait = |state| {
            let waited = self.changed.wait_timeout_while(state, AT_THE_END, unread);
            waited.unwrap_or_else(PoisonError::into_inner).0
        };
        let lost = wait(self.lock()).unread > 0;
        self.note(|state| state.ending = true);
        drop(wait(self.lock()));
        lost
    }
}

impl Copying {
    const fn is_given_up(&self, state: &State) -> bool {
        state.newest != self.number || state.ending
    }

    /// Whether another copy took its place.
    pub fn is_given_up_now(&self) -> bool {
        self.is_given_up(&self.copies.lock())
    }

    /// Wait until no other helper runs. `false` if this copy is
    /// given up first.
    fn take_a_turn(&mut self) -> bool {
        if self.at_work {
            return true;
        }
        let copies = Arc::clone(&self.copies);
        let waits = |state: &mut State| state.at_work && !self.is_given_up(state);
        let mut state = copies
            .changed
            .wait_while(copies.lock(), waits)
            .unwrap_or_else(PoisonError::into_inner);
        let is_its_own = !self.is_given_up(&state);
        state.at_work |= is_its_own;
        drop(state);
        self.at_work = is_its_own;
        is_its_own
    }

    /// The helper has read all of the text.
    fn is_read(&mut self) {
        if std::mem::take(&mut self.unread) {
            self.copies.note(|state| state.unread -= 1);
        }
    }

    /// The helper has ended.
    fn is_done(&mut self) {
        self.is_read();
        if std::mem::take(&mut self.at_work) {
            self.copies.note(|state| state.at_work = false);
        }
    }

    /// Wait for a change since the last wait, at most `look`, which is longer the
    /// next time, up to `longest`.
    fn wait(&mut self, look: &mut Duration, longest: Duration) {
        let seen = self.seen;
        let none = |state: &mut State| state.changes == seen;
        let changed = &self.copies.changed;
        let waited = changed.wait_timeout_while(self.copies.lock(), *look, none);
        self.seen = waited.unwrap_or_else(PoisonError::into_inner).0.changes;
        *look = (*look * 2).min(longest);
    }
}

impl Drop for Copying {
    fn drop(&mut self) {
        self.is_done();
    }
}

/// A helper that runs, and the text on its way to it.
struct Helper {
    child: Child,
    /// The other end of what it reads: what is unread shows there. It is let go
    /// of once the helper has ended, so that a write to no reader fails.
    pipe: Option<PipeReader>,
    written: Receiver<io::Result<()>>,
}

impl Helper {
    fn start(
        prog: &str,
        args: &[&str],
        text: &Arc<String>,
        copies: &Arc<Copies>,
    ) -> io::Result<Self> {
        // Nothing it prints may land on the screen; its exit status says how it
        // went.
        let (pipe, mut to_it) = io::pipe()?;
        let mut command = Command::new(prog);
        command
            .args(args)
            .stdin(pipe.try_clone()?)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .process_group(0);
        let child = crate::fork_lock::forking(|| command.spawn())?;
        // It holds an end the helper reads from.
        drop(command);
        let (done, written) = mpsc::channel();
        let mut helper = Self {
            child,
            pipe: Some(pipe),
            written,
        };
        let (text, copies) = (Arc::clone(text), Arc::clone(copies));
        // On a thread of its own, as a write waits for its reader.
        let writes = std::thread::Builder::new().spawn(move || {
            let wrote = to_it.write_all(text.as_bytes());
            drop(to_it);
            let _ = done.send(wrote);
            copies.note(|_| ());
        });
        if let Err(e) = writes {
            helper.end();
            return Err(e);
        }
        Ok(helper)
    }

    /// How the write went, once it has.
    fn write_ended(&self) -> Option<io::Result<()>> {
        match self.written.try_recv() {
            Ok(wrote) => Some(wrote),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => {
                Some(Err(io::Error::other("the write to it stopped")))
            }
        }
    }

    fn has_read_all(&self) -> bool {
        let unread = self.pipe.as_ref().map(rustix::io::ioctl_fionread);
        unread.is_some_and(|unread| unread.is_ok_and(|bytes| bytes == 0))
    }

    /// End it and what it runs. Once it has ended, its group may be another's.
    fn end(&mut self) {
        if self.pipe.is_none() {
            return;
        }
        let group = rustix::process::Pid::from_child(&self.child);
        let _ = rustix::process::kill_process_group(group, rustix::process::Signal::KILL);
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Run `prog args` with `text` as its input, until it ends. `taken` is called
/// once it has the text, if it stays: how it ends then is only said if badly.
///
/// An error is why it doesn't have the text, `NotFound` if there is no `prog`.
pub fn run(
    prog: &str,
    args: &[&str],
    text: &Arc<String>,
    copying: &mut Copying,
    taken: &mut dyn FnMut(),
) -> io::Result<Copied> {
    if !copying.take_a_turn() {
        return Ok(Copied::GivenUp);
    }
    let mut helper = Helper::start(prog, args, text, &copying.copies)?;
    let failed = |status| {
        Err(io::Error::other(format!(
            "{prog} exited unsuccessfully: {status}"
        )))
    };
    let (mut wrote, mut read, mut ended, mut look) = (None, false, false, FIRST_LOOK);
    loop {
        if wrote.is_none() {
            wrote = helper.write_ended();
        }
        if !ended && let Some(status) = helper.child.try_wait()? {
            // Why it failed says more than the write that broke off. Another
            // copy ends an X11 helper: its text is no longer the clipboard's.
            if !(status.success() || (read && copying.is_given_up_now())) {
                return failed(status);
            }
            ended = true;
            helper.pipe = None;
        }
        match wrote.take() {
            Some(Err(e)) => {
                helper.end();
                return Err(e);
            }
            Some(Ok(())) if ended => return Ok(Copied::Taken),
            Some(Ok(())) if !read && helper.has_read_all() => {
                read = true;
                copying.is_read();
                taken();
                wrote = Some(Ok(()));
            }
            as_it_was => wrote = as_it_was,
        }
        let (given_up, ending) = {
            let state = copying.copies.lock();
            (copying.is_given_up(&state), state.ending)
        };
        if given_up {
            // One that has read its text may not have stored it yet: ended, it
            // can't do so over a newer one.
            // It has all it needs in its pipe, whether spyc is there or not.
            if !(ending && wrote.is_some()) {
                helper.end();
            }
            return Ok(Copied::GivenUp);
        }
        copying.wait(
            &mut look,
            if read { LAST_LOOK_ONCE_READ } else { LAST_LOOK },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A copy looks at its helper with the lock let go, then waits for a
    /// change: one that comes in between ends the wait too.
    #[test]
    fn a_change_since_the_last_look_ends_the_wait() {
        for change in [|c: &Copies| c.overtake(), |c: &Copies| c.note(|_| ())] {
            let copies = Arc::<Copies>::default();
            let mut copying = copies.begin();
            change(&copies);
            let waits = std::thread::spawn(move || {
                let mut look = crate::patience::HANG_GUARD * 2;
                copying.wait(&mut look, Duration::MAX);
            });
            crate::patience::until("the wait to end", Duration::from_millis(1), || {
                waits.is_finished()
            });
        }
    }
}
