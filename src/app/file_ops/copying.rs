//! The copies among the file operations, and the renames that go a pair at a time.

use std::path::{Path, PathBuf};

use super::{FileOp, FileOutcome};
use crate::app::archive::CopyIn;
use crate::fs::ops;

/// Copy `paths` to `dest`.
pub(super) fn copy(paths: &[PathBuf], dest: PathBuf) -> FileOutcome {
    let sources: Vec<&Path> = paths.iter().map(PathBuf::as_path).collect();
    FileOutcome::Copied {
        count: paths.len(),
        result: ops::copy_selection_to(&sources, &dest).map_err(|e| e.to_string()),
        dest,
    }
}

/// Copy or move each of `pairs` to its own place, up to the first that fails.
pub(super) fn rename_each(pairs: &[(PathBuf, PathBuf)], is_move: bool) -> FileOutcome {
    let mut result = Ok(());
    let mut apart = ops::Apart::default();
    let sources: Vec<&Path> = pairs.iter().map(|(src, _)| src.as_path()).collect();
    apart.spare(&sources);
    for (src, dest) in pairs {
        // `dispatch_selection` with a single source + non-existent dest
        // renames; with an existing dir it moves into it — either is a
        // sensible outcome for a per-file target.
        let one = [src.as_path()];
        let r = if is_move {
            ops::move_selection_by(&one, dest, &mut apart)
        } else {
            ops::copy_selection_by(&one, dest, &mut apart)
        };
        if let Err(e) = r {
            result = Err(format!("{}: {e}", src.display()));
            break;
        }
    }
    FileOutcome::RenamedEach {
        count: pairs.len(),
        is_move,
        result,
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
    FileOutcome::Copied {
        count: files.len(),
        dest: copies_to(op).map_or_default(Path::to_path_buf),
        result: copy_in.copy(&files),
    }
}
