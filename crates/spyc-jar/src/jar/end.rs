//! How a jar ends: its socket goes, then its lock file, then the process,
//! holding the jar's address throughout, which its socket check also takes.
//! A jar that ends well takes its log with it; any other end is written
//! there (`record`), a panic in any of its threads among them.
//! In a debug build, `SPYC_JAR_END_GAP` holds an end between its socket
//! going and its lock file going until a socket check begun after it has
//! run, or one waits for the address; a release build reads no environment
//! for it and counts nothing.

use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError, TryLockError};

#[cfg(debug_assertions)]
use std::sync::atomic::{AtomicU64, Ordering::SeqCst};

/// The jar's address: its socket and its lock file. Its socket check, which
/// binds the socket again and makes the lock file again when a cleaner has
/// removed them, holds it, and so does the jar's end.
static ADDRESS: Mutex<()> = Mutex::new(());

thread_local! {
    /// Whether this thread holds the jar's address: a panic while it does
    /// ends the jar without waiting for it.
    static HOLDS_ADDRESS: Cell<bool> = const { Cell::new(false) };
}

/// The jar's address, held by a socket check until dropped.
pub(super) struct Address {
    _held: MutexGuard<'static, ()>,
}

impl Drop for Address {
    fn drop(&mut self) {
        HOLDS_ADDRESS.set(false);
    }
}

/// The jar's address, for a socket check.
pub(super) fn address() -> Address {
    let held = match ADDRESS.try_lock() {
        Ok(held) => held,
        Err(TryLockError::Poisoned(held)) => held.into_inner(),
        Err(TryLockError::WouldBlock) => {
            waits_for_address();
            // Found the address held, about to wait for it.
            crate::pause::at("address-waits");
            let held = ADDRESS.lock().unwrap_or_else(PoisonError::into_inner);
            has_address();
            held
        }
    };
    HOLDS_ADDRESS.set(true);
    Address { _held: held }
}

/// End the jar with `code`: the socket at `socket` goes, then its lock file,
/// then the process. A jar that ends well (`code` 0, and no failure of its
/// own in its log) takes its log with it; an end with any other code is
/// written there, with `why`.
// SPYC-TRAP(jar-end-holds-its-address): the address is held from the
// socket's going to the process's end. A socket check between them would
// bind the socket again, and the jar would leave a socket with no lock file
// and nothing listening, which no spyc can tell from a running jar's.
pub(super) fn end(socket: &Path, code: i32, why: &str) -> ! {
    if code == 0 {
        // One that couldn't reap its program says so there, and nothing else
        // does once it has gone (#1933).
        if !crate::record::failed(socket) {
            crate::record::forget(socket);
        }
    } else {
        crate::record::note(
            socket,
            crate::record::Kind::Failure,
            &format!("ended with code {code}: {why}"),
        );
    }
    let _address = leave(socket);
    // Its socket and lock file gone, its process not yet.
    crate::pause::at("files-gone");
    std::process::exit(code)
}

/// The socket at `socket` goes, then its lock file, under the jar's address:
/// [`end`]'s part before its exit, and a held jar's (`held.rs`), which runs
/// socket checks too. The caller exits while it holds what this hands back.
pub fn leave(socket: &Path) -> Option<MutexGuard<'static, ()>> {
    let address =
        (!HOLDS_ADDRESS.get()).then(|| ADDRESS.lock().unwrap_or_else(PoisonError::into_inner));
    let _ = std::fs::remove_file(socket);
    // Its socket gone under the address, its lock file not yet.
    crate::pause::at("socket-gone");
    gap();
    crate::lock::forget(socket);
    address
}

/// The exit status of a jar one of whose threads panicked.
pub const PANICKED: i32 = 101;

