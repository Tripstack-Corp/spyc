//! Hands a text to a clipboard helper, and knows when it has it: once the
//! helper has ended well, or, for one that stays to serve the text as an X11
//! helper can, once it has read the last byte. No clock decides either.
//!
//! So a helper that never reads never has it. It runs on until the next copy,
//! which ends it, or the end of spyc: copies take their turn ([`Copies`]), and
//! the clipboard keeps the newest. A script ends with the programs it runs
//! ([`programs`]), and none of them is left to take the start of a text for all
//! of it, not even when a signal ends spyc ([`unsent`]).
//!
//! A helper that has its text is stopped for the next copy, not ended: it may be
//! what serves the clipboard, and may not have stored the text yet. It ends once
//! the newer copy is on the clipboard, and goes on if that one fails.

mod programs;
mod unsent;
pub use programs::Group;
pub use unsent::end_from_a_signal_handler;

use programs::Programs;
use unsent::Unsent;

use std::collections::BTreeSet;
use std::io::{self, PipeReader, Write as _};
use std::os::unix::process::CommandExt as _;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::mpsc::{Receiver, TryRecvError};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError, mpsc};
use std::time::Duration;

/// Between two looks at a helper: soon after it starts, later less often.
const FIRST_LOOK: Duration = Duration::from_millis(2);
const LAST_LOOK: Duration = Duration::from_millis(50);
/// At one that has read all and stays, perhaps for hours.
const LAST_LOOK_ONCE_READ: Duration = Duration::from_secs(60);

/// How long the end of spyc waits for a helper to read its text, then for one
/// that didn't to be ended and for the user's command to end.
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
    /// The number of the newest copy. An older one whose helper hasn't read its
    /// text gives up.
    newest: u64,
    /// The copies that aren't over.
    under_way: BTreeSet<u64>,
    /// The newest copy known to be on the clipboard. An older one is over.
    on_the_clipboard: u64,
    /// A helper runs, and isn't stopped for a newer copy.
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

/// How a copy stands to the others.
enum Standing {
    /// It goes on.
    Goes,
    /// Its helper has the text, and a newer copy is under way.
    Behind,
    /// A newer copy has taken its place.
    Over,
    /// spyc ends.
    Ending,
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
            state.under_way.insert(number);
        });
        Copying {
            copies: Arc::clone(self),
            number,
            unread: true,
            at_work: false,
            seen,
        }
    }

    /// The terminal was sent a copy: it takes the place of any other.
    pub fn overtake(&self) {
        self.note(|state| {
            state.newest += 1;
            state.on_the_clipboard = state.newest;
        });
    }

    /// spyc ends: give a helper that reads the time to get all of its text, and
    /// end one that hasn't been sent it all, lest it takes the part it has for
    /// the whole. Then give a command of the user's the time to end. Whether the
    /// newest copy may be lost: an older one is given up, however long it takes.
    pub fn end(&self) -> bool {
        let wait = |waits: fn(&mut State) -> bool| {
            let waited = (self.changed).wait_timeout_while(self.lock(), AT_THE_END, waits);
            waited.unwrap_or_else(PoisonError::into_inner).0
        };
        let newest_waits =
            |state: &mut State| state.unread > 0 && state.on_the_clipboard < state.newest;
        let lost = newest_waits(&mut wait(newest_waits));
        self.note(|state| state.ending = true);
        // One stopped for a copy that is lost goes on first.
        drop(wait(|state| !state.under_way.is_empty()));
        lost
    }
}

impl Copying {
    const fn is_given_up(&self, state: &State) -> bool {
        state.newest != self.number || state.ending
    }

    /// How it stands, its helper having `read` the text or not.
    fn standing(&self, read: bool) -> Standing {
        let state = self.copies.lock();
        let newer = state.under_way.last() > Some(&self.number);
        let is_kept = if read {
            state.on_the_clipboard <= self.number
        } else {
            state.newest == self.number
        };
        if !is_kept {
            Standing::Over
        } else if newer {
            Standing::Behind
        } else if state.ending {
            Standing::Ending
        } else {
            Standing::Goes
        }
    }

    /// The text is on the clipboard, for all that spyc can tell.
    fn is_on_the_clipboard(&self) {
        // Said once: a change ends each wait, its own too.
        if self.copies.lock().on_the_clipboard < self.number {
            self.copies
                .note(|state| state.on_the_clipboard = state.on_the_clipboard.max(self.number));
        }
    }

