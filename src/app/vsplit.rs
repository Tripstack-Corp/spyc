//! Vertical (left/right) split handlers: the `^s |` open/close, `^s r` for what
//! was closed last on the right, the `^s f` height flip, a/b focus, and width
//! resize. The split *shape* is Model state (`AppState.vsplit`); the right-region
//! preview content lives in `ViewState.right_pager`. The opening shape + the
//! height flip are pure and unit-tested (the `route.rs`/`focus.rs`
//! template). The cursor-file validation + preview load live with the other
//! pager-build code (`pager_handler::beside`).

use std::path::Path;

use super::navigate::{ClosedList, OpenB, USERS_B, WhoseB};
use super::{App, state};
use crate::ui::pager::PagerView;

/// Default right-column width when a split opens (percent of the frame).
pub(super) const DEFAULT_VSPLIT_PCT: u16 = 50;

/// Each split column floors at this width; below `2*MIN_COL + 1` (the two
/// columns + the divider) there's no room, so the split is refused.
const MIN_COL: u16 = 20;

/// The `(left_w, right_w)` column widths for a vertical split of a region `w`
/// columns wide at `width_pct` (the **right** column's share), reserving one
/// column for the divider. Clamps the percentage to `[20, 80]` and floors each
/// column at [`MIN_COL`]; returns `None` when `w` is too narrow for two usable
/// columns. The single source of truth for both `carve_vsplit`'s geometry and
/// the markdown wrap widths, so they can't drift (and a session-restored
/// out-of-range `width_pct` is clamped here too).
pub(super) fn vsplit_column_widths(w: u16, width_pct: u16) -> Option<(u16, u16)> {
    if w < MIN_COL * 2 + 1 {
        return None;
    }
    let pct = width_pct.clamp(20, 80);
    let right_w = (((u32::from(w) * u32::from(pct)) / 100) as u16).clamp(MIN_COL, w - MIN_COL - 1);
    Some((w - right_w - 1, right_w))
}

/// The shape a fresh split opens in: `[layout] vsplit_mode` for the height, the
/// default width, and the left column keeping the keyboard. Pure — the caller
/// loads the preview and owns the "did it fail" rollback.
pub(super) fn opening_vsplit(mode: crate::config::VsplitMode) -> state::VSplit {
    state::VSplit {
        width_pct: DEFAULT_VSPLIT_PCT,
        mode: mode.into(),
        focus: state::Side::Left,
    }
}

/// The most a closed preview's text may hold in memory: some 200,000 lines of
/// a log. A larger one is let go of and read again.
const KEPT_CLOSED: usize = 16 * 1024 * 1024;

/// Said where a preview can't open beside a second commander.
const HAS_COMMANDER: &str = "right column has a commander (^s x to close)";

/// Said as a preview closes.
const PREVIEW_CLOSED: &str = "preview closed (^s r opens it again)";

/// Said as a second list closes.
const LIST_CLOSED: &str = "second list closed (^s r opens it again)";

/// Said as a list an agent opened closes, which took the place of the user's.
const AGENTS_LIST_CLOSED: &str = "second list closed (^s r opens yours again)";

/// What the user closed last on the right, for `^s r`.
pub(super) enum ClosedRight {
    Preview(Box<ClosedPreview>),
    List(Box<ClosedList>),
}

impl ClosedRight {
    pub(super) const fn preview_mut(&mut self) -> Option<&mut PagerView> {
        match self {
            Self::Preview(closed) => Some(&mut closed.view),
            Self::List(_) => None,
        }
    }
}

/// A preview the user closed.
pub(super) struct ClosedPreview {
    shape: state::VSplit,
    view: PagerView,
    /// The columns the terminal had.
    term_w: u16,
}

/// Flash label for a split's height — the one place the two modes are named for
/// the user, so `^s |` and `^s f` can't word them differently.
pub(super) const fn mode_label(mode: state::VsplitMode) -> &'static str {
    match mode {
        state::VsplitMode::TopOnly => "top-only",
        state::VsplitMode::FullHeight => "full-height",
    }
}

/// What a flash calls the file at `path`.
fn file_name(path: Option<&Path>) -> String {
    let path = path.unwrap_or(Path::new(""));
    let name = path.file_name().unwrap_or(path.as_os_str());
    name.to_string_lossy().into_owned()
}

