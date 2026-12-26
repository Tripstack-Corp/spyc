//! The picks a copy or a move works on. They go as it starts, so that what the
//! user picks meanwhile is for what they do next, and come back if it fails.

use std::path::PathBuf;

use super::{AppState, ProjectId, Side};

#[derive(Debug, Clone)]
pub struct WorkedOn {
    project: ProjectId,
    side: Side,
    /// The folder the column was in.
    dir: PathBuf,
    /// What it works on, and once `unpicked` those of it that were picked.
    paths: Vec<PathBuf>,
    unpicked: bool,
}

impl WorkedOn {
    /// Leave out what isn't there any more: a move that failed half-way had
    /// moved it. A path inside an archive is another error, and stays.
    pub fn still_there(mut self) -> Self {
        self.paths.retain(|path| {
            !std::fs::symlink_metadata(path)
                .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
        });
        self
    }

    pub const fn side(&self) -> Side {
        self.side
    }
}

impl AppState {
    /// The copy or move asked for next is of `paths`, in the column asked in.
    pub(in crate::app) fn will_work_on(&mut self, paths: Vec<PathBuf>) {
        self.folders.worked_on = Some(WorkedOn {
            project: self.active,
            side: self.asked_side(),
            dir: self.asked_dir().to_path_buf(),
            paths,
            unpicked: false,
        });
    }

    /// End the picks the copy or move that starts works on: what to give
    /// [`Self::pick_again`] if it fails.
    pub(in crate::app) fn unpick_worked_on(&mut self) -> Option<WorkedOn> {
        let mut on = self.folders.worked_on.take()?;
        if on.unpicked {
            return Some(on);
        }
        if on.project != self.active {
            return None;
        }
        let picks = &self.get_col(on.side)?.picks;
        on.paths.retain(|path| picks.contains(path));
        on.unpicked = true;
        self.unpick(on.side, &on.paths);
        (!on.paths.is_empty()).then_some(on)
    }

    /// Pick again what a copy or move that failed worked on. Not once the user
    /// has picked others, which are for what they do next, or left the folder.
    /// Whether it did.
    pub(in crate::app) fn pick_again(&mut self, on: &WorkedOn) -> bool {
        if !on.unpicked || on.project != self.active || self.get_col(on.side).is_none() {
            return false;
        }
        let col = self.col_mut(on.side);
        if !col.picks.is_empty() || col.listing.dir != on.dir {
            return false;
        }
        for path in &on.paths {
            col.picks.insert(path);
        }
        col.list_generation = col.list_generation.wrapping_add(1);
        true
    }
}
