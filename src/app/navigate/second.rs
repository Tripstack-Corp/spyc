//! Opening column `b` off the loop (#60). `b` shows at once, empty, and its
//! folder opens like any other: keys typed for it wait, and `Esc` gives it up.
//! What `b` was opened over is kept until then, and put back if it never opens.
//! A `b` the user closes is kept too, for `^s r`.

use std::path::{Path, PathBuf};
use std::sync::mpsc::Sender;

use super::answers::Asked;
use crate::app::App;
use crate::app::state::folder::{After, Opening, Seek, Want};
use crate::app::state::restore::ClosedColumn;
use crate::app::state::{Commander, Focus, Side, VSplit, VsplitMode};
use crate::app::vsplit::{ClosedRight, DEFAULT_VSPLIT_PCT};
use crate::fs::listing::SortMode;
use crate::mcp_cmd::McpResponse;
use crate::remote::far_path;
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
    /// The list that `^s r` opens, until it has.
    reopening: Option<ClosedList>,
}

/// A session's column `b`.
pub(in crate::app) struct SavedB {
    pub dir: PathBuf,
    pub column: Option<SavedColumn>,
    pub shape: VSplit,
}

/// A second list the user closed, for `^s r`.
#[derive(Clone)]
pub(in crate::app) struct ClosedList {
    pub shape: VSplit,
    /// Where it was, which may be on another host.
    dir: PathBuf,
    /// For one that was, the last folder here ([`Commander::local_dir`]).
    last_local: Option<PathBuf>,
    /// Its cursor, picks and filter.
    was: ClosedColumn,
    /// Whether each mask is on. What it hides is the configuration's.
    masks: [bool; 2],
    sort: (SortMode, bool),
}

impl ClosedList {
    fn of(b: &Commander, shape: VSplit) -> Self {
        let mut column = SavedColumn::default();
        if let Some((saved, picks)) = b.shows() {
            column = saved;
            column.picks = picks.sorted();
        }
        // The file isn't listed yet under a filter that waits for git.
        let restored = b.restored_cursor.as_ref();
        let restored = restored.map(|restored| PathBuf::from(&restored.name));
        column.cursor = column.cursor.or(restored);
        let dir = b.listing.dir.clone();
        let cursor = column.cursor.as_ref().map(|name| dir.join(name));
        let files = b.listing.entries.iter();
        let files = files
            .filter(|entry| b.picks.contains(&entry.path) || cursor.as_ref() == Some(&entry.path));
        let files = Some(files.cloned().collect());
        Self {
            shape,
            dir,
            last_local: b.last_local.clone(),
            was: ClosedColumn { column, files },
            masks: [b.masks.mask1.enabled, b.masks.mask2.enabled],
            sort: (b.sort_order, b.sort_reversed),
        }
    }
}