impl App {
    /// `^s |` (and its `^a |` alias) — open or close the vertical split.
    /// Behaviour depends on what's open and what's under the cursor:
    /// - **Closed:** open previewing the cursor file, at the height
    ///   `[layout] vsplit_mode` asks for (full-height by default). If the cursor
    ///   isn't a previewable file (e.g. a directory), warn and stay closed.
    /// - **Open, cursor on a *different* file:** swap the preview to that file,
    ///   keeping the current shape (mode/width) — "send this file to the split".
    /// - **Open, cursor on the same file (or not previewable):** close.
    ///
    /// The height is NOT part of this key — `^s f`
    /// ([`Self::toggle_vsplit_height`]) flips it — so repeating `^s |` on one
    /// file is a plain show/hide rather than a three-step cycle.
    pub(super) fn toggle_vsplit(&mut self) {
        // The right region hosts EITHER a preview (`^s |`) or a second
        // commander (`^s n`) — never both. With a commander open, `^s |` is
        // disabled (no nesting); close it with `^s x` first.
        if self.state.has_col(state::Side::Right) {
            self.state.flash_info(HAS_COMMANDER);
            return;
        }
        let cursor_file = self.previewable_cursor_path();
        // The key again on a file still on its way: not that one.
        if cursor_file
            .as_deref()
            .is_some_and(|path| self.split_waits_for(path))
        {
            self.give_up_beside();
            return;
        }
        if self.state.active_project().vsplit.is_none() {
            // Opening: require a previewable file under the cursor.
            let Some(path) = cursor_file else {
                self.state.flash_info("not a valid file for the pager");
                return;
            };
            let shape = opening_vsplit(self.state.active_project().config.layout.vsplit_mode);
            // The split opens once the file is read: never a blank one.
            self.ask_for_preview(&path, Some(shape));
            return;
        }

        // Already open. A *different* previewable file under the cursor means
        // "show this one instead" — swap the content, keep the shape.
        let preview_path = self
            .view
            .project()
            .right_pager
            .as_ref()
            .and_then(|v| v.source_path.clone());
        if let Some(path) = cursor_file
            && Some(&path) != preview_path.as_ref()
        {
            self.ask_for_preview(&path, None);
            return;
        }

        // Same file (or cursor not previewable): close. Keyboard focus stays
        // where it is; `close_vsplit` keeps the preview for `^s r`.
        self.close_vsplit();
    }

    /// The split, or the one that opens once its file is read.
    fn split_mut(&mut self) -> Option<&mut state::VSplit> {
        if self.state.active_project().vsplit.is_none() {
            return self.coming_split();
        }
        self.state.active_project_mut().vsplit.as_mut()
    }

    /// `^s f` — flip an open split's height: full-height ⇄ top-only. Width and
    /// focused column carry across. Applies to whatever the right column holds —
    /// a `^s |` preview or a second commander (`^s n`), which opens top-only but
    /// can be made full-height from here.
    pub(super) fn toggle_vsplit_height(&mut self) {
        let Some(v) = self.split_mut() else {
            self.state.flash_info("no vertical split (^s | opens one)");
            return;
        };
        v.mode = v.mode.flipped();
        let label = mode_label(v.mode);
        self.state.flash_info(format!("vsplit: {label}"));
        self.view.needs_full_repaint = true;
    }

    /// `^s n` — open a second file-commander in the right column. `b` is a
    /// second view into the SAME project (it shares PROJECT_HOME and the rest of
    /// the global state), so it opens at **PROJECT_HOME** rather than prompting
    /// for a directory — navigate it from there. Falls back to the focused
    /// column's current dir when no PROJECT_HOME is set. Re-targets if `b` is
    /// already open.
    pub(super) fn open_second_commander(&mut self) {
        let dir = self
            .state
            .active_project()
            .home
            .clone()
            .unwrap_or_else(|| self.state.cur().local_dir().to_path_buf());
        let mut open = OpenB::new(dir, "open");
        open.want.on_ok = Some(USERS_B.into());
        self.open_b(open);
    }

    /// `^s x` — close the second commander: drop `state.right` and the split,
    /// returning to a single (left) column with focus on it. A preview an agent
    /// displaced (`open_second_commander_at_background`) comes back instead,
    /// with the shape and focus it had — the user's reading position survives a
    /// worktree the agent opened over it. The list is kept for `^s r`, unless it
    /// is an agent's in the place of the user's own, which then is.
    pub(super) fn close_second_commander(&mut self) {
        let b = self.state.get_col(state::Side::Right);
        let opening = b.and_then(|b| b.opening.as_ref());
        let drops_keys = opening.is_some_and(state::folder::Opening::has_waiting);
        self.close_b();
        if drops_keys && let Some(closed) = &self.state.flash {
            let said = format!("{}; {}", closed.text, state::folder::DROPPED);
            self.state.flash_info(said);
        }
    }

