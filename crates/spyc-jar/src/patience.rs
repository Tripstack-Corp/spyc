//! A test's wait for a state, which a clock may bound but never decides.
//!
//! A loaded machine slows what a test waits for; it doesn't make it wrong. So a
//! wait polls its state, says so every [`SAY_EVERY`] it still waits, and fails
//! only past [`HANG_GUARD`], whose message says it is a guard against a test
//! that never ends, not a verdict.
//!
//! One copy for every test crate, here behind the `test-support` feature,
//! which no build that ships turns on: spyc-jar's tests reach it as
//! `crate::patience`, and spyc's through `src/patience.rs`, which spyc's
//! dev-dependency on this crate turns it on for. `deadline_guard` keeps new
//! fixed-deadline verdicts out of the tests.
//!
//! On a macOS CI runner a hang guard samples the test's stacks before it
//! fails ([`install_hang_sampler`], in `sampler.rs`).

mod sampler;

pub use sampler::install_hang_sampler;

use std::sync::OnceLock;
use std::time::{Duration, Instant};

/// How long a wait for a state goes on before the test is taken for hung: a
/// guard against a test that never ends, never a verdict that the state
/// won't come.
pub const HANG_GUARD: Duration = Duration::from_secs(120);

/// How often a wait that goes on says so, on standard error.
pub const SAY_EVERY: Duration = Duration::from_secs(10);

/// What each wait calls every time round it, and [`until`] as it ends.
static EACH_TICK: OnceLock<fn()> = OnceLock::new();

/// Have every wait in this process call `look` each time round it, before it
/// looks at the clock: `look` panics to fail the test that waits. Only the
/// first given is kept.
pub fn on_each_tick(look: fn()) {
    let _ = EACH_TICK.set(look);
}

fn look() {
    if let Some(look) = EACH_TICK.get() {
        look();
    }
}

/// One wait for a state: [`Patience::tick`] once each time round it.
pub struct Patience {
    what: String,
    since: Instant,
    said: Instant,
    guard: Duration,
}

impl Patience {
    /// A wait for `what`, guarded by [`HANG_GUARD`].
    pub fn new(what: impl Into<String>) -> Self {
        Self::guarded(what, HANG_GUARD)
    }

    /// A wait for `what` guarded by `guard`, for a test of the guard itself.
    pub fn guarded(what: impl Into<String>, guard: Duration) -> Self {
        let now = Instant::now();
        Self {
            what: what.into(),
            since: now,
            said: now,
            guard,
        }
    }

    /// Once each time round the wait. `seen` says what has been seen so far,
    /// for the hang guard's message; it is called only then.
    pub fn tick(&mut self, seen: impl FnOnce() -> String) {
        look();
        let waited = self.since.elapsed();
        // A guard of a test's own is that test's subject, not a hang.
        if waited >= self.guard && self.guard != HANG_GUARD {
            sampler::spare_this_thread();
        }
        install_hang_sampler();
        assert!(
            waited < self.guard,
            "hang guard, not a verdict: still waiting for {} after {:?}; {}",
            self.what,
            self.guard,
            seen()
        );
        if self.said.elapsed() >= SAY_EVERY {
            self.said = Instant::now();
            crate::said::say(format_args!(
                "still waiting for {}, {} s in",
                self.what,
                waited.as_secs()
            ));
        }
    }
}

/// Poll `done` every `every` until it holds, through [`Patience`].
pub fn until(what: &str, every: Duration, done: impl FnMut() -> bool) {
    until_seen(what, every, done, String::new);
}

/// [`until`], with `seen` saying what was seen if the hang guard ends it.
pub fn until_seen(
    what: &str,
    every: Duration,
    mut done: impl FnMut() -> bool,
    seen: impl Fn() -> String,
) {
    let mut patience = Patience::new(what);
    while !done() {
        patience.tick(&seen);
        std::thread::sleep(every);
    }
    // What ended the wait can be what the look is for.
    look();
}
