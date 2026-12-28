//! What the user saves from a pager or a pane's scrollback, in a file named for the time.

use std::io::{self, Write as _};
use std::path::{Path, PathBuf};

/// Save `text` in `dir` as `<kind>_<time>.txt`. Where it went.
pub fn save_new(dir: &Path, kind: &str, text: &str) -> io::Result<PathBuf> {
    let now = crate::sysinfo::format_now().replace([' ', ':'], "_");
    let stamp = now.trim_end_matches("_UTC");
    save_as(dir, &format!("{kind}_{stamp}"), text)
}

fn save_as(dir: &Path, stem: &str, text: &str) -> io::Result<PathBuf> {
    let path = dir.join(format!("{stem}.txt"));
    std::fs::write(&path, text)?;
    Ok(path)
}
