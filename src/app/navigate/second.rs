//! Opening column `b` off the loop (#60). `b` shows at once, empty, and its
//! folder opens like any other: keys typed for it wait, and `Esc` gives it up.
//! What `b` was opened over is kept until then, and put back if it never opens.

use std::path::PathBuf;
use std::sync::mpsc::Sender;

use super::answers::Asked;
use crate::app::App;
use crate::app::state::folder::{After, Seek, Want};
use crate::app::state::{Commander, Focus, Side, VSplit, VsplitMode};
use crate::app::vsplit::DEFAULT_VSPLIT_PCT;
use crate::mcp_cmd::McpResponse;
use crate::state::sessions::SavedColumn;
use crate::ui::pager::PagerView;

/// Said once a `b` the user asked for is open.
pub(in crate::app) const USERS_B: &str = "second commander (^s x to close)";

/// What the right column held before the `b` that is opening.
pub(in crate::app) struct BeforeB {
    commander: Option<Commander>,
    preview: Option<PagerView>,
    shape: Option<VSplit>,
    focus: Focus,
    /// An agent opened `b`, so the user is owed the preview when it closes.
    agents: bool,
}

/// How column `b` is to be opened.
pub(in crate::app) struct OpenB {
    pub want: Want,
    pub shape: VSplit,
    /// Take the keyboard from the pane. An agent's open doesn't, since the
    /// user is typing to it there.
    pub grab_keyboard: bool,
    pub agents: bool,
}

impl OpenB {
    /// `b` in `dir`, with the keyboard: `^s n`. Opens **top-only** whatever
    /// `[layout] vsplit_mode` says: full-height would clamp the bottom pane to
    /// the left column, rarely what two browsers sharing one pane want (`^s f`
    /// flips it).
    pub fn new(dir: PathBuf, err_prefix: impl Into<std::borrow::Cow<'static, str>>) -> Self {
        Self {
            want: Want::new(dir, Seek::Folder, err_prefix),
            shape: VSplit {
                width_pct: DEFAULT_VSPLIT_PCT,
                mode: VsplitMode::TopOnly,
                focus: Side::Right,
            },
            grab_keyboard: true,
            agents: false,
        }
    }
}

impl App {
    /// Open column `b`, or point the one that is open elsewhere.
    pub(in crate::app) fn open_b(&mut self, open: OpenB) {
        let OpenB {
            want,
            shape,
            grab_keyboard,
            agents,
        } = open;
        self.keep_what_b_covers(agents);
        let config = &self.state.active_project().config;
        let unread = Commander::unread_at(&want.path, config);
        self.state.open_second(unread);
        let project = self.state.active_project_mut();
        project.vsplit = Some(shape);
        if grab_keyboard {
            project.focus = Focus::FileList;
        }
        self.view.needs_full_repaint = true;
        self.open_folder_in(Side::Right, want);
    }

    /// Set aside what the right column holds. A `b` still opening is no more
    /// than its folder's name, so what it covers stays what is kept.
    fn keep_what_b_covers(&mut self, agents: bool) {
        if let Some(before) = self.view.project_mut().before_b.as_mut() {
            before.agents &= agents;
            self.state.drop_opening(Side::Right);
            return;
        }
        if self.state.get_col(Side::Right).is_some() {
            self.state.drop_opening(Side::Right);
        }
        let project = self.state.active_project_mut();
        let (shape, focus) = (project.vsplit, project.focus);
        let commander = self.state.swap_right(None);
        let preview = self.view.project_mut().right_pager.take();
        self.view.project_mut().before_b = Some(BeforeB {
            commander,
            preview,
            shape,
            focus,
            agents,
        });
    }

    /// `b` has opened, or is being closed. A preview an agent's `b` covers is
    /// set aside, not discarded: the user was reading it and never asked for
    /// the commander, so closing `b` puts it back. A `b` the user asked for
    /// owes them none.
    pub(in crate::app) fn b_is_theirs(&mut self) {
        let view = self.view.project_mut();
        let Some(before) = view.before_b.take() else {
            return;
        };
        if !before.agents {
            view.displaced_preview = None;
        } else if let (Some(shape), Some(preview)) = (before.shape, before.preview) {
            view.displaced_preview = Some((shape, preview));
        }
    }

    /// `b` never opened: put back what was there.
    pub(super) fn b_did_not_open(&mut self) {
        let Some(before) = self.view.project_mut().before_b.take() else {
            return;
        };
        let was_in_b = self.state.focused_side() == Side::Right && !self.state.pane_focused();
        self.state.swap_right(before.commander);
        let project = self.state.active_project_mut();

        project.vsplit = before.shape;
        if was_in_b {
            project.focus = before.focus;
        }
        self.view.project_mut().right_pager = before.preview;
        self.view.needs_full_repaint = true;
        // The preview's file may have changed while nothing showed it.
        self.kick_preview_reload();
        self.reconcile_harpoon();
    }

    /// What is said once an agent's `b` is open. The preview it covers, if
    /// any, comes back when it closes.
    pub(in crate::app) fn agents_b_flash(&self) -> &'static str {
        let view = self.view.project();
        let covers = |before: &BeforeB| before.agents && before.preview.is_some();
        if view.displaced_preview.is_some()
            || view.right_pager.is_some()
            || view.before_b.as_ref().is_some_and(covers)
        {
            "second commander (^s x closes it, restoring your preview)"
        } else {
            USERS_B
        }
    }

    /// `open_worktree`: open column `b` at `path` for an agent. `cur()` is `b`
    /// from now, so a follow-up `navigate_to`, search or pick lands there while
    /// `a` stays put.
    pub(in crate::app) fn open_b_for(&mut self, path: &str, reply: Sender<McpResponse>) {
        let target = match self.resolve_worktree_arg(path) {
            Ok(target) => target,
            Err(message) => {
                let _ = reply.send(McpResponse::Error { message });
                return;
            }
        };
        let err_prefix = format!("[mcp] open {}", target.display());
        let mut open = OpenB::new(target.clone(), err_prefix);
        open.want.on_ok = Some(self.agents_b_flash().into());
        (open.grab_keyboard, open.agents) = (false, true);
        self.open_b(open);
        self.answer_once_open(Asked::ColumnB(target), reply);
    }

    /// Reopen a session's column `b`, in the shape it had. A folder that has
    /// gone leaves no split.
    pub(in crate::app) fn reopen_b(
        &mut self,
        dir: PathBuf,
        saved: Option<SavedColumn>,
        shape: VSplit,
    ) {
        let mut open = OpenB::new(dir, "column b was not reopened");
        open.shape = shape;
        open.want.seek = Seek::Saved;
        open.want.after = After::Restored(Box::new(saved.unwrap_or_default()));
        self.open_b(open);
    }
}
