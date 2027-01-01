//! A program that cleans up when it is asked to end.

use std::path::Path;

use super::until_gone;

/// Runs `start`, then waits until one of `asks`, the signals' names, asks it to
/// end: it runs `clean` and ends with 0. Unasked it ends once `dir` goes. It holds
/// no single quote of its own, so it goes into an `sh -c '…'` too.
///
/// It waits in a loop, never in one last `wait`: macOS's `/bin/sh`, bash 3.2, can
/// drop a signal that comes as it goes into that, and ends with 0, its trap not run.
pub fn cleans_up_when_asked(asks: &str, clean: &str, start: &str, dir: &Path) -> String {
    assert!(!clean.contains('"'), "it goes into double quotes: {clean}");
    let gone = until_gone(dir);
    format!("trap \"{clean}; exit 0\" {asks}; {start}; {gone}")
}
