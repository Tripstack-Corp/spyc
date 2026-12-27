//! The copies among the file operations, and the renames that go a pair at a time.

use std::path::{Path, PathBuf};

use super::{FileOp, FileOutcome, run_file_op};
use crate::app::archive::CopyIn;
use crate::fs::ops;

/// Run `op`, a copy, unless it would write to one of `also` or to what it copies.
pub(in crate::app) fn run_copy(op: FileOp, also: &[&Path]) -> FileOutcome {
    match op {
        FileOp::Copy { paths, dest } => copy(&paths, dest, also),
        FileOp::RenameEach { pairs, is_move } => rename_each(&pairs, is_move, also),
        op => run_file_op(op),
    }
}

/// Copy `paths` to `dest`, up to the first that fails.
pub(super) fn copy(paths: &[PathBuf], dest: PathBuf, also: &[&Path]) -> FileOutcome {
    let sources: Vec<&Path> = paths.iter().map(PathBuf::as_path).collect();
    let pairs: Vec<_> = sources.iter().map(|src| (*src, dest.as_path())).collect();
    let mut copies = match ops::Copies::begin(&pairs, also, "copy") {
        Ok(copies) => copies,
        Err(e) => {
            return FileOutcome::Copied {
                count: paths.len(),
                dest,
                arrived: Vec::new(),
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
    let mut result = Ok(());
    for some in sources.chunks(at_once) {
        let left_out = copies.left_out();
        if let Err(e) = ops::copy_selection_by(some, &dest, &mut copies) {
            result = Err(e.to_string());
            break;
        }
        if copies.left_out() == left_out {
            arrived.extend(some.iter().map(|path| path.to_path_buf()));
        }
    }
    FileOutcome::Copied {
        count: paths.len(),
        dest,
        arrived,
        result: with_what_was_left(result, &mut copies),
    }
}

/// `result`, an error too when `copies` left something out.
fn with_what_was_left(result: Result<(), String>, copies: &mut ops::Copies) -> Result<(), String> {
    match (result, copies.whole()) {
        (result, Ok(())) => result,
        (Ok(()), Err(left)) => Err(left.to_string()),
        (Err(e), Err(left)) => Err(format!("{e}; {left}")),
    }
}

/// Copy or move each of `pairs` to its own place, up to the first that fails.
pub(super) fn rename_each(
    pairs: &[(PathBuf, PathBuf)],
    is_move: bool,
    also: &[&Path],
) -> FileOutcome {
    let count = pairs.len();
    let mut result = Ok(());
    let mut arrived = Vec::new();
    let each: Vec<(&Path, &Path)> = (pairs.iter())
        .map(|(src, dest)| (src.as_path(), dest.as_path()))
        .collect();
    let verb = if is_move { "move" } else { "copy" };
    let mut copies = match ops::Copies::begin(&each, also, verb) {
        Ok(copies) => copies,
        Err(e) => {
            return FileOutcome::RenamedEach {
                count,
                is_move,
                arrived,
                result: Err(e.to_string()),
            };
        }
    };
    for (src, dest) in pairs {
        // `dispatch_selection` with a single source + non-existent dest
        // renames; with an existing dir it moves into it — either is a
        // sensible outcome for a per-file target.
        let one = [src.as_path()];
        let left_out = copies.left_out();
        let r = if is_move {
            ops::move_selection_by(&one, dest, &mut copies)
        } else {
            ops::copy_selection_by(&one, dest, &mut copies)
        };
        if let Err(e) = r {
            result = Err(e.to_string());
            break;
        }
        if copies.left_out() == left_out {
            arrived.push(src.clone());
        }
    }
    FileOutcome::RenamedEach {
        count,
        is_move,
        arrived,
        result: with_what_was_left(result, &mut copies),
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
        result,
    }
}
