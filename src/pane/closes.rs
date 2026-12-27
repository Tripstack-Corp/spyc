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
use super::pty_host::PtyHost;
use crate::threads;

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
    fn process_id(&self) -> Option<u32> {
        match self {
            Self::Host(host) => host.process_id(),
            Self::Pane(pane) => pane.host.process_id(),
        }
    }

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
    /// own, given `grace` to end once asked. With no thread to be had it is
    /// killed at once, as its host drops, and is one whose end wasn't seen.
    pub fn end_off_loop(&self, grace: Duration, what: String, closed: Closed) {
        let going = self.begin(what.clone());
        let unseen = with_pid(&what, closed.process_id());
        let thread = threads::refusable(std::thread::Builder::new());
        let ending = thread.spawn(move || {
            let mut host = closed.into_host();
            if let Some(unseen) = end_program(what, &mut host, grace) {
                going.closes.0.lock().unseen.push(unseen);
            }
            // Its drop signals what still runs, so before the count goes.
            drop(host);
            drop(going);
        });
        if ending.is_err() {
            self.never_saw_end(unseen);
        }
    }

    fn never_saw_end(&self, what: String) {
        self.0.lock().unseen.push(Unseen {
            what,
            unsent: String::new(),
        });
    }

    /// End the program in the jar `left` names, which a start for the tab
    /// `what` was to take back or end first, on a thread of its own. One
    /// whose end isn't seen is named with its jar, and why. What is returned
    /// receives once it has ended, and never otherwise.
    pub fn end_in_its_jar(&self, what: String, left: LeftJar) -> mpsc::Receiver<()> {
        let going = self.begin(what.clone());
        let (ended, seen) = mpsc::channel();
        let (asked, jar) = (what.clone(), left.socket.clone());
        let thread = threads::refusable(std::thread::Builder::new());
        let ending = thread.spawn(move || {
            match left.end_its_program(CLOSE_GRACE, || going.closes.0.lock().leaving) {
                // Nobody may wait to hear it.
                Ok(true) => {
                    let _ = ended.send(());
                }
                Ok(false) => {}
                Err(e) => {
                    let jar = left.socket.display();
                    let unseen = format!("{what} (in its jar at {jar}: {e:#})");
                    going.closes.never_saw_end(unseen);
                }
            }
            drop(going);
        });
        if let Err(e) = ending {
            let (jar, why) = (jar.display(), threads::refused(&e));
            self.never_saw_end(format!("{asked} (in its jar at {jar}: {why})"));
        }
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
    /// End the closed tab's program off the loop, named by its label.
    pub(super) fn end_off_loop(self, closes: &Closes) {
        let what = format!("tab {}", self.info.shown_label());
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
        what: with_pid(&what, pid),
        unsent: unsent
            .filter(|unsent| !unsent.is_empty())
            .map_or_else(String::new, |unsent| unsent.to_string()),
    })
}

fn with_pid(what: &str, pid: Option<u32>) -> String {
    pid.map_or_else(|| what.to_string(), |pid| format!("{what} (pid {pid})"))
}

#[cfg(test)]
#[path = "closes_tests.rs"]
mod tests;
