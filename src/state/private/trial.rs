//! Whether a folder of the state directory takes a file, found out by putting
//! one there: asked before something that can't be undone is done for that
//! file's sake. A look at the folder's rights would miss a full disk, and a
//! folder that a write sets right first or refuses to trust.

use std::io::{self, Write as _};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

use rustix::fs::OFlags;

/// The number in the next file's name.
static NEXT: AtomicU64 = AtomicU64::new(0);

/// What is written: more than the few small files a start keeps.
const SIZE: usize = 16 << 10;

/// Refused as a [`super::write`] of a new file in `dir` would be, which makes
/// and closes the same folders. The file loses its name before anything is
/// written in it, so none is left there.
pub fn takes_a_file(dir: &Path) -> io::Result<()> {
    let (at, mut file) = loop {
        let at = dir.join(format!(
            ".trial.{}.{}.tmp",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        match super::open_file(&at, OFlags::EXCL) {
            // One a spyc of this pid left, killed before it took it away.
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            opened => break (at, opened?),
        }
    };
    super::remove(&at)?;
    file.write_all(&[0; SIZE])
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A spyc killed between the two leaves its file, whose name another of its
    /// pid comes to, as in a container: that refuses nothing, and it is left.
    #[test]
    fn a_name_that_is_taken_refuses_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let from = NEXT.load(Ordering::Relaxed);
        let taken = |n| {
            dir.path()
                .join(format!(".trial.{}.{n}.tmp", std::process::id()))
        };
        let elsewhere = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(elsewhere.path(), "another's").unwrap();
        for n in from..from + 64 {
            if n % 2 == 0 {
                std::fs::write(taken(n), "another's").unwrap();
            } else {
                std::os::unix::fs::symlink(elsewhere.path(), taken(n)).unwrap();
            }
        }
        takes_a_file(dir.path()).unwrap();
        for n in from..from + 64 {
            assert_eq!(std::fs::read_to_string(taken(n)).unwrap(), "another's");
        }
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 64);
    }
}
