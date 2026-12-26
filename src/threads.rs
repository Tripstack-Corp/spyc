//! A thread there may be none for, as at the user's limit on processes.

use std::cell::Cell;
use std::thread::Builder;

thread_local! {
    static NONE: Cell<bool> = const { Cell::new(false) };
}

/// Run `work` with no thread to be had for what it starts, as at the user's
/// limit on processes.
pub fn with_no_threads(work: impl FnOnce()) {
    NONE.set(true);
    work();
    NONE.set(false);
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
