//! Whether a folder of the state directory takes a file, found out by putting
//! one there: asked before something that can't be undone is done for that
//! file's sake. A look at the folder's rights would miss a full disk, and a
//! folder that a write sets right first or refuses to trust.

use std::io::{self, Write as _};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

use rustix::fs::{AtFlags, Mode, OFlags};

/// What is written: more than the few small files a start keeps.
const SIZE: usize = 16 << 10;

/// Refused as a [`super::write`] of a new file in `dir` would be, which makes
/// and closes the same folders. The file loses its name before anything is
/// written in it, so none is left there.
pub fn takes_a_file(dir: &Path) -> io::Result<()> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let at = dir.join(format!(
        ".trial.{}.{}.tmp",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let (dir, name) = super::split(&at, true)?;
    let fd = rustix::fs::openat(
        &dir,
        name,
        OFlags::CREATE | OFlags::EXCL | OFlags::WRONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::RUSR | Mode::WUSR,
    )?;
    rustix::fs::unlinkat(&dir, name, AtFlags::empty())?;
    std::fs::File::from(fd).write_all(&[0; SIZE])
}
