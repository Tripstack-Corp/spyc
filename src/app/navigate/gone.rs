//! A column whose folder has gone from disk is sent home (#60), whoever
//! removed it: spyc's own `remove_worktree`, a raw `git worktree remove`, an
//! `rm -rf`. Whether it has gone takes a look at the disk, and home may be
//! slow, so both are a worker's: a refresh only flags the project
//! ([`AppState::check_columns`](crate::app::state::AppState::check_columns)),
//! and the loop settles the flag here. The folder home is then opened like any
//! other, except that the keys typed at the rows of the one that has gone are
//! for neither, and are dropped.

use std::path::PathBuf;

use crate::app::App;
use crate::app::file_ops::FileOp;
use crate::app::state::folder::{After, Seek, Want};
use crate::app::state::{ProjectId, Side};

impl App {
    /// Look for the columns whose folder has gone, in each project flagged and
    /// not being looked at already.
    pub(in crate::app) fn settle_gone_columns(&mut self) {
        if self.state.folders.check.is_empty() {
            return;
        }
        for project in std::mem::take(&mut self.state.folders.check) {
            if !self.state.has_project(project) {
                continue;
            }
            // One look at a time: its folder may never answer.
            if self.runtime.gone_checks.contains(&project) {
                self.state.folders.check.push(project);
                continue;
            }
            self.in_project(project, |app| {
                let columns = app.state.columns_on_disk();
                if !columns.is_empty() {
                    app.runtime.gone_checks.push(project);
                    app.spawn_file_op(FileOp::FindGone { columns });
                }
            });
        }
    }

    /// Send home each column still in a folder found to have gone. PROJECT_HOME
    /// is where, or, with none that is a folder, the nearest one above that is,
    /// so that no column is left on a dead path.
    pub(in crate::app) fn send_home(&mut self, gone: Vec<(Side, PathBuf)>) {
        let project = self.state.active;
        self.runtime.gone_checks.retain(|p| *p != project);
        for (side, dir) in gone {
            let there = self
                .state
                .get_col(side)
                .is_some_and(|col| col.listing.dir == dir && col.opening.is_none());
            if there {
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
    }

    /// Whether a column of `project` may yet be sent home.
    pub(super) fn may_be_sent_home(&self, project: ProjectId) -> bool {
        self.state.folders.check.contains(&project)
            || self.runtime.gone_checks.contains(&project)
            || self
                .state
                .openings_in(project)
                .any(|o| matches!(o.want.after, After::SentHome))
    }
}
