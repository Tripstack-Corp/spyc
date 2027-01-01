//! Programs that end beside the loop: a closed or restarted tab's, a killed
//! capture's, one whose tab closed while it started or was taken back. Each
//! is ended on a thread of its own (SIGTERM, a grace, SIGKILL), so no close
//! holds the loop, and counted here until that thread is done.
//!
//! A thread ends with its process, so a quit and a handover wait for every one
//! (`App::see_closes_out`): else the kill is never sent, and the program runs
//! on with no tab (#2468, #2492). That wait has no clock of its own, but for the
//! bound at spyc's end, after a quit or a crash, on a program on another host,
//! whose link may stand still for as long as ssh takes to give up on it (#2805).
//! Each thread's waits have theirs, a tab's at a quit: the grace, the wait for
//! a killed program's exit, and for the jar to take what was queued for it.

use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError, mpsc};
use std::time::{Duration, Instant};

use super::Pane;
use super::jar::LeftJar;
use super::jar::remote::{FarTab, end_there};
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
    going: Vec<Ending>,
    unseen: Vec<Unseen>,
    /// Since when spyc has been leaving.
    leaving: Option<Instant>,
    /// What each closed tab on another host may run there, the last by its id.
    far: Vec<FarTab>,
    /// Those of it whose project is open again, for the tab put back.
    reopened: Vec<FarTab>,
    /// What the last wait was given for other hosts.
    #[cfg(test)]
    bound: Option<FarBound>,
}

struct Ending {
    id: u64,
    what: String,
    /// The host it runs on, when that is another one.
    host: Option<String>,
}

/// How often a wait that may be left looks whether it is.
const LEFT_POLL: Duration = Duration::from_millis(50);

/// How long spyc's end waits for programs on other hosts.
#[derive(Debug, Clone, Copy)]
pub struct FarBound {
    /// In all, as the user is told.
    pub whole: Duration,
    /// What earlier waits for them left of it.
    pub rest: Duration,
}

/// A program whose end wasn't seen: it may run on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unseen {
    /// Its tab or capture, and its pid.
    pub what: String,
    /// What its jar never took of what spyc sent it, by kind; empty when it
    /// took everything, the kill too.
    pub unsent: String,
    /// The host it ran on, when that one couldn't be asked.
    pub unavailable: Option<String>,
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
    /// End the program in the jar `left` names, which `what` names: whether
    /// it has ended. One whose end isn't seen is named with its jar, and why.
    fn end_left(&self, what: &str, left: &LeftJar) -> bool {
        let leaving = || self.closes.0.lock().leaving;
        left.end_its_program(CLOSE_GRACE, leaving)
            .unwrap_or_else(|e| {
                let jar = left.socket.display();
                let unseen = format!("{what} (in its jar at {jar}: {e:#})");
                self.closes.never_saw_end(unseen);
                false
            })
    }

    fn end_far(&self, what: String, far: &FarTab) {
        if let Err(e) = end_there(far) {
            let why = e.why;
            self.closes.0.lock().unseen.push(if e.unavailable {
                Unseen {
                    what: format!("{what} ({why})"),
                    unsent: String::new(),
                    unavailable: Some(far.host.clone()),
                }
            } else {
                Unseen {
                    what: format!("{what} (on {}: {why})", far.host),
                    unsent: String::new(),
                    unavailable: None,
                }
            });
        }
    }
}

