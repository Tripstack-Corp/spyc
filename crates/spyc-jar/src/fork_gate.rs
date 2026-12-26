//! The lock no process forks under while a test writes a program (spyc's
//! `src/fork_lock.rs` says why, and is how spyc's code and tests reach it).
//!
//! It stands here, behind `test-support`, to be one lock for a test's process:
//! an integration test's own code and the library it links are two crates, and
//! the library, built without `cfg(test)`, starts programs in that process too.
//! It takes the lock only where a test has: a spyc a test runs takes none, as
//! one that ships doesn't.

/// Run `write`, spyc's own write of a program: under the lock in a process
/// whose tests use it.
pub fn writing_in_spyc<T>(write: impl FnOnce() -> T) -> T {
    #[cfg(any(test, feature = "test-support"))]
    if lock::in_use() {
        return lock::writing(write);
    }
    write()
}

/// Run `start`, spyc's own start of a process: under the lock in a process
/// whose tests use it.
pub fn forking_in_spyc<T>(start: impl FnOnce() -> T) -> T {
    #[cfg(any(test, feature = "test-support"))]
    if lock::in_use() {
        return lock::forking(start);
    }
    start()
}

#[cfg(any(test, feature = "test-support"))]
pub use lock::{forking, writing};

#[cfg(any(test, feature = "test-support"))]
mod lock {
    use std::cell::Cell;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{PoisonError, RwLock};

    /// Held for writing while a test's program is open for writing, and for
    /// reading while a process is started; on macOS for writing then too.
    static PROGRAMS: RwLock<()> = RwLock::new(());

    /// Whether a test of this process has taken [`PROGRAMS`].
    static IN_USE: AtomicBool = AtomicBool::new(false);

    thread_local! {
        /// Whether this thread holds [`PROGRAMS`].
        static HELD: Cell<bool> = const { Cell::new(false) };
    }

    pub(super) fn in_use() -> bool {
        IN_USE.load(Ordering::SeqCst)
    }

    /// Run `f` holding [`PROGRAMS`] as `take` takes it.
    fn held<G, T>(take: impl FnOnce() -> G, f: impl FnOnce() -> T) -> T {
        struct Mark;
        impl Drop for Mark {
            fn drop(&mut self) {
                HELD.with(|h| h.set(false));
            }
        }
        assert!(
            !HELD.with(Cell::get),
            "the fork lock taken again by the thread that holds it: it would wait for ever (#1891)"
        );
        IN_USE.store(true, Ordering::SeqCst);
        let guard = take();
        HELD.with(|h| h.set(true));
        let mark = Mark;
        let out = f();
        drop(mark);
        drop(guard);
        out
    }

    /// Run `write`, which writes a program started later and does nothing
    /// else, while no process forks.
    ///
    /// # Panics
    ///
    /// When this thread holds the lock.
    pub fn writing<T>(write: impl FnOnce() -> T) -> T {
        held(
            || PROGRAMS.write().unwrap_or_else(PoisonError::into_inner),
            write,
        )
    }

    /// Run `start`, which starts a process and does nothing else, while no
    /// program is open for writing, and on macOS while no other is started.
    ///
    /// # Panics
    ///
    /// When this thread holds the lock.
    pub fn forking<T>(start: impl FnOnce() -> T) -> T {
        if cfg!(target_os = "macos") {
            return writing(start);
        }
        held(
            || PROGRAMS.read().unwrap_or_else(PoisonError::into_inner),
            start,
        )
    }
}
