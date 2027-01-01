//! Tries at a host its tabs wait for (#2350): one at a time for each host, however
//! many tabs wait, each pause between two of them twice the last up to
//! [`MOST`]. Whoever waits is told how each try went ([`Hosts::reach_again`]).
//!
//! Nothing polls. A wait ends at the next try's time, or as something changes:
//! a host is connected, a try ends, the user asks for one
//! ([`Hosts::hurry`]), a tab closes ([`Hosts::look_again`]). The pauses pace the
//! tries and decide nothing.
//!
//! Where `ssh` would ask for something ([`Failure::would_ask`]) another try would
//! fail the same way, and one after another may lock an account, so none is
//! made until the user asks for it.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use super::ssh::Hosts;
use super::{Failure, Link, Ready};

/// The pause after a first try.
const FIRST: Duration = Duration::from_secs(1);
/// The longest pause between two tries. A connection that has lasted as long
/// starts the pauses over.
const MOST: Duration = Duration::from_secs(30);

/// The tries at every host, and word of each change to them.
#[derive(Default)]
pub(super) struct Away {
    state: Mutex<State>,
    changed: Condvar,
    /// Who is told as a host logs spyc in ([`Hosts::tell_of_login`]).
    told: Mutex<Vec<Told>>,
}

/// One who is told as host `name` logs spyc in.
struct Told {
    id: u64,
    name: String,
    tell: Arc<dyn Fn() + Send + Sync>,
}

/// Until it drops, its [`Told`] is told.
pub struct Telling<'a> {
    away: &'a Away,
    id: u64,
}

impl Drop for Telling<'_> {
    fn drop(&mut self) {
        let mut told = (self.away.told.lock()).unwrap_or_else(PoisonError::into_inner);
        told.retain(|t| t.id != self.id);
    }
}

#[derive(Default)]
struct State {
    hosts: HashMap<String, Host>,
    /// How many changes there have been, for a wait to miss none.
    changes: u64,
}

/// The tries at one host.
struct Host {
    /// The pause the next try leaves behind it.
    pause: Duration,
    /// When the next try may go; `None`, at once.
    next: Option<Instant>,
    trying: bool,
    /// The user asked for a try while one was under way.
    hurried: bool,
    /// How many tries have failed, and how the last did, until the host is
    /// connected or the user asks for another.
    failures: u64,
    failed: Option<Failure>,
    /// `ssh` would have asked for something at the last try, one under way aside.
    asks: bool,
    /// When it was last connected.
    made: Option<Instant>,
    /// The user disconnected it: no try is made.
    cut_off: bool,
    /// How many times they have.
    cuts: u64,
    /// How many connects of it run, whoever asked for them.
    connects: usize,
    /// How the last connect of it to end failed, until the next begins.
    last: Option<Failure>,
}

/// What [`Away::look`] sees of a host.
pub(super) struct Look {
    pub(super) cut_off: bool,
    pub(super) cuts: u64,
    pub(super) connecting: bool,
    pub(super) next: Option<Instant>,
    pub(super) failed: Option<Failure>,
}

impl Host {
    const fn new() -> Self {
        Self {
            pause: FIRST,
            next: None,
            trying: false,
            hurried: false,
            failures: 0,
            failed: None,
            asks: false,
            made: None,
            cut_off: false,
            cuts: 0,
            connects: 0,
            last: None,
        }
    }

    /// A try, or a connection, has just been: the next waits its pause.
    fn paused(&mut self, now: Instant) {
        self.next = Some(now + self.pause);
        self.pause = self.pause.saturating_mul(2).min(MOST);
    }

    /// Forget how the tries went.
    fn start_over(&mut self) {
        (self.pause, self.next) = (FIRST, None);
        (self.failed, self.made) = (None, None);
    }

    /// What one who waits for the host does now, having been told of the first
    /// `told` failures.
    fn turn(&mut self, now: Instant, told: &mut u64) -> Turn {
        if self.trying {
            return Turn::Waits(None);
        }
        if self.cut_off {
            if self.failures > *told {
                *told = self.failures;
                return Turn::Failed(Failure::CutOff);
            }
            return Turn::Waits(None);
        }
        if let Some(failed) = &self.failed {
            if self.failures > *told {
                *told = self.failures;
                return Turn::Failed(failed.clone());
            }
            if failed.would_ask() {
                return Turn::Waits(None);
            }
        }
        if (self.made).is_some_and(|made| now.saturating_duration_since(made) >= MOST) {
            self.start_over();
        }
        match self.next {
            Some(next) if next > now => Turn::Waits(Some(next)),
            _ => {
                self.trying = true;
                Turn::Tries
            }
        }
    }