impl Drop for Going {
    fn drop(&mut self) {
        self.closes.0.lock().going.retain(|e| e.id != self.id);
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
    /// Count the close of `what`, on another `host` when given, until what this
    /// returns drops.
    fn begin(&self, what: String, host: Option<&str>) -> Going {
        let mut state = self.0.lock();
        state.next += 1;
        let id = state.next;
        let host = host.map(str::to_string);
        state.going.push(Ending { id, what, host });
        drop(state);
        Going {
            closes: self.clone(),
            id,
        }
    }

    /// [`Self::begin`] for the tab `what` on another host.
    fn begin_far(&self, what: String, far: &FarTab) -> Going {
        let mut state = self.0.lock();
        state.far.retain(|f| f.id != far.id);
        state.far.push(far.remembered());
        drop(state);
        self.begin(what, Some(&far.host))
    }

    /// The closed project of the tab `id`, on another host, is open again: it
    /// isn't ended there any more. What the tab had there, once that has gone.
    pub fn reopens_far(&self, id: &str) -> Option<FarTab> {
        let mut state = self.0.lock();
        let at = state.far.iter().position(|f| f.id == id)?;
        let far = state.far.swap_remove(at);
        state.reopened.retain(|f| f.id != far.id);
        state.reopened.push(far.clone());
        drop(state);
        far.reopens().then_some(far)
    }

    /// `tab`, put back as its closed project is open again, told of the close
    /// that may still see its last program end.
    pub fn put_back(&self, tab: FarTab) -> FarTab {
        let mut state = self.0.lock();
        let Some(at) = state.reopened.iter().position(|f| f.id == tab.id) else {
            return tab;
        };
        tab.closed_as(&state.reopened.swap_remove(at))
    }

    /// End the program of `closed`, which `what` names, on a thread of its
    /// own, given `grace` to end once asked. With no thread to be had it is
    /// killed at once, as its host drops, and is one whose end wasn't seen.
    pub fn end_off_loop(&self, grace: Duration, what: String, closed: Closed) {
        let going = self.begin(what.clone(), None);
        let unseen = with_pid(&what, closed.process_id());
        let thread = threads::refusable(std::thread::Builder::new());
        let ending = thread.spawn(move || {
            let mut host = closed.into_host();
            let named = with_pid(&what, host.process_id());
            let unseen = end_program(what, &mut host, grace);
            // A jar that let this spyc go before the loop saw it took no ask
            // to end.
            let refused = unseen.as_ref().is_some_and(|u| !u.unsent.is_empty());
            let left = host.let_go_by(refused);
            // Its drop signals what still runs, so before the count goes.
            drop(host);
            if let Some(left) = left {
                going.end_left(&named, &left);
            } else if let Some(unseen) = unseen {
                going.closes.0.lock().unseen.push(unseen);
            }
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
            unavailable: None,
        });
    }

    /// [`Self::end_off_loop`] for a tab on another host, `far` what it may run
    /// there: what the tab's own connection didn't see end is ended through
    /// its host, and named when that can't say it has, or with no thread to
    /// ask it on.
    pub fn end_far_off_loop(&self, grace: Duration, what: String, pane: Pane, far: FarTab) {
        let going = self.begin_far(what.clone(), &far);
        let (asked, host) = (what.clone(), far.host.clone());
        let thread = threads::refusable(std::thread::Builder::new());
        let ending = thread.spawn(move || {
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
        if let Err(e) = ending {
            self.had_no_thread(&asked, &host, &e);
        }
    }

    /// End what `far`, the tab `what`, may still run on its host.
    pub fn end_far(&self, what: String, far: FarTab) {
        let going = self.begin_far(what.clone(), &far);
        let (asked, host) = (what.clone(), far.host.clone());
        let thread = threads::refusable(std::thread::Builder::new());
        let ending = thread.spawn(move || {
            going.end_far(what, &far);
            drop(going);
        });
        if let Err(e) = ending {
            self.had_no_thread(&asked, &host, &e);
        }
    }

    /// `what` may run on `host`, no thread having started to ask it.
    fn had_no_thread(&self, what: &str, host: &str, e: &std::io::Error) {
        self.never_saw_end(format!("{what} (on {host}: {})", threads::refused(e)));
    }

    /// End the program in the jar `left` names, which a start for the tab
    /// `what` was to take back or end first, on a thread of its own. One
    /// whose end isn't seen is named with its jar, and why. What is returned
    /// receives once it has ended, and never otherwise.
    pub fn end_in_its_jar(&self, what: String, left: LeftJar) -> mpsc::Receiver<()> {
        let going = self.begin(what.clone(), None);
        let (ended, seen) = mpsc::channel();
        let (asked, jar) = (what.clone(), left.socket.clone());
        let thread = threads::refusable(std::thread::Builder::new());
        let ending = thread.spawn(move || {
            if going.end_left(&what, &left) {
                // Nobody may wait to hear it.
                let _ = ended.send(());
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
        state.going.iter().map(|e| e.what.clone()).collect()
    }

    /// The host of each still ending on another.
    pub fn hosts(&self) -> Vec<String> {
        let state = self.0.lock();
        (state.going.iter())
            .filter_map(|e| e.host.clone())
            .collect()
    }

    /// `what` on `host` isn't waited for after a `^c`: it is named with those
    /// whose end wasn't seen.
    pub fn leave_far(&self, what: &str, host: &str) {
        self.leave_far_after(what, host, "^c");
    }

    /// `what` on `host` isn't waited for after `after`.
    fn leave_far_after(&self, what: &str, host: &str, after: &str) {
        self.never_reached(format!("{what} (not waited for after {after})"), host);
    }

    /// `what` may run on `host`, which wasn't reached: it is named with those
    /// whose end wasn't seen.
    pub fn never_reached(&self, what: String, host: &str) {
        self.0.lock().unseen.push(Unseen {
            what,
            unsent: String::new(),
            unavailable: Some(host.to_string()),
        });
    }

    /// Wait for every close to be done: each program whose end was never
    /// seen, once.
    #[cfg(test)]
    pub fn wait(&self) -> Vec<Unseen> {
        self.wait_out(|| false, None)
    }

    /// What the last wait was given for other hosts.
    #[cfg(test)]
    pub fn bound_given(&self) -> Option<FarBound> {
        self.0.lock().bound
    }

    /// [`Self::wait_out`], none of `bound` spent yet.
    #[cfg(test)]
    pub fn wait_within(&self, left: impl Fn() -> bool, bound: Option<Duration>) -> Vec<Unseen> {
        let bound = bound.map(|whole| FarBound { whole, rest: whole });
        self.wait_out(left, bound)
    }

    /// Wait for every close to be done: each program whose end was never seen, once.
    /// Once `left`, or once only programs on other hosts are left and have been for
    /// the rest of `bound`, no longer for those, which are named too. A program of
    /// this machine is never left: nothing would end it.
    pub fn wait_out(&self, left: impl Fn() -> bool, bound: Option<FarBound>) -> Vec<Unseen> {
        self.leaving();
        let mut far_since = None;
        let mut state = self.0.lock();
        #[cfg(test)]
        {
            state.bound = bound;
        }
        while !state.going.is_empty() {
            let all_far = state.going.iter().all(|e| e.host.is_some());
            let now = Instant::now();
            let since = *far_since.get_or_insert(now);
            if !all_far {
                far_since = None;
            }
            let after = if !all_far {
                None
            } else if left() {
                Some("^c".to_string())
            } else {
                bound
                    .filter(|bound| now >= since + bound.rest)
                    .map(|bound| format!("{:?}", bound.whole))
            };
            if let Some(after) = after {
                let going = std::mem::take(&mut state.going);
                drop(state);
                for Ending { what, host, .. } in going {
                    let host = host.as_deref().unwrap_or_default();
                    self.leave_far_after(&what, host, &after);
                }
                state = self.0.lock();
                break;
            }
            let waited = self.0.ended.wait_timeout(state, LEFT_POLL);
            state = waited.unwrap_or_else(PoisonError::into_inner).0;
        }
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

    /// Whether what was typed into it can be lost with no move of the tab: it
    /// is on another host, or its jar has gone for good.
    fn loses_input(&self) -> bool {
        self.info.far.is_some() || self.pane.left_for_good()
    }

    /// How many bytes typed into it reached no program for sure, when it
    /// [loses input](Self::loses_input).
    pub(crate) fn undelivered_input(&self) -> usize {
        if self.loses_input() {
            self.pane.undelivered_input()
        } else {
            0
        }
    }

    /// Whether some of its input is still on its way to its program: queued for
    /// its jar, or held here for the jar's answer. One not landed yet holds it
    /// for its start to send, and one left for good has nobody to send it to.
    pub(crate) fn input_waits(&self) -> bool {
        let held = self.pane.holds_input() && !self.pane.starting() && !self.pane.left_for_good();
        held || self.pane.host.input_on_its_way()
    }

    /// [`Self::undelivered_input`], when the user wasn't told of that many as
    /// the tab was to move; told by this.
    pub(crate) fn undelivered_unsaid(&self) -> Option<usize> {
        self.loses_input()
            .then(|| self.pane.undelivered_unsaid())
            .flatten()
    }

    /// The host its program may run on yet, its pane showing none: its link
    /// dropped, say. `None` once its end was seen, for a tab of this machine and
    /// for one whose program another spyc has.
    pub(crate) fn may_run_unseen_on(&mut self) -> Option<&str> {
        self.pane.try_harvest_exit_status();
        let far = self.info.far.as_ref()?;
        let shows_none = self.pane.is_closed() && !self.pane.starting();
        (shows_none && !self.pane.host.saw_program_end() && far.ends_its_own())
            .then_some(far.host.as_str())
    }

    /// The host its program may run on, that host out of reach: the tab waits
    /// for it, or gave it up.
    pub(crate) fn out_of_reach_on(&mut self) -> Option<&str> {
        if self.pane.starting() {
            let far = self.info.far.as_ref()?;
            let jar = far.jar();
            return (jar.away() && jar.may_run()).then_some(far.host.as_str());
        }
        let away = self.info.far.as_ref()?.jar().away();
        self.may_run_unseen_on().filter(|_| away)
    }

    /// Whether it waits for a host out of reach, for its label to say.
    pub(crate) fn host_away(&self) -> bool {
        let far = self.info.far.as_ref();
        self.pane.starting() && far.is_some_and(|far| far.jar().away())
    }

    /// Whether [`Self::host_away`] is so because the user disconnected the host.
    pub(crate) fn host_cut_off(&self) -> bool {
        let far = self.info.far.as_ref();
        self.pane.starting() && far.is_some_and(|far| far.jar().cut_off())
    }

    /// Whether [`Self::host_away`] or [`Self::host_cut_off`] may have changed
    /// since last asked.
    pub(crate) fn take_away_change(&self) -> bool {
        let far = self.info.far.as_ref();
        far.is_some_and(crate::pane::jar::remote::FarTab::take_away_change)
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
        what: with_pid(&what, pid),
        unsent: unsent
            .filter(|unsent| !unsent.is_empty())
            .map_or_else(String::new, |unsent| unsent.to_string()),
        unavailable: None,
    })
}

fn with_pid(what: &str, pid: Option<u32>) -> String {
    pid.map_or_else(|| what.to_string(), |pid| format!("{what} (pid {pid})"))
}

#[cfg(test)]
#[path = "closes_tests.rs"]
mod tests;
