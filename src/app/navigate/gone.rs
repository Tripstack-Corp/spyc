//! A column whose folder has gone from disk is sent home (#60), whoever
//! removed it: spyc's own `remove_worktree`, a raw `git worktree remove`, an
//! `rm -rf`. Whether it has gone takes a look at the disk, and home may be
//! slow, so both are a worker's: a refresh only flags the columns
//! ([`AppState::check_columns`](crate::app::state::AppState::check_columns)),
//! and the loop settles the flag here. The folder home is then opened like any
//! other, except that the keys typed at the rows of the one that has gone are
//! for neither, and are dropped. A folder that is there but was never read is
//! read by the same worker, so that a disk which never answers has one waiting.

use std::path::Path;

use crate::app::App;
use crate::app::file_ops::{FileOp, Look};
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
                let unread = app.state.col(side).unread;
                app.spawn_file_op(FileOp::FindGone { side, dir, unread });
            });
        }
    }

    /// A look at `dir`, the folder `side` showed, has landed. If it has gone and
    /// the column is still in it, send the column home: to PROJECT_HOME, or,
    /// with none that is a folder, to the nearest one above that is, so that no
    /// column is left on a dead path. `listing` is what a column that never
    /// showed its folder lacks: its opening failed or was given up.
    pub(in crate::app) fn land_look(&mut self, look: Look) {
        let Look {
            side,
            dir,
            gone,
            listing,
        } = look;
        let looks = &mut self.runtime.project_mut().gone_looks;
        looks.retain(|(of, at)| (*of, at) != (side, &dir));
        let there = self
            .state
            .get_col(side)
            .is_some_and(|col| col.listing.dir == dir && !col.is_leaving());
        if !there {
            return;
        }
        if gone {
            let home = self.state.active_project().home.clone();
            self.open_folder_in(
                side,
                Want {
                    after: After::SentHome,
                    ..Want::new(dir, Seek::Home(home), "directory not found")
                },
            );
        } else if let Some((listing, repo)) = listing
            && self.state.col(side).unread
        {
            let to_show = self.state.col_mut(side).to_show.take();
            self.state.col_mut(side).git_cache.pending_worktree_rewalk = true;
            self.state.install_relisted(side, listing);
            if let Some(saved) = to_show {
                self.state.restore_column(side, &saved);
            }
            self.state.enter_read_repo(side, repo);
            self.reconcile_harpoon();
            self.view.project_mut().context_dirty = true;
        }
    }

    /// Whether a column of the active project that is in `tree` may yet be sent
    /// home.
    pub(super) fn may_be_sent_home(&self, tree: &Path) -> bool {
        let project = self.state.active;
        self.state.active_sides().any(|side| {
            let col = self.state.col(side);
            let opening = col.opening.as_ref();
            let look = (side, col.listing.dir.clone());
            look.1.starts_with(tree)
                && (self.state.folders.check.contains(&(project, side))
                    || self.runtime.project().gone_looks.contains(&look)
                    || opening.is_some_and(|o| matches!(o.want.after, After::SentHome)))
        })
    }
}
