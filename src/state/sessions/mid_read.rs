//! A step a test takes mid-read: between the jar sweep's listing of the
//! saved sessions and its first read of a file ([`super::jar_sockets_named_in`],
//! #1934).

use std::cell::RefCell;

thread_local! {
    /// The step set for this thread, taken when it runs.
    static AFTER_LISTING: RefCell<Option<Box<dyn FnOnce()>>> = const { RefCell::new(None) };
}

/// Run `step` once, on this thread, as the jar sweep's next read of the saved
/// sessions has listed them and read none: a save or a removal it makes
/// lands mid-read.
pub fn after_listing_for_test(step: impl FnOnce() + 'static) {
    AFTER_LISTING.with(|s| *s.borrow_mut() = Some(Box::new(step)));
}

/// The step [`after_listing_for_test`] set, run once.
pub(super) fn after_listing() {
    if let Some(step) = AFTER_LISTING.with(|s| s.borrow_mut().take()) {
        step();
    }
}
