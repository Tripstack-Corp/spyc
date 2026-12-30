//! Opening column `b` off the loop (#60). `b` shows at once, empty, and its
//! folder opens like any other: keys typed for it wait, and `Esc` gives it up.
//! What `b` was opened over is kept until then, and put back if it never opens.

use std::path::{Path, PathBuf};
use std::sync::mpsc::Sender;

use super::answers::Asked;
use crate::app::App;
use crate::app::state::folder::{After, Opening, Seek, Want};
use crate::app::state::{Commander, Focus, Side, VSplit, VsplitMode};
use crate::app::vsplit::DEFAULT_VSPLIT_PCT;
use crate::mcp_cmd::McpResponse;
use crate::state::Picks;
use crate::state::sessions::{SavedColumn, SavedVsplit};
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
    /// The `b` of a session, which is still to be put back.
    restoring: Option<SavedB>,
}

/// A session's column `b`.
pub(in crate::app) struct SavedB {
    pub dir: PathBuf,
    pub column: Option<SavedColumn>,
    pub shape: VSplit,
}

impl BeforeB {
    /// The preview it covers.
    pub const fn preview_mut(&mut self) -> Option<&mut PagerView> {
        self.preview.as_mut()
    }

    /// Keep the split's file, which came as `b` opens over it, in the shape it
    /// `opens` with if there was no split. Another commander has the column else.
    pub fn keep_preview(&mut self, view: PagerView, opens: Option<VSplit>) {
        if self.commander.is_none() {
            self.preview = Some(view);
            self.shape = self.shape.or(opens);
        }
    }

    /// Where the `b` it covers is.
    pub fn folder(&self) -> Option<&Path> {
        self.commander.as_ref().map(|b| b.listing.dir.as_path())
    }

    /// What a save keeps of the split: this, until `b` has opened, since its
    /// folder may never answer.
    pub fn draft(&self) -> Option<DraftSplit> {
        if let Some(b) = &self.restoring {
            // Its picks are in it already, as they were saved.
            let split = SavedVsplit {
                right_cwd: Some(b.dir.clone()),
                right_column: b.column.clone(),
                ..draft_split(b.shape, None, None).0
            };
            return Some((split, None));
        }
        let (preview, b) = (self.preview.as_ref(), self.commander.as_ref());
        self.shape.map(|shape| draft_split(shape, preview, b))
    }
}

/// A split as a save keeps it, and the picks still to be sorted into its
/// column.
pub(in crate::app) type DraftSplit = (SavedVsplit, Option<Picks>);

