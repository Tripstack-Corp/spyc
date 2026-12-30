//! Where a purge unpacks an entry on Linux: on the disk of the user's home trash, so
//! that it goes there and a restart doesn't lose it (#2628).
//!
//! By the freedesktop rules (`crate::fs::trash`), a file on another disk than the home
//! trash goes to a trash at the top of its own. Unpacked in a `/tmp` that is a
//! mount of its own, an entry went to `/tmp/.Trash-<uid>`, which a restart empties when
//! `/tmp` is in memory. A home trash in memory is refused before anything is unpacked,
//! unless the graveyard's own copy is on that same disk, as on a live system: the two
//! go together. Of two disks in memory one may go sooner, as `/run/user` does at a
//! logout, so the file stays where it is.

use std::fs::File;
use std::io;
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};

use rustix::fs::statfs;

/// The folder the home trash is in, or, before there is a trash, the nearest one above
/// it that is there, for the entry whose tarball is `stored`. What a killed spyc's purge
/// left in one of those goes.
pub(super) fn beside(stored: &File) -> io::Result<PathBuf> {
    let trash = crate::fs::trash::home_trash()?;
    let there = trash.ancestors().find_map(|at| at.canonicalize().ok());
    let there = there.ok_or(io::ErrorKind::NotFound)?;
    let beside = match there.parent() {
        Some(folder) if trash.exists() => folder,
        _ => &there,
    };
    // Where the trash is a mount of its own, a file from beside it may go to the trash of
    // that disk instead, so neither may be in memory.
    let stored = stored.metadata()?.dev();
    for at in [&there, beside] {
        if Disk::of(at)?.may_go_before(stored) {
            return Err(io::Error::other(format!(
                "the trash, {}, is in memory and may be emptied before the graveyard is: \
                 kept in the graveyard",
                trash.display()
            )));
        }
    }
    // A killed one was further up if there was no trash yet, nor the folders for one.
    crate::fs::ops::take_what_purges_left(&trash);
    Ok(beside.to_path_buf())
}

/// The disk a folder is on.
struct Disk {
    device: u64,
    /// It is a tmpfs or a ramfs.
    in_memory: bool,
}

impl Disk {
    fn of(at: &Path) -> io::Result<Self> {
        const TMPFS: i128 = 0x0102_1994;
        const RAMFS: i128 = 0x8584_58f6;
        Ok(Self {
            device: at.metadata()?.dev(),
            in_memory: [TMPFS, RAMFS].contains(&i128::from(statfs(at)?.f_type)),
        })
    }

    /// Whether what is on it may be lost while what is on the device `other` is not.
    const fn may_go_before(&self, other: u64) -> bool {
        self.in_memory && self.device != other
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The kind of each disk is asked of the machine, but no test can count on two in
    /// memory that it may write to.
    #[test]
    fn only_the_graveyards_own_disk_in_memory_is_no_worse_a_place() {
        let disk = |device, in_memory| Disk { device, in_memory };
        let graveyard = 7;
        assert!(!disk(7, true).may_go_before(graveyard), "they go together");
        assert!(
            disk(8, true).may_go_before(graveyard),
            "/run/user, at a logout"
        );
        assert!(!disk(8, false).may_go_before(graveyard));
        let shm = Disk::of(Path::new("/dev/shm")).unwrap();
        assert!(shm.in_memory && !shm.may_go_before(shm.device));
        assert!(!Disk::of(Path::new("/var/tmp")).unwrap().in_memory);
    }
}
