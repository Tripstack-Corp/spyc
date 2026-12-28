//! What a copy or a move is refused for, being where that one was to go. The system's
//! `Directory not empty` names no path, and reads as a fault of spyc's.

use super::{brief, in_brief};
use std::error::Error;
use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// The error of one that is refused so. As text it has the whole path; who knows the
/// user's list says it with [`Self::shown_as`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InTheWay {
    /// The place that is taken.
    pub at: PathBuf,
    verb: &'static str,
    /// It with the whole path.
    said: String,
    /// More of what is there, where that is why.
    kind: &'static str,
}

impl InTheWay {
    /// What is at `dst`, where `src` was to go. `None` when nothing is.
    pub(super) fn of(src: &Path, dst: &Path, verb: &'static str) -> Option<Self> {
        let there = fs::symlink_metadata(dst).ok()?;
        let folder = fs::symlink_metadata(src).is_ok_and(|src| src.is_dir());
        let kind = match (folder, there.is_dir()) {
            _ if there.is_symlink() => ", a link",
            (true, true) => ", not empty",
            (true, false) => ", not a folder",
            (false, true) => ", a folder",
            (false, false) => "",
        };
        let name = in_brief(src.file_name().unwrap_or_default());
        let at = brief(dst);
        Some(Self {
            at: dst.to_path_buf(),
            verb,
            said: format!("cannot {verb} '{name}': '{at}' is there already{kind}"),
            kind,
        })
    }

    /// What is at `dst`, where `count` files were to go: no folder.
    pub(super) fn of_several(count: usize, dst: &Path, verb: &'static str) -> Self {
        Self {
            at: dst.to_path_buf(),
            verb,
            said: several_to(count, dst, verb),
            kind: ", not a folder",
        }
    }

    /// The one that `e` is, if it is one.
    pub fn in_error(e: &io::Error) -> Option<&Self> {
        e.get_ref()?.downcast_ref()
    }

    /// The same, the place as `at` and, for one the list leaves out, `hidden`, which is
    /// how to see it. That comes before what a narrow screen cuts.
    pub fn shown_as(&self, at: &str, hidden: Option<&str>) -> String {
        let did = if self.verb == "move" {
            "moved"
        } else {
            "copied"
        };
        let hidden = hidden.map_or_else(|| " already".to_owned(), |how| format!(", {how}"));
        format!("not {did}: '{at}' is there{hidden}{}", self.kind)
    }
}

/// Why `count` files can't go to `dst`, which is no folder, or isn't there.
pub(super) fn several_to(count: usize, dst: &Path, verb: &str) -> String {
    let at = brief(dst);
    format!("cannot {verb} {count} files to '{at}': it isn't a folder")
}

impl fmt::Display for InTheWay {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.said)
    }
}

impl Error for InTheWay {}

/// `e`, of bringing `src` to `dst`, or what is in the way there if that is why.
pub(super) fn or_what_is(e: io::Error, src: &Path, dst: &Path, verb: &'static str) -> io::Error {
    let taken = matches!(
        e.kind(),
        io::ErrorKind::AlreadyExists
            | io::ErrorKind::DirectoryNotEmpty
            | io::ErrorKind::IsADirectory
            | io::ErrorKind::NotADirectory
    );
    if !taken || e.get_ref().is_some() {
        return e;
    }
    let kind = e.kind();
    InTheWay::of(src, dst, verb).map_or(e, |it| io::Error::new(kind, it))
}
