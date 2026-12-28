//! The picks of files that were moved.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use super::{AppState, Side};

impl AppState {
    /// Have each pick of what was `moved`, from the one path to the other, follow it where
    /// the column shows it by its new name, and end where it doesn't. The columns whose
    /// picks it changed. Their folders may not have been read since: what each lists is
    /// moved with the picks.
    pub(in crate::app) fn picks_follow(&mut self, moved: &[(PathBuf, PathBuf)]) -> Vec<Side> {
        let to: HashMap<&Path, &Path> = (moved.iter())
            .map(|(from, to)| (from.as_path(), to.as_path()))
            .collect();
        let mut changed = Vec::new();
        for side in self.active_sides() {
            let col = self.col_mut(side);
            let picked: Vec<_> = (moved.iter())
                .filter(|(from, _)| col.picks.contains(from))
                .collect();
            if picked.is_empty() {
                continue;
            }
            for (from, _) in &picked {
                col.picks.remove(from);
            }
            // Before the rows are made: `=!` shows what is picked.
            for (_, to) in &picked {
                col.picks.insert(to);
            }
            col.listing.move_entries(&to);
            col.listing.sort(col.sort_order, col.sort_reversed);
            let rows = self.build_dir_rows(side);
            let shown: HashSet<&Path> = (rows.iter().filter(|row| !row.deleted))
                .map(|row| row.path.as_path())
                .collect();
            for (_, to) in &picked {
                if !shown.contains(to.as_path()) {
                    self.col_mut(side).picks.remove(to);
                }
            }
            self.rebuild_rows_keeping_cursor_for(side);
            changed.push(side);
        }
        changed
    }
}
