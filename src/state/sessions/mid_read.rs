//! Steps a test takes mid-read of the saved sessions, as the jar sweep reads
//! them ([`super::jar_sockets_named_in`], #1934): after a listing, before
//! any file is read, and before each file's read; and as a restore reads them
//! ([`super::load_manifests_in`]), after a file's read.

use std::cell::RefCell;
use std::path::Path;

/// A step after each listing, kept while it returns `true`.
type AfterListing = Box<dyn FnMut() -> bool>;

/// A step before each file's read, with its path, kept while it returns
/// `true`.
type BeforeRead = Box<dyn FnMut(&Path) -> bool>;

/// A step after a restore's read of a file, taken once.
type AfterRead = Box<dyn FnOnce()>;

thread_local! {
    /// The step after a listing, set for this thread.
    static AFTER_LISTING: RefCell<Option<AfterListing>> = const { RefCell::new(None) };
    /// The step before a file's read, set for this thread.
    static BEFORE_READ: RefCell<Option<BeforeRead>> = const { RefCell::new(None) };
    /// The step after a restore's read of a file, set for this thread.
    static AFTER_READ: RefCell<Option<AfterRead>> = const { RefCell::new(None) };
}

/// Run `step` once, on this thread, as the jar sweep's next read of the saved
/// sessions has listed them and read none: a save or a removal it makes
/// lands mid-read.
pub fn after_listing_for_test(step: impl FnOnce() + 'static) {
    let mut step = Some(step);
    after_listings_for_test(move || {
        if let Some(step) = step.take() {
            step();
        }
        false
    });
}

/// Run `step` on this thread after each listing the jar sweep's reads of the
/// saved sessions make, before any file of it is read, until it returns
/// `false`.
pub fn after_listings_for_test(step: impl FnMut() -> bool + 'static) {
    AFTER_LISTING.with(|s| *s.borrow_mut() = Some(Box::new(step)));
}

/// Run `step` on this thread before each session file the jar sweep reads,
/// with the file's path, until it returns `false`.
pub fn before_reads_for_test(step: impl FnMut(&Path) -> bool + 'static) {
    BEFORE_READ.with(|s| *s.borrow_mut() = Some(Box::new(step)));
}

/// Run `step` once, on this thread, as the next restore's read of the saved
/// sessions has read a file.
pub fn after_read_for_test(step: impl FnOnce() + 'static) {
    AFTER_READ.with(|s| *s.borrow_mut() = Some(Box::new(step)));
}

/// The step [`after_read_for_test`] set.
pub(super) fn after_read() {
    if let Some(step) = AFTER_READ.with(|s| s.borrow_mut().take()) {
        step();
    }
}

/// The step [`after_listings_for_test`] set. It runs taken out of its slot,
/// so one it starts that reads the sessions again runs none.
pub(super) fn after_listing() {
    let Some(mut step) = AFTER_LISTING.with(|s| s.borrow_mut().take()) else {
        return;
    };
    if step() {
        AFTER_LISTING.with(|s| {
            let mut slot = s.borrow_mut();
            if slot.is_none() {
                *slot = Some(step);
            }
        });
    }
}

/// The step [`before_reads_for_test`] set, for the file at `path`.
pub(super) fn before_read(path: &Path) {
    let Some(mut step) = BEFORE_READ.with(|s| s.borrow_mut().take()) else {
        return;
    };
    if step(path) {
        BEFORE_READ.with(|s| {
            let mut slot = s.borrow_mut();
            if slot.is_none() {
                *slot = Some(step);
            }
        });
    }
}

thread_local! {
    /// How often this thread has read every saved session.
    static LOADS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// How often this thread has read every saved session.
pub fn loads_here() -> usize {
    LOADS.get()
}

/// Every saved session is being read on this thread.
pub(super) fn loading() {
    LOADS.set(LOADS.get() + 1);
}
