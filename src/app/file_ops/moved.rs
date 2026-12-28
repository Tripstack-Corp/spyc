//! What a move moved, and the picks of it. A column that isn't the one asked in may have
//! picked the same files, and so may another project's. A pick by the old name is of
//! nothing the column shows, and where only the case of the name changed it still leads
//! to the file.

use std::path::{Path, PathBuf};

use super::super::App;
use super::super::state::Project;
use super::FileOutcome;
use crate::fs::ops;

/// Each file that was moved: where it was, and where it is.
pub type Moves = Vec<(PathBuf, PathBuf)>;

/// Whether what goes to `dest` goes into it, asked before the move. `sources` of one new
/// form of its own name does not.
pub(super) fn goes_into(sources: &[&Path], dest: &Path) -> bool {
    let renames = matches!(sources, [src] if ops::is_new_form(src, dest));
    dest.is_dir() && !renames
}

/// Where `src` is once it was moved to `dest`, by its folder's own path, as a column has
/// it: what the user typed may go through `..` or a link.
pub(super) fn place_of(src: &Path, dest: &Path, into: bool) -> PathBuf {
    let at = match src.file_name() {
        Some(name) if into => dest.join(name),
        _ => dest.to_path_buf(),
    };
    let folder = at.parent().and_then(|at| std::fs::canonicalize(at).ok());
    match folder.zip(at.file_name()) {
        Some((folder, name)) => folder.join(name),
        None => at,
    }
}

/// Those of `paths` that a move to `dest` took from where they were, whole.
pub(super) fn those_gone(paths: &[PathBuf], dest: &Path, into: bool) -> Moves {
    let gone = |src: &PathBuf| {
        let at = place_of(src, dest, into);
        let gone =
            std::fs::symlink_metadata(src).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound);
        (gone || ops::is_new_form(&at, src)).then(|| (src.clone(), at))
    };
    paths.iter().filter_map(gone).collect()
}

impl FileOutcome {
    /// Take what it moved, if it is a move, whether or not all of it went well.
    pub(super) fn take_moved(&mut self) -> Moves {
        match self {
            Self::Moved { moved, .. } | Self::RenamedEach { moved, .. } => std::mem::take(moved),
            Self::OfPicks { failed, .. } => failed.take_moved(),
            _ => Moves::new(),
        }
    }
}

impl App {
    /// Have the picks of what was `moved` follow it, in each column of each open project
    /// ([`super::super::state::AppState::picks_follow`]).
    pub(super) fn picks_follow(&mut self, moved: &[(PathBuf, PathBuf)]) {
        if moved.is_empty() {
            return;
        }
        let picked = |project: &&Project| {
            let mut columns = std::iter::once(&project.left).chain(project.right.as_ref());
            columns.any(|col| moved.iter().any(|(from, _)| col.picks.contains(from)))
        };
        let projects = self.state.open_projects().filter(picked);
        let ids: Vec<_> = projects.map(|project| project.id).collect();
        for id in ids {
            self.in_project(id, |app| {
                for side in app.state.picks_follow(moved) {
                    app.end_chord_of(side);
                }
            });
        }
    }
}
