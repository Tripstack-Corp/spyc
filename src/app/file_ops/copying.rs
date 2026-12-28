//! The copies among the file operations, and the renames that go a pair at a time.

use std::path::{Path, PathBuf};

use super::moved::{Moves, goes_into, place_of, those_gone};
use super::skips::Skips;
use super::{FileOp, FileOutcome, run_file_op};
use crate::app::archive::CopyIn;
use crate::fs::ops::{self, May};

/// Run `op`, a copy, unless it would write to one of `also` or to what it copies.
/// It replaces no file but those of `may`. What it skipped is in the outcome, and not yet
/// in its result.
pub(in crate::app) fn run_copy(op: FileOp, also: &[&Path], may: May) -> FileOutcome {
    match op {
        FileOp::Copy { paths, dest } => copy(&paths, dest, also, may),
        FileOp::RenameEach { pairs, is_move } => rename_each(&pairs, is_move, also, may),
        op => run_file_op(op),
    }
}

/// Copy `paths` to `dest`, up to the first that fails. One whose place is taken by
/// another of them, or by a file that `may` hasn't, is skipped.
pub(super) fn copy(paths: &[PathBuf], dest: PathBuf, also: &[&Path], may: May) -> FileOutcome {
    let sources: Vec<&Path> = paths.iter().map(PathBuf::as_path).collect();
    let pairs: Vec<_> = sources.iter().map(|src| (*src, dest.as_path())).collect();
    let mut copies = match ops::Copies::begin(&pairs, also, "copy") {
        Ok(copies) => copies.only(may),
        Err(e) => {
            return FileOutcome::Copied {
                count: paths.len(),
                dest,
                arrived: Vec::new(),
                skips: Skips::default(),
                result: Err(e.to_string()),
            };
        }
    };
    // Several go into a folder that is there, or nowhere.
    let at_once = if dest.is_dir() {
        1
    } else {
        sources.len().max(1)
    };
    let mut arrived = Vec::new();
    let mut failed = None;
    for some in sources.chunks(at_once) {
        let missed = copies.missed();
        if let Err(e) = ops::copy_selection_by(some, &dest, &mut copies) {
            failed = Some(e);
            break;
        }
        if copies.missed() == missed {
            arrived.extend(some.iter().map(|path| path.to_path_buf()));
        }
    }
    FileOutcome::Copied {
        count: paths.len(),
        dest,
        arrived,
        skips: Skips::of(&mut copies).refused(failed.as_ref()),
        result: with_what_was_left(failed, &mut copies),
    }
}

/// Move `paths` to `dest`, up to the first that fails. One whose place is taken by
/// another of them, or by a file that `may` hasn't, stays where it is.
pub(super) fn move_all(paths: &[PathBuf], dest: PathBuf, may: May) -> FileOutcome {
    let sources: Vec<&Path> = paths.iter().map(PathBuf::as_path).collect();
    let pairs: Vec<_> = sources.iter().map(|src| (*src, dest.as_path())).collect();
    let mut skips = Skips::default();
    let into = goes_into(&sources, &dest);
    let result = ops::Copies::begin(&pairs, &[], "move").and_then(|copies| {
        let mut copies = copies.only(may);
        let moved = ops::move_selection_by(&sources, &dest, &mut copies);
        skips = Skips::of(&mut copies);
        moved
    });
    FileOutcome::Moved {
        count: paths.len(),
        moved: those_gone(paths, &dest, into),
        dest,
        skips: skips.refused(result.as_ref().err()),
        result: result.map_err(|e| e.to_string()),
    }
}

/// What `failed`, if anything did, and an error too when `copies` left something out.
fn with_what_was_left(
    failed: Option<std::io::Error>,
    copies: &mut ops::Copies,
) -> Result<(), String> {
    match (failed, copies.whole()) {
        (None, Ok(())) => Ok(()),
        (Some(e), Ok(())) | (None, Err(e)) => Err(e.to_string()),
        (Some(e), Err(left)) => Err(format!("{e}; {left}")),
    }
}

