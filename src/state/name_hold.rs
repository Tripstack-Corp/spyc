//! A running session's hold on its name, so no launch draws the name of
//! another running spyc (#2158): two plain spycs of one name write one event
//! log, and neither can then tell its lines from the other's.
//!
//! A hold is a `flock` on `<state>/names/<NAME>.lock`, kept as long as the
//! session goes by the name. Sessions that go by one name on purpose
//! (`:name`) each share it. A draw first takes it alone, which it can't while
//! any spyc shares it, then shares it like the rest. A session given its name
//! asks for it alone first too, and so learns whether another has it
//! ([`NameHold::shared`]). The kernel lets a hold go when its spyc dies, so
//! only the lock is read, never the file: one a crash leaves says nothing.
//! Where no hold can be had (no state directory, a file system without
//! `flock`) a draw goes by the other checks alone, and a name isn't known to
//! be shared.

use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};

use rustix::fs::{FlockOperation, flock};
use rustix::io::Errno;

/// This session's hold on the name it goes by, let go when dropped.
#[derive(Debug)]
pub struct NameHold {
    name: String,
    /// The locked file and its path; `None` when no hold could be had.
    lock: Option<(File, PathBuf)>,
    shared: bool,
}

impl NameHold {
    /// Take `name`, just drawn; `None` when a running spyc goes by it.
    pub fn drawn(name: String) -> Option<Self> {
        match take(&name, true) {
            Ok(None) => None,
            lock => Some(Self {
                name,
                lock: lock.ok().flatten(),
                shared: false,
            }),
        }
    }

