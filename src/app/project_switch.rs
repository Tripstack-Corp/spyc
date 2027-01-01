//! Switching the project the user sees and drives (#99,
//! `docs/archive/PROJECTS_PLAN.md` §5).

use super::App;
use super::navigate::Reread;
use super::state::ProjectId;
use super::state::folder::{Seek, Want};
use crate::ui::theme::Theme;

impl App {
    /// Make `id`, an open project, the one the user sees and drives, and bring
    /// it up to date, since neither the watcher nor the git poll looked at it
    /// while it was out of view:
    /// - every column is re-read on a worker and re-walked, and the split
    ///   preview reloaded;
    /// - the colours in force are its own, and the user's colours-off toggle
    ///   stays as it was;
    /// - a scrollback snapshot armed in the project left behind is abandoned,
    ///   as a tab switch abandons one.
    ///
    /// The project left behind carries on: its context file is written now if
    /// it is behind, since its agents read it while the loop writes only the
    /// active project's; its pager streams are its own (`ProjectRuntime`); and
    /// its tabs are drained and settled with every other project's.
    pub(super) fn switch_project(&mut self, id: ProjectId) {
        if id == self.state.active {
            return;
        }
        assert!(
            self.state.has_project(id),
            "switch_project is handed an open project"
        );
        self.state.last_project = Some(self.state.active);
        if std::mem::take(&mut self.view.project_mut().context_dirty) {
            self.write_context();
        }
        self.runtime.pane_scroll_settle = None;
        self.set_active(id);
        // What its rows say of the inventory and the archives, every project's,
        // may have changed; the read of its folders may be slow.
        for side in self.state.active_sides() {
            self.state.rebuild_rows_keeping_cursor_for(side);
        }
        self.open_unread_columns("open project");
        self.relist_columns();
        for side in self.state.active_sides() {
            self.state.col_mut(side).unwatched = true;
        }
        self.state.refresh_git_state();
        let mono = self.view.theme.mono;
        self.view.theme =
            Theme::default().with_overrides(&self.state.active_project().config.colors);
        self.view.theme.mono = mono;
        self.kick_preview_reload();
        self.view.project_mut().context_dirty = true;
        self.view.needs_full_repaint = true;
    }

    /// Read every column of the project in view again, on a worker, and have
    /// each walked for git at the next look.
    pub(super) fn relist_columns(&mut self) {
        for side in self.state.relist_columns() {
            self.reread(side, Reread::Always);
        }
    }

    /// Open the folder of each column of the project in view that has shown
    /// nothing yet: what is typed before it does is for that folder.
    pub(super) fn open_unread_columns(&mut self, err_prefix: &'static str) {
        for side in self.state.active_sides() {
            let col = self.state.col(side);
            if col.unread && col.opening.is_none() {
                let dir = col.listing.dir.clone();
                self.open_folder_in(side, Want::new(dir, Seek::Folder, err_prefix));
            }
        }
    }

    /// Open the folder spyc starts in. A disk that doesn't answer leaves its
    /// list empty, and the panes and every key but the list's at work.
    pub(super) fn open_at_launch(&mut self) {
        self.open_unread_columns("");
    }
}