    fn close_b(&mut self) {
        let list = self.list_to_keep();
        // Any preview the user's own `b` covers closes first, so that the list
        // is the one closed last.
        self.b_is_theirs();
        if !self.state.close_second() {
            self.state.flash_info("no second commander");
            return;
        }
        // Drop any `V`/`D` overlay open in `b` along with its column — otherwise
        // the editor PTY / pager would linger with no column to render into.
        self.runtime.project_mut().top_overlay_right = None;
        self.view.project_mut().pager_right = None;
        self.view.needs_full_repaint = true;
        let whose = std::mem::take(&mut self.view.project_mut().whose_b);
        let said = if whose == WhoseB::AgentsOverUsers {
            // The user's own is the one closed last.
            AGENTS_LIST_CLOSED
        } else if let Some(mut list) = list {
            list.shape = self.shape_to_keep(list.shape);
            self.view.project_mut().closed_right = Some(ClosedRight::List(Box::new(list)));
            LIST_CLOSED
        } else {
            "second list closed"
        };
        if let Some((shape, preview)) = self.view.project_mut().displaced_preview.take() {
            let p = self.state.active_project_mut();
            p.vsplit = Some(shape);
            self.view.project_mut().right_pager = Some(preview);
            // `shape.focus` carries the column the user was in; `FileList` hands
            // the keyboard back to it (the a/b axis lives on the shape).
            self.state.active_project_mut().focus = state::Focus::FileList;
            // The file may have changed while the commander covered it — the
            // fs-watch reload no-ops on a stashed preview, so re-read it now.
            self.kick_preview_reload();
            self.state
                .flash_info("second commander closed — preview restored");
            return;
        }
        let p = self.state.active_project_mut();
        p.vsplit = None;
        p.focus = state::Focus::FileList;
        self.state.flash_info(said);
    }

    /// Close the vertical split: clear the shape and keep the preview for
    /// `^s r`. Focus stays on the file list (now the sole column). This is the
    /// `q`/Esc close path when the right preview is focused.
    pub(super) fn close_vsplit(&mut self) {
        let shape = self.state.active_project_mut().vsplit.take();
        let preview = self.view.project_mut().right_pager.take();
        self.view.project_mut().beside = None;
        self.view.needs_full_repaint = true;
        let Some((shape, preview)) = shape.zip(preview) else {
            self.state.flash_info("vsplit: off");
            return;
        };
        self.keep_closed_preview(shape, preview);
        self.state.flash_info(PREVIEW_CLOSED);
    }

    /// Keep `view`, a preview that closes, for `^s r`, in place of the one
    /// closed before it. A large text is let go of.
    pub(super) fn keep_closed_preview(&mut self, shape: state::VSplit, mut view: PagerView) {
        let shape = self.shape_to_keep(shape);
        view.put_aside();
        let text = view.let_go_if_over(KEPT_CLOSED);
        self.view.texts_let_go.extend(text);
        let (term_w, _) = self.view.term_size;
        self.view.project_mut().closed_right =
            Some(ClosedRight::Preview(Box::new(ClosedPreview {
                shape,
                view,
                term_w,
            })));
    }

    /// `shape`, of a split that closes, as `^s r` is to open it.
    pub(super) fn shape_to_keep(&self, mut shape: state::VSplit) -> state::VSplit {
        if self.state.pane_focused() {
            // `^s r` is pressed in the list, which then keeps the keyboard.
            shape.focus = state::Side::Left;
        }
        shape
    }

    /// `^s r` — open what was closed last on the right as it was, a preview or
    /// a second list.
    pub(super) fn reopen_right(&mut self) {
        if self.state.has_col(state::Side::Right) {
            self.state.flash_info(HAS_COMMANDER);
            return;
        }
        if self.state.active_project().vsplit.is_some() {
            self.state.flash_info("a preview is open already");
            return;
        }
        // One still being read opens the split too, over what comes back.
        if self.split_waits() {
            self.state.flash_info("a preview is on its way already");
            return;
        }
        match self.view.project_mut().closed_right.take() {
            None => self.state.flash_info("nothing to open again"),
            Some(ClosedRight::Preview(mut closed)) => {
                closed.shape = self.shape_to_open(closed.shape);
                self.reopen_preview(*closed);
            }
            Some(ClosedRight::List(list)) => {
                let shape = self.shape_to_open(list.shape);
                self.reopen_list(*list, shape);
            }
        }
    }