    /// Hold `name`, given to the session, beside any other that goes by it;
    /// `None` while a draw or the end of another's hold has the lock alone,
    /// a moment: ask again.
    pub fn given(name: &str) -> Option<Self> {
        let mut lock = take(name, true);
        let shared = matches!(lock, Ok(None));
        if shared {
            lock = take(name, false);
        }
        match lock {
            Ok(None) => None,
            lock => Some(Self {
                name: name.to_string(),
                lock: lock.ok().flatten(),
                shared,
            }),
        }
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    /// Whether another running spyc went by the name as this one took it.
    pub const fn shared(&self) -> bool {
        self.shared
    }
}

/// The hold's file goes with its last holder.
impl Drop for NameHold {
    fn drop(&mut self) {
        if let Some((file, path)) = &self.lock
            && flock(file, FlockOperation::NonBlockingLockExclusive).is_ok()
            && still_at(file, path)
        {
            let _ = crate::state::private::remove(path);
        }
    }
}

/// Lock `name`'s file, shared, once alone in it when `alone`; `None` when
/// another has it. Turning a lock from one kind to the other lets it go in
/// between, so a draw that lost it there to another draw is told so too. A
/// file its last holder removed before the lock came is no one's: look again.
fn take(name: &str, alone: bool) -> io::Result<Option<(File, PathBuf)>> {
    let path = crate::state::state_root()
        .and_then(|root| crate::state::event_log::file_for(&root.join("names"), name))
        .ok_or_else(|| io::Error::other("nowhere to hold this name"))?
        .with_extension("lock");
    loop {
        let file = crate::state::private::open_file(&path, rustix::fs::OFlags::empty())?;
        if alone && !locked(&file, FlockOperation::NonBlockingLockExclusive)? {
            return Ok(None);
        }
        if !locked(&file, FlockOperation::NonBlockingLockShared)? {
            return Ok(None);
        }
        if still_at(&file, &path) {
            return Ok(Some((file, path)));
        }
    }
}

fn locked(file: &File, how: FlockOperation) -> io::Result<bool> {
    match flock(file, how) {
        Ok(()) => Ok(true),
        Err(Errno::WOULDBLOCK) => Ok(false),
        Err(e) => Err(e.into()),
    }
}

/// Whether `path` still names `file`.
fn still_at(file: &File, path: &Path) -> bool {
    crate::state::private::look(path).is_ok_and(|now| now.is_open_in(file).unwrap_or(false))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn in_a_state(test: impl FnOnce(&Path)) {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("state");
        crate::state::with_state_root(&root, || test(&root.join("names")));
    }

    fn drawn(name: &str) -> Option<NameHold> {
        NameHold::drawn(name.to_string())
    }

    /// A name is drawn once while its session runs, and again after; the
    /// last to go by it leaves no file behind.
    #[test]
    fn a_name_is_drawn_by_one_session_at_a_time() {
        in_a_state(|names| {
            let first = drawn("SAGE_MACE").expect("a free name");
            assert!(first.lock.is_some(), "premise: the hold is a lock");
            assert!(drawn("SAGE_MACE").is_none(), "drawn twice");
            assert!(drawn("SAGE_CLOVE").is_some(), "another name is free");
            drop(first);
            assert_eq!(std::fs::read_dir(names).unwrap().count(), 0);
            assert!(drawn("SAGE_MACE").is_some(), "free once its session ended");
        });
    }

    /// Sessions given one name share it, and it is drawn only once the last
    /// has left it.
    #[test]
    fn a_name_two_sessions_share_is_drawn_once_both_left_it() {
        in_a_state(|_| {
            let first = drawn("SAGE_MACE").expect("a free name");
            let second = NameHold::given("SAGE_MACE").expect("shared");
            assert!(second.lock.is_some(), "the second holds it too");
            assert!(second.shared() && !first.shared(), "who came to the other");
            drop(first);
            assert!(drawn("SAGE_MACE").is_none(), "the second still goes by it");
            drop(second);
            let alone = NameHold::given("SAGE_MACE").expect("a free name");
            assert!(!alone.shared(), "shared with no one");
            drop(alone);
            assert!(drawn("SAGE_MACE").is_some());
        });
    }

    /// While another has a name's lock alone, the name isn't given without a
    /// lock: the session asks again, and then holds it.
    #[test]
    fn a_name_whose_lock_another_has_alone_is_asked_for_again() {
        in_a_state(|names| {
            let path = names.join("SAGE_MACE.lock");
            let file = crate::state::private::open_file(&path, rustix::fs::OFlags::empty())
                .expect("the name's lock file");
            flock(&file, FlockOperation::NonBlockingLockExclusive).unwrap();
            assert!(NameHold::given("SAGE_MACE").is_none(), "held with no lock");
            // Let go, not only closed: a child another test forks has a copy of
            // the file until it runs its program.
            flock(&file, FlockOperation::Unlock).unwrap();
            drop(file);
            let hold = NameHold::given("SAGE_MACE").expect("a free name");
            assert!(hold.lock.is_some(), "held with no lock");
        });
    }

    /// A hold whose file another's end already removed leaves alone the file a
    /// later draw made in its place.
    #[test]
    fn a_hold_removes_only_the_file_it_locked() {
        in_a_state(|names| {
            let first = drawn("SAGE_MACE").expect("a free name");
            std::fs::remove_file(names.join("SAGE_MACE.lock")).unwrap();
            let second = drawn("SAGE_MACE").expect("a free name");
            drop(first);
            assert!(drawn("SAGE_MACE").is_none(), "the second's file went");
            drop(second);
            assert_eq!(std::fs::read_dir(names).unwrap().count(), 0);
        });
    }

    /// Draws of one name at the same moment, as holds on it end, shared ones
    /// among them: never do two draws have it at once.
    #[test]
    fn of_draws_at_once_one_holds_the_name() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("state");
        let (holding, won) = (AtomicUsize::new(0), AtomicUsize::new(0));
        std::thread::scope(|s| {
            for _ in 0..4 {
                s.spawn(|| {
                    crate::state::with_state_root(&root, || {
                        for _ in 0..3000 {
                            if let Some(hold) = drawn("SAGE_MACE") {
                                assert!(hold.lock.is_some(), "a draw went without a lock");
                                assert_eq!(holding.fetch_add(1, Ordering::SeqCst), 0);
                                won.fetch_add(1, Ordering::SeqCst);
                                std::thread::yield_now();
                                holding.fetch_sub(1, Ordering::SeqCst);
                            } else {
                                drop(NameHold::given("SAGE_MACE"));
                            }
                        }
                    });
                });
            }
        });
        assert!(won.into_inner() > 0, "premise: a draw won");
    }

    /// With nowhere to hold it, a name is still given.
    #[test]
    fn a_name_that_cant_be_held_is_still_drawn() {
        in_a_state(|names| {
            std::fs::create_dir_all(names.parent().unwrap()).unwrap();
            std::fs::write(names, "no directory").unwrap();
            let hold = drawn("SAGE_MACE").expect("a name");
            assert!(hold.lock.is_none() && hold.name() == "SAGE_MACE");
            assert!(NameHold::given("SAGE_MACE").is_some());
        });
    }
}
