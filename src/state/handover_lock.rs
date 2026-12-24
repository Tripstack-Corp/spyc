//! A session's handover lock: a `flock` on a file beside the saved session,
//! so a `spyc -r` meanwhile finds a fact that the session is on its way
//! (`state::sessions`'s `handover_held` reads it). A `:detach` holds the moved
//! session's from before it saves it until the jars it moves are let go
//! (#2037). A spyc that asks for an `:attach` holds the other session's from
//! before it asks until it has taken that session's jars and removed its file
//! ([`Taking`], #2102): the spyc that gives it up lets its jars go and quits
//! before then, and nothing else says the session isn't a crash's.
//!
//! Only the lock is read, never the file: one no live spyc holds reads as no
//! handover, and the kernel lets the lock go when its spyc dies. So making
//! or removing the file is no handover's write (`handover_fault`'s
//! NOT_HANDOVER), and a crash on either side of it leaves what a reader
//! takes as fact as it was.

use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};

use rustix::fs::{FlockOperation, flock};
use rustix::io::Errno;

/// The lock file a spyc holds while it hands over the session saved under
/// `id` in `dir`, the sessions' directory.
pub fn path(dir: &Path, id: u64) -> PathBuf {
    dir.join(format!("{id}.handover"))
}

/// Take the handover lock of the session saved under `id`: a `:detach`
/// holds it from before it saves the moved session until it lets the moved
/// jars go, while its own file still names them. A `flock`: the kernel
/// lets it go when the spyc dies, and a reader closing its own descriptor
/// doesn't.
pub fn hold(id: u64) -> io::Result<File> {
    let dir = crate::state::sessions::sessions_dir()
        .ok_or_else(|| io::Error::other("no state directory to hold a handover in"))?;
    let file = crate::state::private::open_file(&path(&dir, id), rustix::fs::OFlags::empty())?;
    flock(&file, FlockOperation::NonBlockingLockExclusive)?;
    Ok(file)
}

/// Let go of the handover lock `lock` of the session saved under `id`,
/// its file removed.
pub fn let_go(id: u64, lock: File) {
    if let Some(dir) = crate::state::sessions::sessions_dir() {
        let _ = std::fs::remove_file(path(&dir, id));
    }
    drop(lock);
}

/// The handover lock of a session another spyc gives up, held by the spyc
/// that takes it (`:attach`, #2102) and let go as this drops, its file
/// removed.
#[derive(Debug)]
pub struct Taking {
    id: u64,
    path: PathBuf,
    _lock: File,
}

impl Taking {
    /// Hold the lock of the session saved under `id` in `dir`: `None` while
    /// another spyc holds it. A `spyc -r` that looks at the lock shares it
    /// for a moment, and is never taken for a holder.
    pub fn hold(dir: &Path, id: u64) -> io::Result<Option<Self>> {
        let path = path(dir, id);
        loop {
            let lock = crate::state::private::open_file(&path, rustix::fs::OFlags::empty())?;
            #[cfg(test)]
            if let Some(then) = tests::OPENED.take() {
                then();
            }
            if !locked_alone(&lock)? {
                return Ok(None);
            }
            // Its last holder removes the file as it lets go: a lock on a
            // file no longer at the path is one no reader finds.
            if crate::state::private::look(&path)
                .is_ok_and(|now| now.is_open_in(&lock).unwrap_or(false))
            {
                return Ok(Some(Self {
                    id,
                    path,
                    _lock: lock,
                }));
            }
        }
    }

    /// The saved id of the session it holds.
    pub const fn id(&self) -> u64 {
        self.id
    }
}

impl Drop for Taking {
    fn drop(&mut self) {
        let _ = crate::state::private::remove(&self.path);
    }
}

/// Take `lock` for this spyc alone: `false` when another holds it alone.
/// One that can be shared has only readers, each about to let go.
fn locked_alone(lock: &File) -> io::Result<bool> {
    loop {
        match flock(lock, FlockOperation::NonBlockingLockExclusive) {
            Ok(()) => return Ok(true),
            Err(Errno::AGAIN) => {}
            Err(e) => return Err(e.into()),
        }
        match flock(lock, FlockOperation::NonBlockingLockShared) {
            Ok(()) => flock(lock, FlockOperation::Unlock)?,
            Err(Errno::AGAIN) => return Ok(false),
            Err(e) => return Err(e.into()),
        }
        std::thread::yield_now();
    }
}

#[cfg(test)]
mod tests {
    use super::{Taking, path};
    use rustix::fs::{FlockOperation, flock};
    use std::cell::RefCell;

    type Step = RefCell<Option<Box<dyn FnOnce()>>>;

    thread_local! {
        /// Run once, on this thread, as [`Taking::hold`] has opened the lock
        /// file and not yet locked it.
        pub(super) static OPENED: Step = const { RefCell::new(None) };
    }

    /// The last holder removes the file as a taker has it open: the taker's
    /// lock is on a file nobody else would find, so it takes the one at the
    /// path instead, and a second spyc is refused.
    #[test]
    fn a_lock_whose_file_went_as_it_was_taken_is_taken_at_the_path() {
        let dir = tempfile::tempdir().unwrap();
        let at = path(dir.path(), 7);
        OPENED.set(Some(Box::new(move || std::fs::remove_file(at).unwrap())));
        let held = Taking::hold(dir.path(), 7).unwrap().expect("a free lock");
        assert!(path(dir.path(), 7).exists(), "its file isn't at the path");
        assert!(
            Taking::hold(dir.path(), 7).unwrap().is_none(),
            "a second spyc has the session too"
        );
        drop(held);
    }

    /// Of two spycs that ask for one session, the second is refused, and once
    /// the first lets go the lock can be taken again, its file gone between.
    #[test]
    fn one_spyc_at_a_time_takes_a_session() {
        let dir = tempfile::tempdir().unwrap();
        let first = Taking::hold(dir.path(), 7).unwrap().expect("a free lock");
        assert_eq!(first.id(), 7);
        assert!(Taking::hold(dir.path(), 7).unwrap().is_none());
        assert!(Taking::hold(dir.path(), 8).unwrap().is_some());
        drop(first);
        assert!(!path(dir.path(), 7).exists());
        assert!(Taking::hold(dir.path(), 7).unwrap().is_some());
    }

    /// A `spyc -r` that looks at the lock as it is taken shares it: the taker
    /// waits for it to let go, and isn't told another spyc has the session.
    #[test]
    fn a_reader_of_the_lock_is_no_holder() {
        let dir = tempfile::tempdir().unwrap();
        let reader = std::fs::File::create(path(dir.path(), 7)).unwrap();
        flock(&reader, FlockOperation::NonBlockingLockShared).unwrap();
        std::thread::scope(|s| {
            let taker = s.spawn(|| Taking::hold(dir.path(), 7).unwrap().is_some());
            // Time for the taker to meet the reader; too short only makes
            // this test see less.
            std::thread::sleep(std::time::Duration::from_millis(50));
            drop(reader);
            assert!(taker.join().unwrap(), "a reader was taken for a holder");
        });
    }
}