    /// `shape`, of a split that `^s r` opens, in the window there is now.
    fn shape_to_open(&self, mut shape: state::VSplit) -> state::VSplit {
        let (term_w, _) = self.view.term_size;
        if vsplit_column_widths(term_w, shape.width_pct).is_none() {
            // Nothing shows there to have the keyboard.
            shape.focus = state::Side::Left;
        }
        shape
    }

    /// Open `closed`: the file, the place in it, the split's shape and the side
    /// that had the keyboard. Its text shows at once, and a worker looks whether
    /// the file has changed since. A page is laid out for the width it has now:
    /// one with headings as it is drawn (`pager_handler::outline`), another by
    /// reading it again.
    fn reopen_preview(&mut self, closed: ClosedPreview) {
        let (term_w, _) = self.view.term_size;
        let shape = closed.shape;
        let project = self.state.active_project_mut();
        project.vsplit = Some(shape);
        if shape.focus == state::Side::Right {
            project.focus = state::Focus::FileList;
        }
        let width = self.right_preview_body_width();
        let view = self.read_again(closed.view, Some(width));
        let name = file_name(view.source_path.as_deref());
        let being_read = view.loading.is_some();
        let page = view.md_fold.as_ref();
        let laid_out_once = page.is_some_and(|fold| fold.headings.is_empty());
        self.view.project_mut().right_pager = Some(view);
        self.view.needs_full_repaint = true;
        if laid_out_once && term_w != closed.term_w {
            self.kick_preview_reload();
        } else if !being_read {
            self.reload_preview_if_changed();
        }
        self.state.flash_info(format!("preview: {name}"));
    }

    /// `^a a`/`^a h` (left, `a`) and `^a b`/`^a l` (right, `b`) — focus a
    /// file-pane column. No-op with no split (one column), and never wraps.
    ///
    /// From the **bottom pane** these are inert *except* `^a l` in full-height
    /// mode: there the right column sits beside the pane, so `^a l` jumps
    /// straight into it (leaving the pane). In top-only the pane is full-width
    /// below both columns, so h/l stay inert (use `^a k` to leave the pane).
    pub(super) fn vsplit_focus(&mut self, side: state::Side) {
        let Some(mode) = self.split_mut().map(|v| v.mode) else {
            return; // no split: nothing to switch
        };
        // A `V`/`D` overlay/pager stays pinned to its own column (`overlay_column`),
        // so switching focus to the other column is fine — it keeps running there.
        if self.state.pane_focused()
            && !(mode == state::VsplitMode::FullHeight && side == state::Side::Right)
        {
            return;
        }
        // Going right: remember the left side's vertical position (top list vs
        // bottom pane) so `^a h` returns there instead of always the top.
        if side == state::Side::Right {
            let was_pane = self.state.pane_focused();
            self.state.active_project_mut().pane.vsplit_left_was_pane = was_pane;
        }
        if let Some(v) = self.state.active_project_mut().vsplit.as_mut() {
            v.focus = side;
        }
        if let Some(coming) = self.coming_split() {
            coming.focus = side;
        }
        // Right column owns input via the (file-pane) row; left restores the
        // remembered vertical position (the bottom pane if it left from there).
        let left_was_pane = self.state.active_project().pane.vsplit_left_was_pane;
        let pane_tabs_present = self.runtime.project().pane_tabs.is_some();
        self.state.active_project_mut().focus =
            if side == state::Side::Left && left_was_pane && pane_tabs_present {
                state::Focus::Pane
            } else {
                state::Focus::FileList
            };
        self.state.flash_hint(match side {
            state::Side::Left => "focus: a (left)",
            state::Side::Right => "focus: b (right)",
        });
        self.view.needs_full_repaint = true;
    }

    /// Approximate width of the right preview column — the markdown wrap
    /// target. Mirrors `carve_vsplit`'s `right_w` (terminal width × width_pct),
    /// so the preview wraps to the column it lands in. (`markdown_side`
    /// subtracts the gutter/padding from this.) Falls back to ~half on no split.
    pub(super) fn right_preview_body_width(&self) -> u16 {
        self.right_width(self.state.active_project().vsplit)
    }

    /// The width of the right column of a split of this `shape`.
    pub(super) fn right_width(&self, shape: Option<state::VSplit>) -> u16 {
        let (term_w, _) = self.view.term_size;
        let pct = shape.map_or(DEFAULT_VSPLIT_PCT, |v| v.width_pct);
        // Derive from the same helper `carve_vsplit` uses, so the wrap width
        // matches the actual column. Too-narrow falls back to the full width.
        vsplit_column_widths(term_w, pct).map_or(term_w, |(_, right_w)| right_w)
    }

