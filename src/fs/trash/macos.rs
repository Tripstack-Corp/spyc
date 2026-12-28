//! The trash of macOS: Finder's, then `NSFileManager`'s.
//!
//! Finder goes first, as only it records where an item was, for its "Put Back". It is
//! asked by AppleScript, for which the terminal needs the Automation permission, and a
//! program in a terminal can't ask for that: a refusal is a bare `-1743`.
//! `trashItemAtURL` needs none, so it is next, and once it has worked after a refusal it
//! goes first: hundreds of entries don't each wait for a script.

use super::about;
use objc2_foundation::{NSFileManager, NSURL};
use std::io::{self, Read as _, Seek as _};
use std::ops::Deref;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};

/// A test's trash is `stand_in`'s.
#[cfg(not(test))]
pub(super) fn put(paths: &[PathBuf]) -> io::Result<()> {
    static FINDER_REFUSES: AtomicBool = AtomicBool::new(false);
    in_order(paths, &FINDER_REFUSES, finder, file_manager)
}

/// Move `paths` by `finder`, or by `file_manager` when the first `refuses`, now or before.
/// The error of both is Finder's, as that one names the cause.
pub(super) fn in_order(
    paths: &[PathBuf],
    refuses: &AtomicBool,
    finder: impl Fn(&[PathBuf]) -> io::Result<()>,
    file_manager: impl Fn(&[PathBuf]) -> io::Result<()>,
) -> io::Result<()> {
    if refuses.load(Ordering::Relaxed) {
        return seen_gone(paths, file_manager);
    }
    let Err(refusal) = seen_gone(paths, finder) else {
        return Ok(());
    };
    // One that went though Finder failed may not be in the trash.
    if !paths.iter().all(|at| is_there(at)) || seen_gone(paths, file_manager).is_err() {
        return Err(refusal);
    }
    refuses.store(true, Ordering::Relaxed);
    Ok(())
}

/// Move `paths` by `way`, whose word alone isn't enough: an item it says it moved, and
/// that is still there, wasn't.
fn seen_gone(paths: &[PathBuf], way: impl Fn(&[PathBuf]) -> io::Result<()>) -> io::Result<()> {
    way(paths)?;
    let left = paths.iter().find(|at| is_there(at));
    left.map_or(Ok(()), |at| Err(about(at, "it is still there")))
}

/// Whether something is at `at`, or may be: only an absence is sure.
fn is_there(at: &Path) -> bool {
    let there = std::fs::symlink_metadata(at);
    !there.is_err_and(|e| e.kind() == io::ErrorKind::NotFound)
}

/// Makes `theItems` of the script's arguments.
pub(super) const ITEMS: &str = "on run argv
set theItems to {}
repeat with onePath in argv
set end of theItems to POSIX file (contents of onePath)
end repeat
";
const DELETE: &str = "tell application \"Finder\" to delete theItems
end run";

/// The script, with `paths` as its arguments. None is in its text, to be read as a part
/// of it, and each is absolute, so none is read as an option.
pub(super) fn script(paths: &[PathBuf]) -> io::Result<Command> {
    let mut script = Command::new("/usr/bin/osascript");
    script.args(["-e", &format!("{ITEMS}{DELETE}")]);
    for at in paths {
        script.arg(in_unicode(at)?);
    }
    Ok(script)
}

pub(super) fn finder(paths: &[PathBuf]) -> io::Result<()> {
    let mut script = script(paths)?;
    // Not a pipe: a program that spyc starts meanwhile could hold it open.
    let mut said = crate::state::private::nameless_file()?;
    let quiet = script.stdin(Stdio::null()).stdout(Stdio::null());
    quiet.stderr(said.try_clone()?);
    let mut asked = crate::fork_lock::forking(|| script.spawn())?;
    if asked.wait()?.success() {
        return Ok(());
    }
    let mut why = Vec::new();
    said.rewind()?;
    said.read_to_end(&mut why)?;
    let why = String::from_utf8_lossy(&why);
    Err(io::Error::other(format!("Finder: {}", why.trim())))
}

pub(super) fn file_manager(paths: &[PathBuf]) -> io::Result<()> {
    // All of them first: one that has no URL then stops it with nothing moved.
    let urls = paths.iter().map(|at| url(at));
    let urls = urls.collect::<io::Result<Vec<_>>>()?;
    let manager = NSFileManager::defaultManager();
    for (at, url) in paths.iter().zip(&urls) {
        let moved = manager.trashItemAtURL_resultingItemURL_error(url, None);
        moved.map_err(|e| about(at, &e.localizedDescription().to_string()))?;
    }
    Ok(())
}

/// The file URL of `at`, if it leads back to `at` byte for byte. A link to a folder is
/// no folder here: with a `/` after it, the URL would be of what it leads to.
pub(super) fn url(at: &Path) -> io::Result<impl Deref<Target = NSURL>> {
    in_unicode(at)?;
    let is_folder = std::fs::symlink_metadata(at).is_ok_and(|there| there.is_dir());
    let url = if is_folder {
        NSURL::from_directory_path(at)
    } else {
        NSURL::from_file_path(at)
    };
    url.filter(|url| url.to_file_path().is_some_and(|back| back == at))
        .ok_or_else(|| about(at, "macOS has no URL for it"))
}

/// Neither a script nor a URL takes another: it would name another file, or none.
fn in_unicode(at: &Path) -> io::Result<&str> {
    at.to_str().ok_or_else(|| about(at, "its name isn't UTF-8"))
}
