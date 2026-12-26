//! Programs that end beside the loop: a closed or restarted tab's, a killed
//! capture's, one whose tab closed while it started or was taken back. Each
//! is ended on a thread of its own (SIGTERM, a grace, SIGKILL), so no close
//! holds the loop, and counted here until that thread is done.
//!
//! A thread ends with its process, so a quit and a handover wait for every one
//! (`App::see_closes_out`): else the kill is never sent, and the program runs
//! on with no tab (#2468, #2492). That wait has no clock of its own. Each
//! thread's waits have theirs, a tab's at a quit: the grace, the wait for a
//! killed program's exit, and for the jar to take what was queued for it.

use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError, mpsc};
use std::time::{Duration, Instant};

use super::Pane;
use super::jar::LeftJar;
use super::jar::remote::{FarTab, end_there};
use super::pty_host::PtyHost;

/// How long a closed tab's program has to end once asked.
const CLOSE_GRACE: Duration = Duration::from_millis(250);

/// The programs still ending, shared with the thread that ends each.
#[derive(Clone, Default)]
pub struct Closes(Arc<Shared>);

#[derive(Default)]
struct Shared {
    state: Mutex<State>,
    ended: Condvar,
}

#[derive(Default)]
struct State {
    next: u64,
    going: Vec<(u64, String)>,
    unseen: Vec<Unseen>,
    /// Since when spyc has been leaving.
    leaving: Option<Instant>,
}

/// A program whose end wasn't seen: it may run on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unseen {
    /// Its tab or capture, and its pid.
    pub what: String,
    /// What its jar never took of what spyc sent it, by kind; empty when it
    /// took everything, the kill too.
    pub unsent: String,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// One close under way: counted until this drops, a panic of its thread's
/// included.
struct Going {
    closes: Closes,
    id: u64,
}

impl Going {
    fn end_far(&self, what: String, far: &FarTab) {
        if let Err(why) = end_there(far) {
            self.closes.0.lock().unseen.push(Unseen {
                what: format!("{what} (on {}: {why})", far.host),
                unsent: String::new(),
            });
        }
    }
}

impl Drop for Going {
    fn drop(&mut self) {
        self.closes.0.lock().going.retain(|(id, _)| *id != self.id);
        self.closes.0.ended.notify_all();
    }
}

/// What a close ends.
pub enum Closed {
    Host(Box<PtyHost>),
    /// A tab's: its parser is stopped on the close's thread, as that can take
    /// a moment too.
    Pane(Box<Pane>),
}

impl From<PtyHost> for Closed {
    fn from(host: PtyHost) -> Self {
        Self::Host(Box::new(host))
    }
}

impl Closed {
    fn into_host(self) -> PtyHost {
        match self {
            Self::Host(host) => *host,
            Self::Pane(pane) => pane.take_host(),
        }
    }
}

impl Closes {
    /// Count the close of `what` until what this returns drops.
    fn begin(&self, what: String) -> Going {
        let mut state = self.0.lock();
        state.next += 1;
        let id = state.next;
        state.going.push((id, what));
        drop(state);
        Going {
            closes: self.clone(),
            id,
        }
    }

    /// End the program of `closed`, which `what` names, on a thread of its
    /// own, given `grace` to end once asked.
    pub fn end_off_loop(&self, grace: Duration, what: String, closed: Closed) {
        let going = self.begin(what.clone());
        std::thread::spawn(move || {
            let mut host = closed.into_host();
            if let Some(unseen) = end_program(what, &mut host, grace) {
                going.closes.0.lock().unseen.push(unseen);
            }
            // Its drop signals what still runs, so before the count goes.
            drop(host);
            drop(going);
        });
    }

    /// [`Self::end_off_loop`] for a tab on another host, `far` what it may run
    /// there: what the tab's own connection didn't see end is ended through
    /// its host, and named when that can't say it has.
    pub fn end_far_off_loop(&self, grace: Duration, what: String, pane: Pane, far: FarTab) {
        let going = self.begin(what.clone());
        std::thread::spawn(move || {
            let mut host = pane.take_host();
            let _ = end_program(what.clone(), &mut host, grace);
            let ended = host.saw_program_end();
            drop(host);
            if ended {
                far.saw_far_end();
            } else {
                going.end_far(what, &far);
            }
            drop(going);
        });
    }

    /// End what `far`, the tab `what`, may still run on its host.
    pub fn end_far(&self, what: String, far: FarTab) {
        let going = self.begin(what.clone());
        std::thread::spawn(move || {
            going.end_far(what, &far);
            drop(going);
        });
    }

