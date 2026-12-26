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
pub use refusing::{to_be_had, with_no_threads};

#[cfg(test)]
mod refusing {
    use std::cell::Cell;

    use super::Builder;

    thread_local! {
        static NONE: Cell<bool> = const { Cell::new(false) };
    }

    /// Run `work` with no thread to be had for what it starts, as at the user's
    /// limit on processes.
    pub fn with_no_threads<T>(work: impl FnOnce() -> T) -> T {
        NONE.set(true);
        let done = work();
        NONE.set(false);
        done
    }

    /// `thread`, asked for a stack no machine has inside [`with_no_threads`], so
    /// that starting it fails as it does with none to be had.
    pub fn to_be_had(thread: Builder) -> Builder {
        if NONE.get() {
            thread.stack_size(1 << 50)
        } else {
            thread
        }
    }
}
