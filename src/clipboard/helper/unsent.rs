//! The helper that spyc hasn't sent all of its text yet, for the handler of a
//! signal that ends spyc. A helper takes the end of its input for the end of the
//! text, and spyc's end is one, so the handler ends the helper first. A command of
//! the user's that is a script is ended without the programs it runs.

use std::process::Child;
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};

use rustix::process::{Pid, Signal, kill_process, kill_process_group};

use super::programs::Group;

/// A helper's pid, or its group's as a negative number, [`NONE`] or [`STARTING`].
/// Copies take turns, so there is one at most.
static UNSENT: AtomicI32 = AtomicI32::new(NONE);
const NONE: i32 = 0;
/// One is being started, and its pid isn't known yet.
const STARTING: i32 = i32::MIN;

/// Set as the handler begins: no helper is started after it.
static ENDING: AtomicBool = AtomicBool::new(false);

/// How many looks, a millisecond apart, the handler gives a helper being started.
const LOOKS: usize = 100;

/// A helper with a text on its way to it.
#[derive(Clone, Copy)]
pub struct Unsent(i32);

impl Unsent {
    /// One is about to start. `None` if spyc ends.
    pub fn starts() -> Option<Self> {
        UNSENT.store(STARTING, Ordering::SeqCst);
        // Looked at once the place is taken, as the handler looks at the place
        // once this is set: one of the two sees the other.
        let starts = !ENDING.load(Ordering::SeqCst);
        if !starts {
            Self(STARTING).is_over();
        }
        starts.then_some(Self(STARTING))
    }

    /// It has started, as `helper`.
    pub fn is(helper: &Child, group: Group) -> Self {
        let pid = Pid::from_child(helper).as_raw_pid();
        let whom = if group == Group::Its { -pid } else { pid };
        UNSENT.store(whom, Ordering::SeqCst);
        Self(whom)
    }

    /// It has been sent all of the text, or has ended: before it is reaped, as
    /// its pid may be another's then.
    pub fn is_over(self) {
        let _ = UNSENT.compare_exchange(self.0, NONE, Ordering::SeqCst, Ordering::SeqCst);
    }
}

/// End it from `SIGTERM`'s and `SIGHUP`'s handler, which ends spyc straight after.
/// One being started is waited for, a tenth of a second at most.
///
/// Async-signal-safe: atomics, `kill` and `poll`, with no lock and no allocation.
pub fn end_from_a_signal_handler() {
    ENDING.store(true, Ordering::SeqCst);
    for _ in 0..LOOKS {
        match UNSENT.load(Ordering::SeqCst) {
            STARTING => {}
            whom => {
                if let Some(pid) = Pid::from_raw(whom.abs()) {
                    let end = if whom < 0 {
                        kill_process_group
                    } else {
                        kill_process
                    };
                    let _ = end(pid, Signal::KILL);
                }
                return;
            }
        }
        // SAFETY: `poll` of nothing, a wait that a signal handler may make.
        unsafe { libc::poll(std::ptr::null_mut(), 0, 1) };
    }
}