/// From now on, a panic in any of this jar's threads is written to its log
/// and ends the jar with [`PANICKED`] (review finding B2): a thread that
/// ended alone would leave it half-alive, its PTY undrained or its input
/// unwritten, with nothing to say why. An upgrade's own threads
/// ([`crate::threads::start_contained`]) are the exception: their panic is
/// written down and unwinds to the thread's end, and the jar runs on. An
/// upgrade that is still to answer refuses it then; a thread that reaps a
/// child or reads a validator's output ends alone.
// SPYC-TRAP(jar-panic-ends-the-jar): a jar thread's panic ends the jar and
// is written down, but for an upgrade's own threads, whose upgrade
// contains it; one that ends its thread alone leaves a jar half-alive.
pub(super) fn on_panic(socket: PathBuf) {
    std::panic::set_hook(Box::new(move |info| {
        let thread = std::thread::current().name().map_or_else(
            || "an unnamed thread".to_string(),
            |n| format!("thread {n}"),
        );
        // One of an upgrade's own threads (S16, #1721): the panic unwinds
        // to the thread's end, its validator and holder ended with it, and
        // the jar runs on. Whether an upgrade is refused for it is the
        // upgrade's to say: one already answered, or a reaper's, isn't.
        if crate::threads::contained() {
            crate::record::note(
                &socket,
                crate::record::Kind::Note,
                &format!("{thread} {info}; one of an upgrade's own threads, so the jar runs on"),
            );
            return;
        }
        crate::record::note(
            &socket,
            crate::record::Kind::Failure,
            &format!("{thread} {info}"),
        );
        end(&socket, PANICKED, &format!("{thread} panicked"));
    }));
}

/// The jar's socket checks begun and done, and those waiting for the
/// address now.
#[cfg(debug_assertions)]
static BEGUN: AtomicU64 = AtomicU64::new(0);
#[cfg(debug_assertions)]
static DONE: AtomicU64 = AtomicU64::new(0);
#[cfg(debug_assertions)]
static WAITING: AtomicU64 = AtomicU64::new(0);

#[cfg(debug_assertions)]
thread_local! {
    /// Whether this thread runs the jar's socket checks.
    static CHECKS: Cell<bool> = const { Cell::new(false) };
}

/// This thread runs the jar's socket checks from now on, so an end on it, its
/// own panic's, waits for none ([`gap`], #1969).
#[cfg(debug_assertions)]
pub(super) fn checks_here() {
    CHECKS.set(true);
}

/// How often a held end looks for the socket check to have run.
#[cfg(debug_assertions)]
const GAP_POLL: std::time::Duration = std::time::Duration::from_millis(10);

/// A socket check begins.
#[cfg(debug_assertions)]
pub(super) fn check_begins() {
    BEGUN.fetch_add(1, SeqCst);
}

/// A socket check is done.
#[cfg(debug_assertions)]
pub(super) fn check_done() {
    DONE.fetch_add(1, SeqCst);
}

/// A socket check found the address held, and waits for it.
#[cfg(debug_assertions)]
fn waits_for_address() {
    WAITING.fetch_add(1, SeqCst);
}

/// A socket check that waited for the address has it.
#[cfg(debug_assertions)]
fn has_address() {
    WAITING.fetch_sub(1, SeqCst);
}

/// With `SPYC_JAR_END_GAP` set, wait until a socket check begun after this
/// call has run, or one waits for the address. A check that found the
/// address held before the call is waiting still, and ends the wait too: it
/// is never waited for as one yet to begin (#1946). On the thread that runs
/// the checks there is nothing to wait for: none comes while it is here.
#[cfg(debug_assertions)]
fn gap() {
    if CHECKS.get() || crate::knobs::var_os("SPYC_JAR_END_GAP").is_none() {
        return;
    }
    let next = BEGUN.load(SeqCst) + 1;
    if DONE.load(SeqCst) < next && WAITING.load(SeqCst) == 0 {
        // Holding the end: no socket check begun since has run, none waits.
        crate::pause::at("gap-holds");
    }
    while DONE.load(SeqCst) < next && WAITING.load(SeqCst) == 0 {
        std::thread::sleep(GAP_POLL);
    }
}

#[cfg(not(debug_assertions))]
pub(super) const fn checks_here() {}

#[cfg(not(debug_assertions))]
pub(super) const fn check_begins() {}

#[cfg(not(debug_assertions))]
pub(super) const fn check_done() {}

#[cfg(not(debug_assertions))]
const fn waits_for_address() {}

#[cfg(not(debug_assertions))]
const fn has_address() {}

#[cfg(not(debug_assertions))]
const fn gap() {}
