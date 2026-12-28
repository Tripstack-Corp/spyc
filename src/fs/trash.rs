//! Moves files and folders to the system trash, and does nothing else with it: spyc
//! never lists, restores or empties one.
//!
//! What is handed over is in the trash after an `Ok`. After an error each item is in
//! the trash or where it was, whole in one of the two, and the error says why.
//!
//! macOS asks Finder, then `NSFileManager` ([`macos`]). Linux goes by the freedesktop
//! trash specification 1.0 ([`freedesktop`], with what needs no disk in [`rules`]).
//!
//! It takes the place of the `trash` crate 5.4.2, which has no maintainer any more, and
//! parts of it are that crate's: `trash/LICENSE-trash` is its notice.

#[cfg(any(not(target_os = "macos"), test))]
mod freedesktop;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(any(not(target_os = "macos"), test))]
mod rules;
#[cfg(all(target_os = "macos", test))]
pub mod stand_in;
#[cfg(test)]
mod tests;

use std::io;
use std::path::{Path, PathBuf};

/// Move each of `paths` to the trash, a link as a link. None at all is an error: who
/// asks then removes what it holds, and nothing would have arrived.
pub fn to_trash(paths: &[PathBuf]) -> io::Result<()> {
    if paths.is_empty() {
        return Err(io::Error::other("there is nothing to move there"));
    }
    let paths = paths.iter().map(|at| in_its_folder(at));
    put(&paths.collect::<io::Result<Vec<_>>>()?)
}

#[cfg(not(target_os = "macos"))]
fn put(paths: &[PathBuf]) -> io::Result<()> {
    freedesktop::put(paths, &home_trash()?)
}

#[cfg(all(target_os = "macos", not(test)))]
use macos::put;
#[cfg(all(target_os = "macos", test))]
use stand_in::put;

/// The user's own trash, by the freedesktop rules.
#[cfg(not(target_os = "macos"))]
pub fn home_trash() -> io::Result<PathBuf> {
    let set = |var| std::env::var_os(var);
    rules::home_trash(set("XDG_DATA_HOME"), set("HOME"))
        .ok_or_else(|| io::Error::other("no trash: neither HOME nor XDG_DATA_HOME is set"))
}

/// The path of `at` with the links in it followed, but not `at` itself.
fn in_its_folder(at: &Path) -> io::Result<PathBuf> {
    let split = at.parent().zip(at.file_name());
    let (folder, name) = split.ok_or_else(|| about(at, "it has no name"))?;
    let folder = if folder.as_os_str().is_empty() {
        Path::new(".")
    } else {
        folder
    };
    let folder = folder.canonicalize().map_err(|e| of(folder, &e))?;
    Ok(folder.join(name))
}

fn about(at: &Path, why: &str) -> io::Error {
    io::Error::other(format!("{}: {why}", at.display()))
}

/// `e`, of the same kind, with the path it is about.
fn of(at: &Path, e: &io::Error) -> io::Error {
    io::Error::new(e.kind(), format!("{}: {e}", at.display()))
}