    /// The try this one made has ended, failed as `failed` says.
    fn tried(&mut self, now: Instant, failed: Option<Failure>, told: &mut u64) {
        self.trying = false;
        let hurried = std::mem::take(&mut self.hurried);
        let Some(failed) = failed else {
            return;
        };
        if self.cut_off {
            // The one who made the try has heard of the disconnect by it.
            if failed == Failure::CutOff {
                *told = self.failures;
            }
            return;
        }
        self.failures += 1;
        *told = self.failures;
        self.paused(now);
        self.asks = failed.would_ask();
        self.failed = Some(failed);
        if hurried {
            self.start_over();
        }
    }
}

/// What one who waits for a host does.
#[derive(Debug, PartialEq, Eq)]
enum Turn {
    /// Waits, until then at most.
    Waits(Option<Instant>),
    /// Hears how the last try failed.
    Failed(Failure),
    /// Tries the host, for all who wait.
    Tries,
}

impl Away {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Change what is known of host `name`, and have everyone who waits look.
    fn change(&self, name: &str, change: impl FnOnce(&mut Host)) {
        let mut state = self.lock();
        change(state.hosts.entry(name.into()).or_insert_with(Host::new));
        state.changes += 1;
        drop(state);
        self.changed.notify_all();
    }

    /// [`Host::turn`] of host `name`, now.
    fn turn(&self, name: &str, told: &mut u64) -> Turn {
        let mut state = self.lock();
        let host = state.hosts.entry(name.into()).or_insert_with(Host::new);
        let turn = host.turn(Instant::now(), told);
        drop(state);
        turn
    }

    /// Host `name` as it stands here.
    pub(super) fn look(&self, name: &str) -> Look {
        let state = self.lock();
        let host = state.hosts.get(name);
        let look = Look {
            cut_off: host.is_some_and(|h| h.cut_off),
            cuts: host.map_or(0, |h| h.cuts),
            connecting: host.is_some_and(|h| h.trying || h.connects > 0),
            next: host.and_then(|h| h.next),
            failed: host.and_then(|h| h.last.clone()),
        };
        drop(state);
        look
    }

    /// The user disconnects host `name`: each who waits is told so once.
    pub(super) fn cut_off(&self, name: &str) {
        self.change(name, |host| {
            host.start_over();
            (host.cut_off, host.asks, host.last) = (true, false, None);
            host.failures += 1;
            host.cuts += 1;
        });
    }

    /// The user asks for host `name`.
    pub(super) fn asked_for(&self, name: &str) {
        self.change(name, |host| host.cut_off = false);
    }

    /// A connect of host `name` begins.
    pub(super) fn connects(&self, name: &str) {
        self.change(name, |host| {
            host.connects += 1;
            host.last = None;
        });
    }

    /// A connect of host `name` has ended, failed as `failed` says.
    pub(super) fn connect_ended(&self, name: &str, failed: Option<Failure>) {
        let failed = failed.filter(|e| *e != Failure::CutOff && !super::given_up::was_given_up(e));
        self.change(name, |host| {
            host.connects -= 1;
            host.last = failed;
        });
    }

    fn changes(&self) -> u64 {
        self.lock().changes
    }

    /// Wait until `until`, or for a change after the `seen` first.
    fn wait(&self, seen: u64, until: Option<Instant>) {
        let unchanged = |state: &mut State| state.changes == seen;
        if let Some(until) = until {
            let left = until.saturating_duration_since(Instant::now());
            drop((self.changed).wait_timeout_while(self.lock(), left, unchanged));
        } else {
            drop(self.changed.wait_while(self.lock(), unchanged));
        }
    }

    /// Host `name` has been connected.
    pub(super) fn connected(&self, name: &str) {
        self.change(name, |host| {
            if host.cut_off {
                return;
            }
            let now = Instant::now();
            (host.failed, host.asks) = (None, false);
            host.made = Some(now);
            host.paused(now);
        });
    }
}

