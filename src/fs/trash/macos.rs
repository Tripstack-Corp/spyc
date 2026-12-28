//! The trash of macOS: Finder's, then `NSFileManager`'s.
//!
//! Finder goes first, as only it records where an item was, for its "Put Back". It is
//! asked by AppleScript, for which the terminal needs the Automation permission, and a
//! program in a terminal can't ask for that: a refusal is a bare `-1743`.
//! `trashItemAtURL` needs none, so it is next, and once it has worked after a refusal it
//! goes first: hundreds of entries don't each wait for a script.
//!
//! Finder isn't asked at all about what it could delete at once or would ask the user
//! about ([`is_for_finder`]). Nor is there a bound of spyc's on its answer: ending the
//! script takes back nothing that Finder was told. AppleScript has one of its own, after
//! which Finder may still be at it ([`no_success`]).

use super::{about, of};
use objc2_foundation::{NSFileManager, NSSearchPathDirectory, NSSearchPathDomainMask, NSURL};
use rustix::fs::{FlockOperation, flock};
use std::ffi::OsStr;
use std::fs::{self, Permissions};
use std::io::{self, Read as _, Seek as _};
use std::ops::Deref;
use std::os::fd::OwnedFd;
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};

/// A test's trash is `stand_in`'s.
#[cfg(not(test))]
pub(super) fn put(paths: &[PathBuf]) -> io::Result<()> {
    static FINDER_REFUSES: AtomicBool = AtomicBool::new(false);
    if !is_for_finder(paths) {
        return seen_gone(paths, file_manager);
    }
    in_order(paths, &FINDER_REFUSES, finder, file_manager)
}

/// Whether Finder may be asked to move `paths`. Not when one is
/// - on a disk with no trash, where Finder may delete it at once. A disk whose trash
///   isn't made yet counts as one: `NSFileManager` makes it, or refuses.
/// - a folder closed to writing, which `NSFileManager` moves once it is open.
/// - what macOS moves along with a file, and Finder then doesn't find.
pub(super) fn is_for_finder(paths: &[PathBuf]) -> bool {
    let is = |at: &PathBuf| has_trash(at) && closed(at).is_none() && !goes_along(at, paths);
    paths.iter().all(is)
}

/// Whether the disk that `at` is on has a trash, by the system's word.
fn has_trash(at: &Path) -> bool {
    let trash = NSSearchPathDirectory::TrashDirectory;
    let mine = NSSearchPathDomainMask::UserDomainMask;
    url(at).is_ok_and(|url| {
        NSFileManager::defaultManager()
            .URLForDirectory_inDomain_appropriateForURL_create_error(trash, mine, Some(&url), false)
            .is_ok()
    })
}

/// The mode of the folder at `at`, if its owner may not write in it.
fn closed(at: &Path) -> Option<u32> {
    let there = fs::symlink_metadata(at).ok()?;
    let mode = there.permissions().mode() & 0o7777;
    (there.is_dir() && mode & 0o200 == 0).then_some(mode)
}

/// Whether `at` is named as where macOS keeps the attributes of another of `paths`, on a
/// disk with none: `._a` for `a`. There the move of `a` takes it along.
fn goes_along(at: &Path, paths: &[PathBuf]) -> bool {
    let name = at.file_name().unwrap_or_default().as_bytes();
    name.strip_prefix(b"._").is_some_and(|file| {
        let file = at.with_file_name(OsStr::from_bytes(file));
        paths.contains(&file)
    })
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
    // It may be moving them still.
    if refusal.kind() == io::ErrorKind::TimedOut {
        return Err(refusal);
    }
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
    let there = fs::symlink_metadata(at);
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
    let ended = asked.wait()?;
    if ended.success() {
        return Ok(());
    }
    let mut why = Vec::new();
    said.rewind()?;
    said.read_to_end(&mut why)?;
    Err(no_success(ended.code(), &String::from_utf8_lossy(&why)))
}

/// The error of a script that ended with `code`, or by a signal, and said `why`. It is
/// `TimedOut` when Finder may have been told and hasn't answered.
pub(super) fn no_success(code: Option<i32>, why: &str) -> io::Error {
    /// `errAETimeout`, as `osascript` ends its line.
    const NO_ANSWER: &str = "(-1712)";
    let why = why.trim();
    if code.is_none() || why.ends_with(NO_ANSWER) {
        let why = format!("Finder didn't answer and may still move it: {why}");
        return io::Error::new(io::ErrorKind::TimedOut, why);
    }
    io::Error::other(format!("Finder: {why}"))
}

pub(super) fn file_manager(paths: &[PathBuf]) -> io::Result<()> {
    // All of them first: one that has no URL then stops it with nothing moved.
    let urls = paths.iter().map(|at| Ok((at, url(at)?)));
    let mut urls = urls.collect::<io::Result<Vec<_>>>()?;
    urls.sort_by_key(|(at, _)| goes_along(at, paths));
    for (at, url) in &urls {
        if goes_along(at, paths) && !is_there(at) {
            continue;
        }
        move_one(at, url)?;
    }
    Ok(())
}

/// This spyc's turn among all that share its graveyard, until what this gives drops. The
/// system looks for a free name in the trash and then moves there, over what another
/// process put there meanwhile, and tells both that it worked. None where the disk has no
/// `flock`: an item goes all the same.
fn turn() -> Option<OwnedFd> {
    let graveyard = crate::state::state_root()?.join("graveyard");
    let graveyard = crate::state::private::dir_fd(&graveyard, true).ok()?;
    let lock = || flock(&graveyard, FlockOperation::LockExclusive);
    rustix::io::retry_on_intr(lock).ok()?;
    Some(graveyard)
}

/// Move `at`, whose URL is `url`. A folder's `..` changes with that, for which its owner
/// has to be let write in it.
fn move_one(at: &Path, url: &NSURL) -> io::Result<()> {
    let _turn = turn();
    let closed = closed(at);
    let set = |at: &Path, mode| fs::set_permissions(at, Permissions::from_mode(mode));
    if let Some(mode) = closed {
        set(at, mode | 0o200).map_err(|e| of(at, &e))?;
    }
    let mut arrived = None;
    let moved = NSFileManager::defaultManager()
        .trashItemAtURL_resultingItemURL_error(url, Some(&mut arrived));
    if let Some(mode) = closed {
        // The trash may have it under another name.
        let is_at = match &moved {
            Ok(()) => arrived.and_then(|url| url.to_file_path()),
            Err(_) => Some(at.to_path_buf()),
        };
        if let Some(is_at) = is_at {
            let _ = set(&is_at, mode);
        }
    }
    moved.map_err(|e| about(at, &e.localizedDescription().to_string()))
}

/// The file URL of `at`, if it leads back to `at` byte for byte. A link to a folder is
/// no folder here: with a `/` after it, the URL would be of what it leads to.
pub(super) fn url(at: &Path) -> io::Result<impl Deref<Target = NSURL> + use<>> {
    in_unicode(at)?;
    let is_folder = fs::symlink_metadata(at).is_ok_and(|there| there.is_dir());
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
