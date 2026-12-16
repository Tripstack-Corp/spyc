//! A `:detach`'s handover lock (#2037): a `flock` on a file beside the
//! moved session's, held from before that session is saved until the jars
//! it moves are let go, so a `spyc -r` meanwhile finds a fact that the
//! session is on its way (`state::sessions`'s `handover_held` reads it).
//!
//! Only the lock is read, never the file: one no live spyc holds reads as no
//! handover, and the kernel lets the lock go when its spyc dies. So making
//! or removing the file is no handover's write (`handover_fault`'s
//! NOT_HANDOVER), and a crash on either side of it leaves what a reader
//! takes as fact as it was.

use std::path::{Path, PathBuf};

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
pub fn hold(id: u64) -> std::io::Result<std::fs::File> {
    let dir = crate::state::sessions::sessions_dir()
        .ok_or_else(|| std::io::Error::other("no state directory to hold a handover in"))?;
    std::fs::create_dir_all(&dir)?;
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path(&dir, id))?;
    rustix::fs::flock(&file, rustix::fs::FlockOperation::NonBlockingLockExclusive)?;
    Ok(file)
}

/// Let go of the handover lock `lock` of the session saved under `id`,
/// its file removed.
pub fn let_go(id: u64, lock: std::fs::File) {
    if let Some(dir) = crate::state::sessions::sessions_dir() {
        let _ = std::fs::remove_file(path(&dir, id));
    }
    drop(lock);
}
