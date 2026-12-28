//! What a test on macOS has for a trash, as the real one is the user's: a folder of its
//! own, by the freedesktop rules, and without one every purge fails.

use std::cell::RefCell;
use std::io;
use std::path::{Path, PathBuf};

thread_local! {
    static TRASH: RefCell<Option<PathBuf>> = const { RefCell::new(None) };
}

/// Run `then` with the folder `trash` for this thread's trash.
pub fn with<T>(trash: &Path, then: impl FnOnce() -> T) -> T {
    TRASH.set(Some(trash.to_path_buf()));
    let done = then();
    TRASH.set(None);
    done
}

pub(super) fn put(paths: &[PathBuf]) -> io::Result<()> {
    let trash = TRASH.with_borrow(Clone::clone);
    let trash = trash.ok_or_else(|| io::Error::other("this test has no trash of its own"))?;
    super::freedesktop::put(paths, &trash)
}