/// A split's shape and its content: a second commander's folder (`b`, reopened
/// on a restore) or a previewed file. The two are mutually exclusive.
pub(in crate::app) fn draft_split(
    shape: VSplit,
    preview: Option<&PagerView>,
    b: Option<&Commander>,
) -> DraftSplit {
    let (right_column, picks) = b.and_then(Commander::draft).unzip();
    let split = SavedVsplit {
        width_pct: shape.width_pct,
        full_height: matches!(shape.mode, VsplitMode::FullHeight),
        focus_right: matches!(shape.focus, Side::Right),
        preview_path: preview.and_then(|p| p.source_path.clone()),
        right_cwd: b.map(|b| b.local_dir().to_path_buf()),
        right_column,
    };
    (split, picks)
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
    ///
    /// `cur()` is `b` from now, so that keys typed next are for it. As an agent
    /// opens it, a user in `a` stays there until it lands.
    pub(in crate::app) fn open_b(&mut self, open: OpenB) {
        let OpenB {
            mut want,
            mut shape,
            grab_keyboard,
            agents,
        } = open;
        want.agents = agents;
        if agents {
            shape.focus = self.state.focused_side();
        }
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
            restoring: None,
        });
    }

    /// `b` has opened, or is being closed. A preview an agent's `b` covers is
    /// set aside, not discarded: the user was reading it and never asked for
    /// the commander, so closing `b` puts it back. A `b` the user asked for
    /// owes them none. Whether there was one to open or close.
    pub(in crate::app) fn b_is_theirs(&mut self) -> bool {
        let view = self.view.project_mut();
        let Some(before) = view.before_b.take() else {
            return false;
        };
        if !before.agents {
            view.displaced_preview = None;
        } else if let (Some(shape), Some(preview)) = (before.shape, before.preview) {
            view.displaced_preview = Some((shape, preview));
        }
        true
    }

    /// `opening` ended with no `b` open: put back what was there. A user who
    /// has gone to `a` stays in it.
    pub(super) fn b_did_not_open(&mut self, opening: &Opening) {
        let Some(before) = self.view.project_mut().before_b.take() else {
            return;
        };
        let side = self.state.focused_side();
        let was_in_b = side == Side::Right && !self.state.pane_focused();
        // Nothing watched its folder meanwhile.
        self.state.folders.relist |= before.commander.is_some() && !self.state.in_background;
        self.state.swap_right(before.commander);
        if self.state.get_col(Side::Right).is_some() {
            self.state.col_mut(Side::Right).unwatched = true;
        }
        let project = self.state.active_project_mut();
        project.vsplit = before.shape.map(|mut shape| {
            if side == Side::Left {
                shape.focus = side;
            }
            shape
        });
        // Nothing was there before a session's `b`: the list is where they are.
        if was_in_b && before.restoring.is_none() {
            project.focus = before.focus;
        }
        self.view.project_mut().right_pager = before.preview;
        // A restored split's file may have failed to come meanwhile.
        self.drop_blank_split();
        self.view.needs_full_repaint = true;
        // The preview's file may have changed while nothing showed it.
        self.kick_preview_reload();
        self.reconcile_harpoon();
        // Another folder was asked for while a session's was slow to open.
        if let Some(mut saved) = before.restoring
            && !matches!(opening.want.after, After::Restored(_))
        {
            saved.shape.focus = side;
            let focus = self.state.active_project().focus;
            self.reopen_b(saved);
            self.state.active_project_mut().focus = focus;
        }
    }

    /// Open `b` at a worktree an agent has just made, `created` as it is said.
    /// The tree is there whatever comes of `b`. Whether `b` is opening: it
    /// isn't while the user opens a folder ([`Self::open_b_for`]).
    pub(in crate::app) fn open_made_worktree(&mut self, path: PathBuf, created: &str) -> bool {
        self.state.flash_info(created);
        if self
            .no_agents_folder_in(self.state.active_sides())
            .is_some()
        {
            self.state.flash_info(format!(
                "{created}; not opened in b, as you were opening a folder"
            ));
            return false;
        }
        let mut open = OpenB::new(path, format!("{created}; couldn't open it in b"));
        open.want.on_ok = Some(format!("{created} (opened in b)"));
        (open.grab_keyboard, open.agents) = (false, true);
        self.open_b(open);
        true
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
    /// once it has opened, so a follow-up `navigate_to`, search or pick lands
    /// there while `a` stays put. Refused while the user opens a folder in
    /// either column, since `b` would take them from it.
    pub(in crate::app) fn open_b_for(&mut self, path: &str, reply: Sender<McpResponse>) {
        if let Some(refused) = self.no_agents_folder_in(self.state.active_sides()) {
            let _ = reply.send(refused);
            return;
        }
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
    pub(in crate::app) fn reopen_b(&mut self, saved: SavedB) {
        let mut open = OpenB::new(saved.dir.clone(), "column b was not reopened");
        open.shape = saved.shape;
        open.want.seek = Seek::Saved;
        let column = saved.column.clone().unwrap_or_default();
        open.want.after = After::Restored(Box::new(column));
        self.open_b(open);
        if let Some(before) = self.view.project_mut().before_b.as_mut() {
            before.restoring = Some(saved);
        }
    }
}