    /// True when the right (`b`) column of an open vertical split owns the
    /// keyboard — the file-pane row is focused and `b` is the active column.
    /// Routing sends its non-meta keys to `view.right_pager`.
    pub(super) fn right_column_focused(&self) -> bool {
        matches!(self.state.active_project().focus, state::Focus::FileList)
            && self
                .state
                .active_project()
                .vsplit
                .is_some_and(|v| v.focus == state::Side::Right)
    }

    /// The vsplit column input is currently directed at, ignoring the surface
    /// type (list / overlay / pager). `Left` with no split (the single column)
    /// or when the left column is focused; `Right` when `b` is. Independent of
    /// the pane-vs-not axis — use [`Self::column_focused`] when that matters.
    /// Drives per-column slot selection (which `top_overlay*` / pager a key or a
    /// spawn targets).
    pub(super) fn focused_side(&self) -> state::Side {
        self.state
            .active_project()
            .vsplit
            .map_or(state::Side::Left, |v| v.focus)
    }

    /// Does `side`'s column currently own the keyboard? True only when the
    /// bottom pane is NOT focused and `side` is the active column (treating the
    /// no-split single column as `Left`). Drives the bright/dim render of each
    /// column's overlay/list.
    pub(super) fn column_focused(&self, side: state::Side) -> bool {
        !self.state.pane_focused() && self.focused_side() == side
    }

    /// True when a column-scoped `V`/`D` opened from the focused commander
    /// should target the RIGHT column's slots: `b` exists and is the focused
    /// column. (The left/single/no-split case targets the existing slots.)
    pub(super) fn overlay_targets_right(&self) -> bool {
        self.state.has_col(state::Side::Right) && self.focused_side() == state::Side::Right
    }

    /// Context-sensitive `^a +`/`^a -`: resize the vertical split's width when
    /// a column is focused, else the bottom pane's height (`resize_pane`).
    pub(super) fn resize_focused_split(&mut self, delta_pct: i32) {
        if !self.state.pane_focused()
            && let Some(v) = self.split_mut()
        {
            v.width_pct = (i32::from(v.width_pct) + delta_pct).clamp(20, 80) as u16;
            self.view.needs_full_repaint = true;
        } else {
            self.resize_pane(delta_pct);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use state::{Side, VsplitMode};

    #[test]
    fn opening_takes_its_height_from_the_config() {
        assert_eq!(
            opening_vsplit(crate::config::VsplitMode::FullHeight).mode,
            VsplitMode::FullHeight,
            "the default config mode opens full-height"
        );
        assert_eq!(
            opening_vsplit(crate::config::VsplitMode::TopOnly).mode,
            VsplitMode::TopOnly,
            "top_only opens with the pane full-width below both columns"
        );
        assert_eq!(
            crate::config::VsplitMode::default(),
            crate::config::VsplitMode::FullHeight,
            "full-height is the shipped default"
        );
    }

    #[test]
    fn open_defaults_to_left_focus_and_clamped_width() {
        let v = opening_vsplit(crate::config::VsplitMode::default());
        assert_eq!(v.focus, Side::Left, "opening keeps focus on the list (a)");
        assert!((20..=80).contains(&v.width_pct));
    }

    #[test]
    fn flip_is_an_involution() {
        for m in [VsplitMode::TopOnly, VsplitMode::FullHeight] {
            assert_ne!(m.flipped(), m, "^s f changes the height");
            assert_eq!(m.flipped().flipped(), m, "twice returns to the start");
        }
    }

    #[test]
    fn column_widths_clamp_and_refuse_narrow() {
        // Even-ish split (1 column for the divider) on a wide region.
        let (l, r) = vsplit_column_widths(200, 50).unwrap();
        assert_eq!(l + r + 1, 200, "left + divider + right == width");
        assert!((i32::from(l) - i32::from(r)).abs() <= 1, "≈ even split");
        // Out-of-range pct clamps to [20, 80] (same result as the boundary).
        assert_eq!(
            vsplit_column_widths(200, 5),
            vsplit_column_widths(200, 20),
            "pct 5 clamps to 20"
        );
        assert_eq!(
            vsplit_column_widths(200, 95),
            vsplit_column_widths(200, 80),
            "pct 95 clamps to 80"
        );
        // Too narrow for two usable columns → no split.
        assert!(vsplit_column_widths(30, 50).is_none());
        // Each column floors at MIN_COL.
        let (l_min, r_min) = vsplit_column_widths(MIN_COL * 2 + 1, 50).unwrap();
        assert!(l_min >= MIN_COL && r_min >= MIN_COL);
    }
}
