//! A test's hand on the folder reads spyc makes. A [`ReadWatch`] counts the
//! `Listing` reads of one folder and, when asked, holds each before it touches
//! the disk, so a test decides when a slow folder answers.
//!
//! A watch sees its own folder only, not the folders inside it, so tests that
//! run side by side in temporary folders of their own don't meet.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::ThreadId;
use std::time::Duration;

/// The watches now in force, over every test in the process.
static WATCHES: Mutex<Vec<Arc<Watch>>> = Mutex::new(Vec::new());

/// How many watched reads have begun, over every test in the process.
static BEGUN: AtomicU64 = AtomicU64::new(0);

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn canonical(dir: &Path) -> PathBuf {
    std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf())
}

struct Watch {
    dir: PathBuf,
    /// The thread that made the watch: the only one that can let a read go.
    owner: ThreadId,
    state: Mutex<State>,
    let_go: Condvar,
    /// It sees each look for the folder too ([`super::folder_is_there`]).
    looks: bool,
}

struct State {
    holding: bool,
    /// The held reads panic once let go.
    failing: bool,
    /// The reads stopped at the hold now, each by its number in [`BEGUN`].
    held: Vec<u64>,
    /// The thread of each read, in the order they came.
    reads: Vec<ThreadId>,
}

/// One folder's watch, in force until dropped. Dropping it lets every held
/// read go, so a test that fails leaves no thread stopped.
pub struct ReadWatch(Arc<Watch>);

impl ReadWatch {
    /// Count the reads of `dir`.
    pub fn counting(dir: &Path) -> Self {
        Self::start(dir, false, false)
    }

    /// Count the reads of `dir` and hold each until [`Self::let_go`].
    pub fn holding(dir: &Path) -> Self {
        Self::start(dir, true, false)
    }

    /// [`Self::holding`], with each look for the folder as one of the reads.
    pub fn holding_looks(dir: &Path) -> Self {
        Self::start(dir, true, true)
    }

    fn start(dir: &Path, holding: bool, looks: bool) -> Self {
        let watch = Arc::new(Watch {
            dir: canonical(dir),
            owner: std::thread::current().id(),
            state: Mutex::new(State {
                holding,
                failing: false,
                held: Vec::new(),
                reads: Vec::new(),
            }),
            let_go: Condvar::new(),
            looks,
        });
        lock(&WATCHES).push(Arc::clone(&watch));
        Self(watch)
    }

    /// How many reads of the folder have begun, a held one included.
    pub fn reads(&self) -> usize {
        lock(&self.0.state).reads.len()
    }

    /// How many of them began on the calling thread: in a test that drives
    /// the loop itself, the reads that would have frozen it.
    pub fn reads_on_this_thread(&self) -> usize {
        let this = std::thread::current().id();
        let state = lock(&self.0.state);
        state.reads.iter().filter(|id| **id == this).count()
    }

    /// Wait until a read of the folder is held.
    pub fn until_held(&self) {
        crate::patience::until_seen(
            &format!("a held read of {}", self.0.dir.display()),
            Duration::from_millis(5),
            || !lock(&self.0.state).held.is_empty(),
            || format!("{} reads begun", self.reads()),
        );
    }

    /// Let the held reads go by panicking, as a bug in the read would.
    pub fn fail(&self) {
        lock(&self.0.state).failing = true;
        self.let_go();
    }

    /// Let the held reads go, and hold no later one.
    pub fn let_go(&self) {
        lock(&self.0.state).holding = false;
        self.0.let_go.notify_all();
    }
}

impl Drop for ReadWatch {
    fn drop(&mut self) {
        lock(&WATCHES).retain(|watch| !Arc::ptr_eq(watch, &self.0));
        self.let_go();
    }
}

/// Whether the calling thread's watches hold `reads` reads now: all that is
/// under way, so nothing more ends before the test lets one go.
pub fn holds(reads: usize) -> bool {
    holds_since(0, reads)
}

/// Now, for [`holds_since`].
pub fn mark() -> u64 {
    BEGUN.load(Ordering::SeqCst)
}

/// [`holds`], of the reads begun since `mark`: one held before says nothing of
/// what is under way now.
pub fn holds_since(mark: u64, reads: usize) -> bool {
    let this = std::thread::current().id();
    let watches = lock(&WATCHES).clone();
    let own = watches.iter().filter(|watch| watch.owner == this);
    let held = own.map(|watch| {
        let state = lock(&watch.state);
        state.held.iter().filter(|number| **number >= mark).count()
    });
    held.sum::<usize>() >= reads
}

/// A read of `dir` is about to begin on this thread.
///
/// Panics when the read is to be held on the thread that made the watch,
/// which would wait for itself: code meant to read off the loop read on it.
pub fn on_read(dir: &Path) {
    pass(dir, |_| true);
}