    /// Leave the turn to a newer copy, its own helper stopped. Whether that one
    /// failed, and this one goes on.
    fn stands_aside(&mut self) -> bool {
        // For one that stands aside for this one, whose text has been read.
        self.is_on_the_clipboard();
        self.leave_the_turn();
        let copies = Arc::clone(&self.copies);
        let number = self.number;
        let waits = |state: &mut State| {
            state.on_the_clipboard <= number && state.under_way.last() > Some(&number)
        };
        let mut state = copies
            .changed
            .wait_while(copies.lock(), waits)
            .unwrap_or_else(PoisonError::into_inner);
        let goes_on = state.on_the_clipboard <= number;
        state.at_work |= goes_on;
        drop(state);
        self.at_work = goes_on;
        goes_on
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

    /// Copy without a helper, as an image is: `put` what `make` makes on the clipboard, in
    /// this copy's turn, so that no two are made at once. One that a newer copy takes the
    /// place of, or that spyc ends before, isn't put there.
    pub fn without_a_helper<T>(
        &mut self,
        make: impl FnOnce() -> io::Result<T>,
        put: impl FnOnce(T) -> io::Result<()>,
    ) -> io::Result<Copied> {
        if !self.take_a_turn() {
            return Ok(Copied::GivenUp);
        }
        let made = make();
        if self.is_given_up(&self.copies.lock()) {
            return Ok(Copied::GivenUp);
        }
        put(made?)?;
        self.is_on_the_clipboard();
        // The newer one is what the user hears of.
        let is_newest = !self.is_given_up(&self.copies.lock());
        Ok(if is_newest {
            Copied::Taken
        } else {
            Copied::GivenUp
        })
    }

    /// The helper has read all of the text.
    fn is_read(&mut self) {
        if std::mem::take(&mut self.unread) {
            self.copies.note(|state| state.unread -= 1);
        }
    }

    /// It is over.
    fn is_done(&mut self) {
        self.is_read();
        self.leave_the_turn();
        let number = self.number;
        self.copies.note(|state| {
            state.under_way.remove(&number);
        });
    }

    fn leave_the_turn(&mut self) {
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
    programs: Programs,
    unsent: Unsent,
    /// The other end of what it reads: what is unread shows there. It is let go
    /// of once the helper has ended, so that a write to no reader fails.
    pipe: Option<PipeReader>,
    written: Receiver<io::Result<()>>,
}

impl Helper {
    /// `None` if a signal ends spyc.
    fn start(
        group: Group,
        prog: &str,
        args: &[&str],
        text: &Arc<String>,
        copies: &Arc<Copies>,
    ) -> io::Result<Option<Self>> {
        // Nothing it prints may land on the screen; its exit status says how it
        // went.
        let (pipe, mut to_it) = io::pipe()?;
        let mut command = Command::new(prog);
        command
            .args(args)
            .stdin(pipe.try_clone()?)
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        if group == Group::Its {
            command.process_group(0);
        }
        let Some(starting) = Unsent::starts() else {
            return Ok(None);
        };
        let child = crate::fork_lock::forking(|| command.spawn());
        let child = child.inspect_err(|_| starting.is_over())?;
        let unsent = Unsent::is(&child, group);
        // It holds an end the helper reads from.
        drop(command);
        let (done, written) = mpsc::channel();
        let mut helper = Self {
            programs: Programs::of(&child, group),
            child,
            unsent,
            pipe: Some(pipe),
            written,
        };
        let (text, copies) = (Arc::clone(text), Arc::clone(copies));
        // On a thread of its own, as a write waits for its reader.
        let writes = std::thread::Builder::new().spawn(move || {
            let wrote = to_it.write_all(text.as_bytes());
            unsent.is_over();
            drop(to_it);
            let _ = done.send(wrote);
            copies.note(|_| ());
        });
        if let Err(e) = writes {
            helper.end();
            return Err(e);
        }
        Ok(Some(helper))
    }

    /// How it ended, once it has. Its pid and its group's may be another's then.
    fn ended(&mut self) -> io::Result<Option<ExitStatus>> {
        use rustix::process::{Pid, WaitId, WaitIdOptions, waitid};
        let look = WaitIdOptions::EXITED | WaitIdOptions::NOHANG | WaitIdOptions::NOWAIT;
        let answer = waitid(WaitId::Pid(Pid::from_child(&self.child)), look)?;
        // macOS answers for a stopped child too, though not asked.
        if answer.is_none_or(|it| it.stopped()) {
            return Ok(None);
        }
        self.unsent.is_over();
        let status = self.child.wait()?;
        self.pipe = None;
        Ok(Some(status))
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

    /// Stop it for a newer copy, until that one is over. Whether it goes on then:
    /// not if it can't be stopped, as it could put its text there after the newer.
    fn stands_aside(&mut self, copying: &mut Copying, read: bool) -> bool {
        let is_behind = || matches!(copying.standing(read), Standing::Behind);
        let goes_on = if self.programs.stop(&is_behind) {
            copying.stands_aside()
        } else {
            // The newer one can be over by now, as spyc ends.
            matches!(copying.standing(read), Standing::Goes | Standing::Ending)
        };
        if goes_on {
            self.programs.go_on();
        }
        goes_on
    }

    /// End it and what it runs.
    fn end(&mut self) {
        if self.pipe.is_none() {
            return;
        }
        self.programs.end();
        self.unsent.is_over();
        let _ = self.child.wait();
    }
}

/// Run `prog args` in `group` with `text` as its input, until it ends. `taken` is
/// called once it has the text, if it stays: how it ends then is only said if badly.
///
/// An error is why it doesn't have the text, `NotFound` if there is no `prog`.
pub fn run(
    group: Group,
    prog: &str,
    args: &[&str],
    text: &Arc<String>,
    copying: &mut Copying,
    taken: &mut dyn FnMut(),
) -> io::Result<Copied> {
    if !copying.take_a_turn() {
        return Ok(Copied::GivenUp);
    }
    let Some(mut helper) = Helper::start(group, prog, args, text, &copying.copies)? else {
        return Ok(Copied::GivenUp);
    };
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
        if !ended && let Some(status) = helper.ended()? {
            if !status.success() {
                // Another copy ends an X11 helper: its text is no longer the
                // clipboard's.
                if read && !matches!(copying.standing(read), Standing::Goes) {
                    return Ok(Copied::GivenUp);
                }
                // This says more than the write that broke off.
                return failed(status);
            }
            ended = true;
        }
        match wrote.take() {
            Some(Err(e)) => {
                helper.end();
                return Err(e);
            }
            Some(Ok(())) if ended => {
                copying.is_on_the_clipboard();
                return Ok(Copied::Taken);
            }
            Some(Ok(())) if !read && helper.has_read_all() => {
                read = true;
                copying.is_read();
                taken();
                wrote = Some(Ok(()));
            }
            as_it_was => wrote = as_it_was,
        }
        match copying.standing(read) {
            Standing::Goes => {}
            Standing::Behind => {
                if !helper.stands_aside(copying, read) {
                    helper.end();
                    return Ok(Copied::GivenUp);
                }
            }
            // It has all it needs in its pipe, whether spyc is there or not. But the
            // end of a spyc that leads its session hangs up its group, and with it a
            // command of the user's, so that one has until `Copies::end` stops waiting.
            Standing::Ending if wrote.is_some() => {
                copying.is_on_the_clipboard();
                if group == Group::Its {
                    return Ok(Copied::GivenUp);
                }
                look = look.min(LAST_LOOK);
            }
            Standing::Over | Standing::Ending => {
                helper.end();
                return Ok(Copied::GivenUp);
            }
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

    /// Else the end of spyc says that a copy is lost which the terminal has.
    #[test]
    fn an_older_copy_still_made_as_spyc_ends_is_no_loss() {
        let copies = Arc::<Copies>::default();
        let _image = copies.begin();
        assert!(copies.end(), "premise: the newest copy isn't done");
        let copies = Arc::<Copies>::default();
        let _image = copies.begin();
        copies.overtake();
        assert!(!copies.end(), "the newest copy is on the clipboard");
    }

    #[test]
    fn a_copy_that_a_newer_one_overtakes_as_it_is_made_isnt_put_there() {
        for sent in [true, false] {
            let copies = Arc::<Copies>::default();
            let (mut image, mut newer) = (copies.begin(), None);
            let make = || {
                if sent {
                    copies.overtake();
                } else {
                    newer = Some(copies.begin());
                }
                Ok(())
            };
            let put = |()| panic!("the older copy came after the newer one");
            let copied = image.without_a_helper(make, put);
            assert_eq!(copied.unwrap(), Copied::GivenUp);
        }
    }

    /// The helper that serves an earlier text ends once an image is on the clipboard, and
    /// goes on when the image can't be put there.
    #[test]
    fn a_text_goes_on_unless_the_image_after_it_is_on_the_clipboard() {
        for is_put in [true, false] {
            let copies = Arc::<Copies>::default();
            let mut text = copies.begin();
            assert!(text.take_a_turn());
            text.is_read();
            let mut image = copies.begin();
            let stands = std::thread::spawn(move || text.stands_aside());
            let put = |()| {
                if is_put {
                    Ok(())
                } else {
                    Err(io::Error::other("no clipboard"))
                }
            };
            assert_eq!(image.without_a_helper(|| Ok(()), put).is_ok(), is_put);
            drop(image);
            assert_eq!(stands.join().unwrap(), !is_put);
        }
    }
}