/// Who opened the `b` there is.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(in crate::app) enum WhoseB {
    #[default]
    Users,
    Agents,
    /// An agent, in the place of the user's own list, which is the one closed
    /// last until `b` closes.
    AgentsOverUsers,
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
            // Another folder takes its place, so it is still closed.
            let list = before.reopening.take();
            self.put_back_closed(list);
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
            reopening: None,
        });
    }

    /// The next `^s r` is to open `list`.
    fn put_back_closed(&mut self, list: Option<ClosedList>) {
        if let Some(list) = list {
            self.view.project_mut().closed_right = Some(ClosedRight::List(Box::new(list)));
        }
    }

    /// `b` has opened, or is being closed. A preview an agent's `b` covers is
    /// set aside, not discarded: the user was reading it and never asked for
    /// the commander, so closing `b` puts it back. One that a `b` the user asked
    /// for covers is closed, for `^s r`, and so is a list of the user's that an
    /// agent's `b` takes the place of. Whether there was one to open or close.
    pub(in crate::app) fn b_is_theirs(&mut self) -> bool {
        let view = self.view.project_mut();
        let Some(before) = view.before_b.take() else {
            return false;
        };
        let covered = before.shape.zip(before.preview);
        if before.agents {
            if covered.is_some() {
                view.displaced_preview = covered;
            }
            let list = before.shape.zip(before.commander);
            let whose = std::mem::replace(&mut view.whose_b, WhoseB::Agents);
            match (list, whose) {
                (Some((shape, list)), WhoseB::Users) => {
                    let shape = self.shape_to_keep(shape);
                    self.put_back_closed(Some(ClosedList::of(&list, shape)));
                    self.view.project_mut().whose_b = WhoseB::AgentsOverUsers;
                }
                (Some(_), whose) => view.whose_b = whose,
                (None, _) => {}
            }
            return true;
        }
        view.whose_b = WhoseB::Users;
        // An agent's `b` may have covered it first.
        let displaced = view.displaced_preview.take();
        if let Some((shape, preview)) = covered.or(displaced) {
            self.keep_closed_preview(shape, preview);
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
        self.put_back_closed(before.reopening);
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
        let has_b = self.state.has_col(Side::Right);
        let before = view.before_b.as_ref();
        let has_list = before.map_or(has_b, |before| before.commander.is_some());
        if has_list && view.whose_b != WhoseB::Agents {
            "second commander (^s x closes it, then ^s r opens your list)"
        } else if view.displaced_preview.is_some()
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

    /// The list `^s x` is about to close, for `^s r`. A `b` that hasn't opened
    /// has shown nothing: it is the list being put back, else the one it covers.
    pub(in crate::app) fn list_to_keep(&mut self) -> Option<ClosedList> {
        self.put_covered_list_back();
        let shape = self.state.active_project().vsplit?;
        let b = self.state.get_col(Side::Right)?;
        let Some(before) = &self.view.project().before_b else {
            return Some(ClosedList::of(b, shape));
        };
        if let Some(list) = &before.reopening {
            return Some(ClosedList {
                shape,
                ..list.clone()
            });
        }
        if let Some(saved) = &before.restoring {
            // A `^s n` since has a shape of its own.
            let after = b.opening.as_ref().map(|opening| &opening.want.after);
            let shape = if matches!(after, Some(After::Restored(_))) {
                shape
            } else {
                VSplit {
                    focus: shape.focus,
                    ..saved.shape
                }
            };
            return Some(ClosedList {
                dir: saved.dir.clone(),
                last_local: None,
                was: ClosedColumn {
                    column: saved.column.clone().unwrap_or_default(),
                    files: None,
                },
                ..ClosedList::of(b, shape)
            });
        }
        None
    }

    /// A `b` that hasn't opened gives way to the list it covers, if any, with
    /// the keyboard where it is now.
    fn put_covered_list_back(&mut self) {
        let covers = |before: &mut BeforeB| before.commander.is_some();
        let Some(before) = self.view.project_mut().before_b.take_if(covers) else {
            return;
        };
        let focus = self.state.focused_side();
        self.state.swap_right(before.commander);
        let shape = before.shape.map(|shape| VSplit { focus, ..shape });
        self.state.active_project_mut().vsplit = shape;
    }

    /// The list `was` has landed in `side`, or beside the `archive` it was in.
    /// Whether what the user `typed` as it opened may run: where the files it had
    /// aren't all there, a `dd` would be of another one.
    pub(super) fn list_reopened(
        &mut self,
        side: Side,
        was: &ClosedColumn,
        archive: Option<&Path>,
        typed: bool,
    ) -> bool {
        const TYPED: &str = "what you typed meanwhile was dropped";
        if let Some(archive) = archive {
            self.say_beside(archive);
            return false;
        }
        let missing = self.state.reopen_column(side, was);
        let picks = match missing.picks {
            0 => None,
            1 => Some("1 pick left out: its file has gone, or is another one".to_owned()),
            n => Some(format!(
                "{n} picks left out: their files have gone, or are others"
            )),
        };
        let all_there = picks.is_none() && !missing.cursor;
        let dropped = (typed && !all_there).then(|| TYPED.to_owned());
        let said: Vec<String> = picks.into_iter().chain(dropped).collect();
        if !said.is_empty() {
            self.state.flash_info(said.join("; "));
        }
        all_there
    }

    /// Say that `b` is beside the `archive` it was in.
    pub(super) fn say_beside(&mut self, archive: &Path) {
        let name = archive.file_name().unwrap_or(archive.as_os_str());
        let name = name.to_string_lossy();
        self.state
            .flash_info(format!("b was inside {name} — reopened beside it"));
    }

    /// Open `list` as it was. A folder that has gone leaves no split, and one in
    /// an archive opens beside that, as for a session's column. One on a host
    /// that isn't connected says so, and is kept for the next `^s r`. `shape` is
    /// the list's own, in the window there is now.
    pub(in crate::app) fn reopen_list(&mut self, list: ClosedList, shape: VSplit) {
        let mut open = OpenB::new(list.dir.clone(), "column b was not reopened");
        open.shape = shape;
        open.grab_keyboard = shape.focus == Side::Right;
        if !far_path::is_far(&list.dir) {
            open.want.seek = Seek::Saved;
        }
        open.want.on_ok = Some(USERS_B.into());
        open.want.after = After::Reopened(Box::new(list.was.clone()));
        self.open_b(open);
        // A column keeps these from one folder to the next.
        let b = self.state.col_mut(Side::Right);
        [b.masks.mask1.enabled, b.masks.mask2.enabled] = list.masks;
        (b.sort_order, b.sort_reversed) = list.sort;
        b.last_local.clone_from(&list.last_local);
        if let Some(before) = self.view.project_mut().before_b.as_mut() {
            before.reopening = Some(list);
        }
    }
}