/// A look for `dir` is about to begin on this thread.
pub fn on_look(dir: &Path) {
    pass(dir, |watch| watch.looks);
}

fn pass(dir: &Path, sees: impl Fn(&Watch) -> bool) {
    let mut watches = lock(&WATCHES).clone();
    watches.retain(|watch| sees(watch));
    if watches.is_empty() {
        return;
    }
    let dir = canonical(dir);
    let this = std::thread::current().id();
    for watch in watches.iter().filter(|watch| watch.dir == dir) {
        let mut state = lock(&watch.state);
        state.reads.push(this);
        assert!(
            !state.holding || this != watch.owner,
            "{} is read on the thread that holds its reads",
            dir.display()
        );
        let number = BEGUN.fetch_add(1, Ordering::SeqCst);
        state.held.push(number);
        while state.holding {
            state = watch
                .let_go
                .wait(state)
                .unwrap_or_else(PoisonError::into_inner);
        }
        state.held.retain(|held| *held != number);
        let failing = state.failing;
        drop(state);
        assert!(!failing, "the read of {} was made to fail", dir.display());
    }
}

#[cfg(test)]
mod tests {
    use super::ReadWatch;
    use crate::fs::Listing;
    use std::path::Path;
    use std::sync::mpsc::{Receiver, TryRecvError, channel};

    /// Read `dir` on a thread of its own and send the names it lists.
    fn read_elsewhere(dir: &Path) -> Receiver<Vec<String>> {
        let (tx, rx) = channel();
        let dir = dir.to_path_buf();
        std::thread::spawn(move || {
            let listing = Listing::read(&dir).expect("the folder lists");
            let _ = tx.send(listing.entries.into_iter().map(|e| e.name).collect());
        });
        rx
    }

    #[test]
    fn a_watch_counts_its_own_folders_reads_and_no_others() {
        let tmp = tempfile::tempdir().unwrap();
        let (watched, inside) = (tmp.path().join("watched"), tmp.path().join("watched/in"));
        std::fs::create_dir_all(&inside).unwrap();
        let watch = ReadWatch::counting(&watched);
        assert_eq!(watch.reads(), 0);

        Listing::read(&watched).unwrap();
        Listing::read(&inside).unwrap();
        Listing::read(tmp.path()).unwrap();
        assert_eq!(watch.reads(), 1, "the folders around it aren't its own");

        read_elsewhere(&watched).recv().expect("the read ends");
        assert_eq!(watch.reads(), 2);
        assert_eq!(watch.reads_on_this_thread(), 1);
    }

    /// The file made while the read is held is in the listing, so the hold is
    /// before the disk is touched.
    #[test]
    fn a_held_read_sees_the_folder_as_it_is_when_let_go() {
        let tmp = tempfile::tempdir().unwrap();
        let watch = ReadWatch::holding(tmp.path());
        let read = read_elsewhere(tmp.path());
        watch.until_held();
        assert_eq!(read.try_recv(), Err(TryRecvError::Empty));
        std::fs::write(tmp.path().join("late.txt"), "").unwrap();

        watch.let_go();
        assert_eq!(read.recv().expect("the read ends"), ["late.txt"]);
        read_elsewhere(tmp.path())
            .recv()
            .expect("a read after it isn't held");
        assert_eq!(watch.reads(), 2);
    }

    #[test]
    fn a_read_held_before_a_mark_isnt_one_since() {
        let tmp = tempfile::tempdir().unwrap();
        let watch = ReadWatch::holding(tmp.path());
        let first = read_elsewhere(tmp.path());
        watch.until_held();
        let mark = super::mark();
        assert!(super::holds(1));
        assert!(!super::holds_since(mark, 1), "it was held before");

        let second = read_elsewhere(tmp.path());
        crate::patience::until(
            "the second read",
            std::time::Duration::from_millis(1),
            || super::holds(2),
        );
        assert!(super::holds_since(mark, 1));
        assert!(!super::holds_since(mark, 2));
        watch.let_go();
        first.recv().expect("the first read ends");
        second.recv().expect("the second read ends");
    }

    #[test]
    fn dropping_a_watch_lets_its_held_read_go() {
        let tmp = tempfile::tempdir().unwrap();
        let watch = ReadWatch::holding(tmp.path());
        let read = read_elsewhere(tmp.path());
        watch.until_held();
        drop(watch);
        read.recv().expect("the read ends");
    }

    #[test]
    #[should_panic(expected = "is read on the thread that holds its reads")]
    fn a_read_held_on_its_own_watchs_thread_fails_instead_of_hanging() {
        let tmp = tempfile::tempdir().unwrap();
        let _watch = ReadWatch::holding(tmp.path());
        let _ = Listing::read(tmp.path());
    }
}