/// Copy or move each of `pairs` to its own place, up to the first that fails. One whose
/// place is taken by another of them, or by a file that `may` hasn't, is skipped.
pub(super) fn rename_each(
    pairs: &[(PathBuf, PathBuf)],
    is_move: bool,
    also: &[&Path],
    may: May,
) -> FileOutcome {
    let count = pairs.len();
    let mut failed = None;
    let mut arrived = Vec::new();
    let mut moved = Moves::new();
    let each: Vec<(&Path, &Path)> = (pairs.iter())
        .map(|(src, dest)| (src.as_path(), dest.as_path()))
        .collect();
    let verb = if is_move { "move" } else { "copy" };
    let mut copies = match ops::Copies::begin(&each, also, verb) {
        Ok(copies) => copies.only(may),
        Err(e) => {
            return FileOutcome::RenamedEach {
                count,
                is_move,
                arrived,
                moved,
                skips: Skips::default(),
                result: Err(e.to_string()),
            };
        }
    };
    // Those that were there before take what goes to them. One that came since is an
    // earlier source, under a name that is one with this one's.
    let folders: Vec<bool> = pairs.iter().map(|(_, dest)| dest.is_dir()).collect();
    for ((src, dest), was_folder) in pairs.iter().zip(folders) {
        // `dispatch_selection` with a single source + non-existent dest
        // renames; with an existing dir it moves into it — either is a
        // sensible outcome for a per-file target.
        let one = [src.as_path()];
        let missed = copies.missed();
        let into = is_move && was_folder && goes_into(&one, dest);
        let taken = if was_folder {
            Ok(false)
        } else {
            copies.is_taken(src, dest)
        };
        let r = taken.and_then(|taken| match (taken, is_move) {
            (true, _) => Ok(()),
            (false, true) => ops::move_selection_by(&one, dest, &mut copies),
            (false, false) => ops::copy_selection_by(&one, dest, &mut copies),
        });
        if let Err(e) = r {
            failed = Some(e);
            break;
        }
        if copies.missed() == missed {
            arrived.push(src.clone());
            if is_move {
                moved.push((src.clone(), place_of(src, dest, into)));
            }
        }
    }
    FileOutcome::RenamedEach {
        count,
        is_move,
        arrived,
        moved,
        skips: Skips::of(&mut copies).refused(failed.as_ref()),
        result: with_what_was_left(failed, &mut copies),
    }
}

/// Where `op` copies files to: into an archive, one place for all of them.
pub(super) fn copies_to(op: &FileOp) -> Option<&Path> {
    match op {
        FileOp::Copy { dest, .. } => Some(dest),
        FileOp::RenameEach {
            pairs,
            is_move: false,
        } => pairs.first().map(|(_, dest)| dest.as_path()),
        FileOp::Allowed(yes) => copies_to(&yes.op),
        _ => None,
    }
}

/// Each file `op` copies, and the path it copies it to.
pub(super) fn copied(op: &FileOp) -> Vec<(PathBuf, PathBuf)> {
    let to = |from: &PathBuf, dest: &PathBuf| {
        let name = from.file_name().filter(|_| dest.is_dir());
        let at = name.map_or_else(|| dest.clone(), |name| dest.join(name));
        (from.clone(), at)
    };
    match op {
        FileOp::Copy { paths, dest } => paths.iter().map(|from| to(from, dest)).collect(),
        FileOp::RenameEach { pairs, .. } => pairs.iter().map(|(from, at)| to(from, at)).collect(),
        FileOp::Allowed(yes) => copied(&yes.op),
        _ => Vec::new(),
    }
}

/// Run `op`, a copy into an archive.
pub(super) fn run_copy_in(op: &FileOp, copy_in: &CopyIn) -> FileOutcome {
    let files = copied(op);
    crate::pause::at_once_made("copy.begun");
    let mut arrived = Vec::new();
    let result = copy_in.copy(&files, &mut arrived);
    FileOutcome::Copied {
        count: files.len(),
        dest: copies_to(op).map_or_default(Path::to_path_buf),
        arrived,
        skips: Skips::default(),
        result,
    }
}
