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

use std::cell::Cell;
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

thread_local! {
    /// Whether this thread is one of an upgrade's own, whose panic the
    /// upgrade contains: it is refused, and the jar runs on (S16, #1721).
    static CONTAINED: Cell<bool> = const { Cell::new(false) };
}

/// [`start`], the thread marked as one of an upgrade's own: the jar's panic
/// hook lets its panic unwind to the upgrade that contains it, where any
/// other thread's ends the jar.
pub fn start_contained<F, T>(name: &'static str, f: F) -> io::Result<JoinHandle<T>>
where
    F: FnOnce() -> T + Send + 'static,
    T: Send + 'static,
{
    start(name, move || {
        CONTAINED.set(true);
        f()
    })
}

/// Whether this thread is one of an upgrade's own ([`start_contained`]).
pub fn contained() -> bool {
    CONTAINED.get()
}

/// Steps [`within`] gave up on that still run.
static LINGERING: AtomicUsize = AtomicUsize::new(0);

/// A step [`within`] gave up on, counted in [`LINGERING`] until dropped:
/// however what follows its end goes, a panic included, it stops counting.
struct Lingered;

impl Drop for Lingered {
    fn drop(&mut self) {
        LINGERING.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Whether a step [`within`] gave up on still runs.
pub fn lingering() -> bool {
    LINGERING.load(Ordering::SeqCst) > 0
}

/// Where a step [`within`] runs stands.
enum Slot<T> {
    Waiting,
    Done(T),
    Panicked(String),
    GaveUp,
}

/// Why [`within`] has no result from its step.
pub enum Unrun {
    /// The OS gave it no thread: the machine's, for now.
    Refused(io::Error),
    /// It panicked, saying this: the jar's bug, which asking again repeats.
    Panicked(String),
}

/// Run `f` on a thread named `name` and wait for it until `until` at most:
/// a step a file system that hangs could hold for good, which an upgrade
/// can't wait on (#1721). `Ok(None)` when it hasn't finished by then: the
/// wait ends, and its result, whenever it comes, goes to `late` on its own
/// thread, so nothing it made (a copy, a child) is left behind: `Err` with
/// its text if it panicked. `Err` when the OS refused the thread, or the
/// step panicked ([`Unrun`]). A step given up on counts as [`lingering`]
/// until it and `late` end, however they end. It runs as one of an
/// upgrade's own threads ([`start_contained`]).
pub fn within<T, F, L>(
    name: &'static str,
    until: Instant,
    f: F,
    late: L,
) -> Result<Option<T>, Unrun>
where
    T: Send + 'static,
    F: FnOnce() -> T + Send + 'static,
    L: FnOnce(Result<T, String>) + Send + 'static,
{
    let slot = Arc::new((Mutex::new(Slot::Waiting), Condvar::new()));
    let theirs = Arc::clone(&slot);
    start_contained(name, move || {
        let done = std::panic::catch_unwind(std::panic::AssertUnwindSafe(f));
        let (lock, cv) = &*theirs;
        let gave_up = {
            let mut s = lock.lock().unwrap_or_else(PoisonError::into_inner);
            let gave_up = matches!(*s, Slot::GaveUp);
            match done {
                Ok(done) if gave_up => Some(Ok(done)),
                Err(p) if gave_up => Some(Err(crate::resume::panic_text(p.as_ref()))),
                Ok(done) => {
                    *s = Slot::Done(done);
                    None
                }
                Err(p) => {
                    *s = Slot::Panicked(crate::resume::panic_text(p.as_ref()));
                    None
                }
            }
        };
        cv.notify_all();
        if let Some(landed) = gave_up {
            let _lingered = Lingered;
            // A step given up on has ended: a debug build's fault point for
            // a panic in what `late` does.
            crate::pause::at("step-landed");
            late(landed);
        }
    })
    .map_err(Unrun::Refused)?;
    let (lock, cv) = &*slot;
    let mut s = lock.lock().unwrap_or_else(PoisonError::into_inner);
    loop {
        match std::mem::replace(&mut *s, Slot::Waiting) {
            Slot::Done(done) => return Ok(Some(done)),
            Slot::Panicked(text) => return Err(Unrun::Panicked(text)),
            _ => {}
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
    let asked = crate::knobs::var("SPYC_JAR_THREAD_FAULT").unwrap_or_default();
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
        crate::knobs::var("SPYC_JAR_PANIC").as_deref() != Ok(name),
        "a panic in {name}, as SPYC_JAR_PANIC asks"
    );
}

#[cfg(not(debug_assertions))]
pub const fn panic_if_asked(_: &'static str) {}
