//! Every thread the crate starts, started so that the OS's refusal comes back
//! as an error: `std::thread::spawn` panics instead, which on the jar's main
//! thread ends the jar and its program, and on a connection's thread leaves a
//! lease or an upgrade claimed for good (review finding B1). A thread the OS
//! refuses (`RLIMIT_NPROC`, no memory for a stack) is the failure of what
//! wanted it: that connection is closed and its lease freed, that upgrade
//! is busy, that start fails. Bare `std::thread::spawn` is kept out of the
//! crate by a guard (`every_thread_the_jar_starts_can_be_refused`).
//!
//! A debug build refuses, once each, the threads named in
//! `SPYC_JAR_THREAD_FAULT` (comma-separated), so a test can refuse one where
//! no limit reaches it, and panics the one `SPYC_JAR_PANIC` names where it
//! calls [`panic_if_asked`]; a release build has no such hooks.

use std::io;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::Instant;

/// Start `f` on a thread named `name`, or say why the OS refused it.
pub fn start<F, T>(name: &'static str, f: F) -> io::Result<JoinHandle<T>>
where
    F: FnOnce() -> T + Send + 'static,
    T: Send + 'static,
{
    fault(name)?;
    std::thread::Builder::new().name(name.into()).spawn(f)
}

/// Steps [`within`] gave up on that still run.
static LINGERING: AtomicUsize = AtomicUsize::new(0);

/// Whether a step [`within`] gave up on still runs.
pub fn lingering() -> bool {
    LINGERING.load(Ordering::SeqCst) > 0
}

/// Where a step [`within`] runs stands.
enum Slot<T> {
    Waiting,
    Done(T),
    GaveUp,
}

/// Run `f` on a thread named `name` and wait for it until `until` at most:
/// a step a file system that hangs could hold for good, which an upgrade
/// can't wait on (#1721). `Ok(None)` when it hasn't finished by then: the
/// wait ends, and its result, whenever it comes, goes to `late` on its own
/// thread, so nothing it made (a copy, a child) is left behind. `Err` when
/// the OS refused the thread. A step given up on counts as [`lingering`]
/// until it ends.
pub fn within<T, F, L>(name: &'static str, until: Instant, f: F, late: L) -> io::Result<Option<T>>
where
    T: Send + 'static,
    F: FnOnce() -> T + Send + 'static,
    L: FnOnce(T) + Send + 'static,
{
    let slot = Arc::new((Mutex::new(Slot::Waiting), Condvar::new()));
    let theirs = Arc::clone(&slot);
    start(name, move || {
        let done = f();
        let (lock, cv) = &*theirs;
        let gave_up = {
            let mut s = lock.lock().unwrap_or_else(PoisonError::into_inner);
            if matches!(*s, Slot::GaveUp) {
                Some(done)
            } else {
                *s = Slot::Done(done);
                None
            }
        };
        cv.notify_all();
        if let Some(done) = gave_up {
            late(done);
            LINGERING.fetch_sub(1, Ordering::SeqCst);
        }
    })?;
    let (lock, cv) = &*slot;
    let mut s = lock.lock().unwrap_or_else(PoisonError::into_inner);
    loop {
        if let Slot::Done(done) = std::mem::replace(&mut *s, Slot::Waiting) {
            return Ok(Some(done));
        }
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            // Counted under the slot's lock, before the step can see it.
            LINGERING.fetch_add(1, Ordering::SeqCst);
            *s = Slot::GaveUp;
            return Ok(None);
        }
        s = cv
            .wait_timeout(s, left)
            .unwrap_or_else(PoisonError::into_inner)
            .0;
    }
}

#[cfg(debug_assertions)]
fn fault(name: &'static str) -> io::Result<()> {
    use std::sync::{Mutex, PoisonError};
    static REFUSED: Mutex<Vec<&str>> = Mutex::new(Vec::new());
    let asked = std::env::var("SPYC_JAR_THREAD_FAULT").unwrap_or_default();
    if !asked.split(',').any(|n| n.trim() == name) {
        return Ok(());
    }
    let mut refused = REFUSED.lock().unwrap_or_else(PoisonError::into_inner);
    if refused.contains(&name) {
        return Ok(());
    }
    refused.push(name);
    drop(refused);
    Err(io::Error::new(
        io::ErrorKind::WouldBlock,
        format!("the {name} thread refused, as SPYC_JAR_THREAD_FAULT asks"),
    ))
}

#[cfg(not(debug_assertions))]
#[allow(clippy::unnecessary_wraps)]
const fn fault(_: &'static str) -> io::Result<()> {
    Ok(())
}

/// A debug build's thread `name` panics here when `SPYC_JAR_PANIC` names
/// it, so a test can see what a jar does with a thread that dies; a release
/// build has no such hook.
#[cfg(debug_assertions)]
pub fn panic_if_asked(name: &'static str) {
    assert!(
        std::env::var("SPYC_JAR_PANIC").as_deref() != Ok(name),
        "a panic in {name}, as SPYC_JAR_PANIC asks"
    );
}

#[cfg(not(debug_assertions))]
pub const fn panic_if_asked(_: &'static str) {}