/// A try at a host, ended however its thread leaves it.
struct Trying<'a> {
    away: &'a Away,
    name: &'a str,
    told: &'a mut u64,
    failed: Option<Failure>,
}

impl Drop for Trying<'_> {
    fn drop(&mut self) {
        let (told, failed) = (&mut *self.told, self.failed.take());
        self.away
            .change(self.name, |host| host.tried(Instant::now(), failed, told));
    }
}

impl Hosts {
    /// Have `tell` called each time host `name` logs spyc in, until what this
    /// returns drops: it answers from then on, though spyc's programs may still have
    /// to go there.
    pub fn tell_of_login(
        &self,
        name: &str,
        tell: impl Fn() + Send + Sync + 'static,
    ) -> Telling<'_> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let told = Told {
            id,
            name: name.into(),
            tell: Arc::new(tell),
        };
        let away = &self.away;
        (away.told.lock().unwrap_or_else(PoisonError::into_inner)).push(told);
        Telling { away, id }
    }

    /// Host `name` has logged spyc in.
    pub(super) fn logged_in(&self, name: &str) {
        let told = (self.away.told.lock()).unwrap_or_else(PoisonError::into_inner);
        let tell: Vec<_> = (told.iter().filter(|t| t.name == name))
            .map(|t| Arc::clone(&t.tell))
            .collect();
        drop(told);
        for tell in tell {
            tell();
        }
    }

    /// Whether a connect of host `name` is under way, up to spyc's programs there.
    pub fn is_tried(&self, name: &str) -> bool {
        self.away.look(name).connecting
    }

    /// Host `name` as it stands, else as the next try at it goes, made here or
    /// by another who waits: at its time, and never while another is under way.
    /// A failure is given once to each who waits, `told` being how many it has
    /// been given. `None` once `wanted` no longer holds, asked as
    /// something changes and at each try's time.
    pub fn reach_again(
        &self,
        name: &str,
        told: &mut u64,
        wanted: impl Fn() -> bool,
    ) -> Option<Result<(Link, Ready), Failure>> {
        loop {
            // Counted first, so a change from here on ends the wait below.
            let seen = self.away.changes();
            if !wanted() {
                return None;
            }
            if let Some(standing) = self.connected(name) {
                return Some(Ok(standing));
            }
            match self.away.turn(name, told) {
                Turn::Waits(until) => self.away.wait(seen, until),
                Turn::Failed(failed) => return Some(Err(failed)),
                Turn::Tries => {
                    let mut trying = Trying {
                        away: &self.away,
                        name,
                        told,
                        failed: Some(Failure::Other("the try at it stopped".into())),
                    };
                    let how = self.reach(name);
                    // One given up is no failure of the host's: the next who
                    // waits goes on with it at once.
                    let left = how.as_ref().is_err_and(super::given_up::was_given_up);
                    trying.failed = how.as_ref().err().filter(|_| !left).cloned();
                    drop(trying);
                    return (!left).then_some(how);
                }
            }
        }
    }

    /// Have the next try at host `name` made at once: the user asked for it, or
    /// changed how it is reached.
    pub fn hurry(&self, name: &str) {
        self.away.change(name, |host| {
            host.hurried = host.trying;
            host.start_over();
        });
    }

    /// Whether host `name` waits for the user, who disconnected it or whom `ssh`
    /// has something to ask, or is being tried since the user last asked for it.
    pub fn waits_for_user(&self, name: &str) -> bool {
        let state = self.away.lock();
        let host = state.hosts.get(name);
        let waits = host.is_some_and(|h| h.asks || h.cut_off);
        drop(state);
        waits
    }

    /// Have everyone who waits here look whether it is still wanted.
    pub fn look_again(&self) {
        self.away.lock().changes += 1;
        self.away.changed.notify_all();
    }

    /// Wait out `pause`; false at once when `wanted` no longer holds, asked as
    /// something changes.
    pub fn pause(&self, pause: Duration, wanted: impl Fn() -> bool) -> bool {
        let until = Instant::now() + pause;
        loop {
            let seen = self.away.changes();
            if !wanted() {
                return false;
            }
            if Instant::now() >= until {
                return true;
            }
            self.away.wait(seen, Some(until));
        }
    }
}

#[cfg(test)]
#[path = "away_tests.rs"]
mod tests;