    /// End the program in the jar `left` names, which a start for the tab
    /// `what` was to take back or end first, on a thread of its own. One
    /// whose end isn't seen is named with its jar, and why. What is returned
    /// receives once it has ended, and never otherwise.
    pub fn end_in_its_jar(&self, what: String, left: LeftJar) -> mpsc::Receiver<()> {
        let going = self.begin(what.clone());
        let (ended, seen) = mpsc::channel();
        std::thread::spawn(move || {
            match left.end_its_program(CLOSE_GRACE, || going.closes.0.lock().leaving) {
                // Nobody may wait to hear it.
                Ok(true) => {
                    let _ = ended.send(());
                }
                Ok(false) => {}
                Err(e) => {
                    let jar = left.socket.display();
                    going.closes.0.lock().unseen.push(Unseen {
                        what: format!("{what} (in its jar at {jar}: {e:#})"),
                        unsent: String::new(),
                    });
                }
            }
            drop(going);
        });
        seen
    }

    /// spyc leaves: from now on a jar that doesn't answer holds it no longer
    /// than one that never reports a landed tab's exit.
    pub fn leaving(&self) {
        self.0.lock().leaving.get_or_insert_with(Instant::now);
    }

    /// What is still ending, by name.
    pub fn going(&self) -> Vec<String> {
        let state = self.0.lock();
        state.going.iter().map(|(_, what)| what.clone()).collect()
    }

    /// Wait for every close to be done: each program whose end was never
    /// seen, once.
    pub fn wait(&self) -> Vec<Unseen> {
        self.leaving();
        let mut state = self
            .0
            .ended
            .wait_while(self.0.lock(), |state| !state.going.is_empty())
            .unwrap_or_else(PoisonError::into_inner);
        std::mem::take(&mut state.unseen)
    }
}

impl super::tabs::TabEntry {
    /// The tab goes to another spyc, its program running on: one on another
    /// host starts nothing more there from here on, and its close ends nothing
    /// there. Whether that ended a connection its start had just made; the
    /// caller ends a landed pane's, once what is queued for it has gone.
    pub(crate) fn lets_far_go(&self) -> bool {
        let Some(far) = &self.info.far else {
            return false;
        };
        if self.pane.starting() {
            far.lets_far_start_go()
        } else {
            let _ = far.pass_on();
            false
        }
    }

    /// Whether it waits for its host, which may never answer: that holds up
    /// no handover and no move, as the next spyc asks the host for it.
    pub(crate) const fn waits_for_its_host(&self) -> bool {
        self.info.far.is_some() && self.pane.starting()
    }

    /// How many bytes typed into it, on another host, reached no program for
    /// sure.
    pub(crate) fn undelivered_input(&self) -> usize {
        (self.info.far.as_ref()).map_or(0, |_| self.pane.undelivered_input())
    }

    /// [`Self::undelivered_input`], when the user wasn't told of that many as
    /// the tab was to move; told by this.
    pub(crate) fn undelivered_unsaid(&self) -> Option<usize> {
        (self.info.far.as_ref()).and_then(|_| self.pane.undelivered_unsaid())
    }

    /// The host its program may run on yet, its pane showing none: its link
    /// dropped, say. `None` once its end was seen, and for a tab of this machine.
    pub(crate) fn may_run_unseen_on(&mut self) -> Option<&str> {
        self.pane.try_harvest_exit_status();
        let far = self.info.far.as_ref()?;
        let shows_none = self.pane.is_closed() && !self.pane.starting();
        (shows_none && !self.pane.host.saw_program_end() && far.jar().may_run())
            .then_some(far.host.as_str())
    }

    /// End the closed tab's program off the loop, named by its label.
    pub(super) fn end_off_loop(self, closes: &Closes) {
        let what = format!("tab {}", self.info.shown_label());
        // Told before the thread runs, so its start sends nothing more.
        if let Some(far) = self.info.far.as_ref().and_then(FarTab::close) {
            self.pane
                .shutdown_far_detached(CLOSE_GRACE, what, closes, far);
            return;
        }
        self.pane.shutdown_detached(CLOSE_GRACE, what, closes);
    }
}

/// End `host`'s program, and once its jar has what spyc queued for it, the
/// word of an exit read or the kill, end that connection. The program, when
/// it ran and no end of it was seen.
fn end_program(what: String, host: &mut PtyHost, grace: Duration) -> Option<Unseen> {
    let pid = host.process_id();
    let unseen = host.end_unless_restarted(grace)?;
    let unsent = host.close_jar_and_wait(Instant::now() + super::jar::WRITE_STALL);
    unseen.then(|| Unseen {
        what: pid.map_or_else(|| what.clone(), |pid| format!("{what} (pid {pid})")),
        unsent: unsent
            .filter(|unsent| !unsent.is_empty())
            .map_or_else(String::new, |unsent| unsent.to_string()),
    })
}

#[cfg(test)]
#[path = "closes_tests.rs"]
mod tests;
