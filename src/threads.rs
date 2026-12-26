//! A thread spyc may be refused, as at the user's limit on processes (#2688).
//!
//! `std::thread::spawn` panics then, and on spyc's first thread that ends spyc.
//! What the loop starts goes through `app::landing::spawn_worker`, or asks here
//! for its thread and says the refusal (`thread_guard`).

use std::thread::Builder;

/// `thread`, which a test can have refused.
#[allow(
    clippy::missing_const_for_fn,
    reason = "it is const only outside a test"
)]
pub fn refusable(thread: Builder) -> Builder {
    #[cfg(test)]
    let thread = to_be_had(thread);
    thread
}

/// What to say of a start refused with `e`.
pub fn refused(e: &std::io::Error) -> String {
    format!("no thread could be started for it: {e}")
}

#[cfg(test)]
pub use refusing::{to_be_had, with_no_threads, with_threads};

#[cfg(test)]
mod refusing {
    use std::cell::Cell;

    use super::Builder;

    thread_local! {
        static LEFT: Cell<Option<usize>> = const { Cell::new(None) };
    }

    /// Run `work` with no thread to be had for what it starts, as at the user's
    /// limit on processes.
    pub fn with_no_threads<T>(work: impl FnOnce() -> T) -> T {
        with_threads(0, work)
    }

    /// Run `work` with `left` threads to be had for what it starts itself.
    pub fn with_threads<T>(left: usize, work: impl FnOnce() -> T) -> T {
        LEFT.set(Some(left));
        let done = work();
        LEFT.set(None);
        done
    }

    /// `thread`, asked for a stack no machine has once [`with_threads`] has none
    /// left, so that starting it fails as it does with none to be had.
    pub fn to_be_had(thread: Builder) -> Builder {
        match LEFT.get() {
            Some(0) => thread.stack_size(1 << 50),
            left => {
                LEFT.set(left.map(|n| n - 1));
                thread
            }
        }
    }
}
