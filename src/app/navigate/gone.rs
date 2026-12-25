//! A column whose folder has gone from disk is sent home (#60), whoever
//! removed it: spyc's own `remove_worktree`, a raw `git worktree remove`, an
//! `rm -rf`. Whether it has gone takes a look at the disk, and home may be
//! slow, so both are a worker's: a refresh only flags the columns
//! ([`AppState::check_columns`](crate::app::state::AppState::check_columns)),
//! and the loop settles the flag here. The folder home is then opened like any
//! other, except that the keys typed at the rows of the one that has gone are
//! for neither, and are dropped.

use std::path::{Path, PathBuf};

use crate::app::App;
use crate::app::file_ops::FileOp;
use crate::app::state::Side;
use crate::app::state::folder::{After, Seek, Want};

impl App {
    /// Look for each column flagged, and not being looked for already. Each is
    /// a look of its own: one that never answers holds up no other.
    pub(in crate::app) fn settle_gone_columns(&mut self) {
        for (project, side) in std::mem::take(&mut self.state.folders.check) {
            if !self.state.has_project(project) {
                continue;
            }
            self.in_project(project, |app| {
                let Some(dir) = app.state.dir_on_disk(side) else {
                    return;
                };
                let look = (side, dir.clone());
                let looks = &mut app.runtime.project_mut().gone_looks;
                if looks.contains(&look) {
                    app.state.folders.check.push((project, side));
                    return;
                }
                looks.push(look);
                app.spawn_file_op(FileOp::FindGone { side, dir });
            });
        }
    }

    /// Send `side` home if its folder, `dir`, was found to have gone and it is
    /// still in it. PROJECT_HOME is where, or, with none that is a folder, the
    /// nearest one above that is, so that no column is left on a dead path.
    pub(in crate::app) fn send_home(&mut self, side: Side, dir: PathBuf, gone: bool) {
        let looks = &mut self.runtime.project_mut().gone_looks;
        looks.retain(|(of, at)| (*of, at) != (side, &dir));
        let there = self
            .state
            .get_col(side)
            .is_some_and(|col| col.listing.dir == dir && col.opening.is_none());
        if gone && there {
            let home = self.state.active_project().home.clone();
            self.open_folder_in(
                side,
                Want {
                    after: After::SentHome,
                    ..Want::new(dir, Seek::Home(home), "directory not found")
                },
            );
        }
    }

    /// Whether a column of the active project that is in `tree` may yet be sent
    /// home.
    pub(super) fn may_be_sent_home(&self, tree: &Path) -> bool {
        let project = self.state.active;
        self.state.active_sides().any(|side| {
            let col = self.state.col(side);
            let opening = col.opening.as_ref();
            let looks = &self.runtime.project().gone_looks;
            col.listing.dir.starts_with(tree)
                && (self.state.folders.check.contains(&(project, side))
                    || looks.iter().any(|(of, _)| *of == side)
                    || opening.is_some_and(|o| matches!(o.want.after, After::SentHome)))
        })
    }
}
