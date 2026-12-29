//! What the state directory's checks say on stderr, once a run for each path.

use std::path::{Path, PathBuf};

/// That `dir`, whose mode was `was`, is closed to others now.
pub(super) fn said_closed(dir: &Path, was: u32) {
    let _ = say_once(
        dir,
        &format!(
            "spyc: {} was open to other users (mode {:o}); it is 0700 now",
            dir.display(),
            was & 0o777
        ),
    );
}

/// Say `line` on stderr, once a run for `path`: whether it said it now.
pub(super) fn say_once(path: &Path, line: &str) -> bool {
    static SAID: std::sync::Mutex<Vec<PathBuf>> = std::sync::Mutex::new(Vec::new());
    let mut said = SAID
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if said.iter().any(|p| p == path) {
        return false;
    }
    said.push(path.to_path_buf());
    drop(said);
    crate::stderr_capture::say(line);
    true
}
