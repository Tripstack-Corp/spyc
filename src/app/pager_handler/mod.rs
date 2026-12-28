//! Pager key dispatch: `handle_pager_key`, the vi-style key router for
//! the in-app pager overlay (search results, git show/diff/blame, help,
//! task viewer, find/grep pickers, captured `!` output…).
//!
//! Like `render`, this is an `impl App` method in a child module, so it reads
//! App's private state directly via the descendant-module rule — no field is
//! made `pub`. It's `pub` because the key-routing path in `app` calls it. The
//! many `self.*` helpers it delegates to (clear_pager, restore_session,
//! start_capture, task pause/resume…) stay in `app`.

use std::path::Path;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::fs::file_parts::Stamp;
use crate::pane::Pane;
use crate::shell;
use crate::state::pager_positions::PagerPositions;
use crate::ui::pager;
use crate::ui::pager::held_keys::Held;

use super::file_ops::{FileOp, PagerDest};
use super::{App, Effect, EntryKind, PagerView, state};

/// `&mut` selector for the focused-region pager — the macro companion to
/// [`App::active_pager_ref`]. Inlined (not a method) so the borrow stays
/// field-level: a method returning `&mut PagerView` would borrow all of `*self`
/// and collide with handlers that touch sibling fields (history pick, config)
/// while holding the pager. Yields `Option<&mut PagerView>` — use with
/// `?` or `let Some(view) = active_pager_mut!(self) else { … }`.
macro_rules! active_pager_mut {
    ($self:ident) => {{
        // One decision ([`App::active_pager_slot`]) shared with `active_pager_ref`;
        // this only maps the slot to its field (`&mut`). The slot pick is a
        // separate `&self` call returning a `Copy` enum, so the borrow here stays
        // field-level — a `fn(&mut self) -> &mut PagerView` would borrow all of
        // `*self` and collide with handlers touching sibling fields. The same
        // holds one level down: `project_in` borrows only `view.projects`, where
        // `view.project_mut()` would also lock `view.pending_history_pick`.
        let slot = $self.active_pager_slot();
        let pv = $crate::app::ViewState::project_in(&mut $self.view.projects, $self.view.active);
        match slot {
            $crate::app::pager_handler::PagerSlot::Modal
            | $crate::app::pager_handler::PagerSlot::Top => pv.pager.as_mut(),
            $crate::app::pager_handler::PagerSlot::Scrollback => pv.scroll_pager.as_mut(),
            $crate::app::pager_handler::PagerSlot::Right => {
                pv.pager_right.as_mut().or(pv.right_pager.as_mut())
            }
        }
    }};
}

mod closed;
mod file_view;
mod image;
mod loading;
mod modes;
mod motion;
mod pager_action;
mod pickers;

pub(super) use file_view::build_pager_view;
use file_view::build_pager_view_on;
pub(super) use loading::FileLoad;
#[cfg(test)]
pub(super) use loading::with_limits;
pub(super) use pager_action::{PagerAction, pager_menu};

/// Which pager slot currently owns input. Decided once by
/// [`App::active_pager_slot`]; [`App::active_pager_ref`] and the
/// `active_pager_mut!` macro each just map it to the backing field, so the
/// (ref vs mut) pair can't drift.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PagerSlot {
    /// A full-frame modal — grep / git-view / help / `;cmd` output → `view.pager`.
    Modal,
    /// The bottom-pane `^a v` scrollback → `view.scroll_pager`.
    Scrollback,
    /// The focused right vsplit column → its `D` pager (`view.pager_right`),
    /// else the live preview (`view.right_pager`).
    Right,
    /// The shared top / left pager → `view.pager`.
    Top,
}

impl App {
    /// Route a key to the pager overlay, then re-home any status-bar flash the
    /// handler raised into the pager itself (#166 — see
    /// [`Self::relocate_flash_into_pager`]). `view.input_went_to_pager` carries
    /// the same relocation past `run_effects`, for a message an executor emits.
    pub fn handle_pager_key(&mut self, key: KeyEvent) -> Vec<Effect> {
        self.view.input_went_to_pager = true;
        self.touch_worktree_list();
        let effects = self.dispatch_pager_key(key);
        self.relocate_flash_into_pager();
        effects
    }

    /// Move a status-bar flash raised by a pager keypress into the pager that
    /// still owns the screen: the pager is drawn over the status bar, so the
    /// message would render half-occluded. A handler whose result lands on the
    /// file list closed its pager first, leaving nothing to relocate into — so
    /// those messages stay on the status bar without needing a per-site opt-out.
    ///
    /// Every input that calls this began by clearing the flash, as a key does
    /// in `handle_key` and a clicked menu row or task tag does as its key, so
    /// what it moves is that input's own answer, never an older message.
    pub(crate) fn relocate_flash_into_pager(&mut self) {
        if self.active_pager_ref().is_none() {
            return;
        }
        if let Some(msg) = self.state.flash.take() {
            self.set_active_pager_flash(msg.text);
        }
    }

    fn dispatch_pager_key(&mut self, key: KeyEvent) -> Vec<Effect> {
        // No image-overlay check here: `Modal::ImageView` takes the key before
        // routing ever reaches a pager sink. This used to intercept, which only
        // worked while the overlay was reachable *from a pager* — once it could
        // open from the file list or the gallery, a pane-focused key went to the
        // child instead and the overlay was undismissable.
        let Some(view) = active_pager_mut!(self) else {
            return Vec::new();
        };
        // Clear any one-shot flash message from the previous keypress.
        view.flash = None;
        view.forget_the_top_if_moved();

        if let Some(r) = self.handle_pager_ctrl_c(key) {
            return r;
        }

        if let Some(r) = self.hold_pager_key(key) {
            return r;
        }

        let viewport = self.pager_viewport();

        if let Some(r) = self.handle_pager_search_typing(key, viewport) {
            return r;
        }
        if let Some(r) = self.handle_pager_jump_buf(key) {
            return r;
        }
        if let Some(r) = self.handle_pager_bracket(key, viewport) {
            return r;
        }
        if let Some(r) = self.handle_pager_jump_history(key, viewport) {
            return r;
        }
        if let Some(r) = self.handle_pager_worktree_pick(key, viewport) {
            return r;
        }
        if let Some(r) = self.handle_pager_project_pick(key, viewport) {
            return r;
        }
        if let Some(r) = self.handle_pager_agent_board(key, viewport) {
            return r;
        }
        if let Some(r) = self.handle_pager_history_editor(key, viewport) {
            return r;
        }
        if let Some(r) = self.handle_pager_session_pick(key, viewport) {
            return r;
        }
        if let Some(r) = self.handle_pager_placement(key, viewport) {
            return r;
        }
        if let Some(r) = self.handle_pager_visual(key, viewport) {
            return r;
        }
        if let Some(r) = self.refuse_editing_read_only_member(key) {
            return r;
        }
        self.handle_pager_motion(key, viewport)
    }

    /// A key that has to wait for the line the view goes to is held. `[b` and
    /// what closes the view don't wait.
    fn hold_pager_key(&mut self, key: KeyEvent) -> Option<Vec<Effect>> {
        let view = active_pager_mut!(self)?;
        let copies = view.holds_a_copy();
        let held = view.hold_key(key)?;
        if held == Held::Taken {
            return Some(Vec::new());
        }
        if copies {
            self.state.flash_error(motion::LEFT_TOO_EARLY);
        }
        if let Held::Leaves(bracket) = held {
            self.view.pager_pending_bracket = Some(bracket);
        }
        None
    }

    /// `v` on a pager showing a member of a read-only mount: refused with the
    /// mount's reason, before `handle_pager_motion` hands the extracted copy
    /// to an editor.
    fn refuse_editing_read_only_member(&mut self, key: KeyEvent) -> Option<Vec<Effect>> {
        let edit = key.code == KeyCode::Char('v') && !key.modifiers.contains(KeyModifiers::CONTROL);
        let source = self
            .active_pager_ref()
            .filter(|_| edit)?
            .source_path
            .clone()?;
        let why = self.staged_edit_refusal(&source)?;
        self.state.flash_error(why);
        Some(Vec::new())
    }

    /// The pager's content viewport height (body rows). Prefers the
    /// renderer's cached `last_viewport_h`; falls back to the centred-
    /// overlay heuristic only before the first frame has run.
    pub(super) fn pager_viewport(&self) -> u16 {
        let Some(view) = self.active_pager_ref() else {
            return 2;
        };
        {
            let cached = view.last_viewport_h.get();
            if cached >= 2 {
                cached
            } else {
                let (_, term_h) = self.view.term_size;
                let pager_h = if view.full_width {
                    term_h
                } else {
                    (u32::from(term_h) * 92 / 100) as u16
                };
                pager_h.saturating_sub(2).max(2)
            }
        }
    }
}

/// Pager open/close/build hub: assign/clear the active pager (persisting
/// scroll position), build a `PagerView` from a file (text + markdown/JSON/
/// syntax + hex), and the `V`/`D` editor / pager-overlay spawns. Extracted
/// verbatim from `app/mod.rs` (the impl-extraction sweep). All `pub` — these
/// are called from many sites across `app` and its siblings (effect, actions,
/// session, tasks, navigate, git, …).
impl App {
    /// Persist the current pager's scroll position to disk if it's a
    /// file-backed view (`source_path` is set). Call before any
    /// assignment that drops or replaces `self.view.pager` so the user's
    /// reading position survives close + reopen. No-op for command
    /// output, help, picker UIs, etc. — those views intentionally
    /// don't carry a `source_path`.
    pub fn remember_pager_position(&mut self) {
        // The active pager (focused column's `D`, the modal, or the preview) —
        // so a right-column `D`'s scroll survives close+reopen too.
        // A row whose file couldn't be read again shows none of its lines.
        let Some(view) = self.active_pager_ref().filter(|v| v.let_go.is_none()) else {
            return;
        };
        let (key, line) = (view.position_key.clone(), view.reading_line() as u64);
        let Some(path) = view.source_path.clone() else {
            return;
        };
        match key {
            Some(key) => self.view.pager_positions.record_by(key, line),
            None => self.view.pager_positions.record(&path, line),
        }
    }

    /// Close the active pager, persisting its scroll position first.
    /// Drop-in replacement for the raw `pager = None` assignment
    /// everywhere the user's reading position should survive close
    /// + reopen.
    pub fn clear_pager(&mut self) {
        self.remember_pager_position();
        // Close the top pager that owns input, as `active_pager_slot` reads it:
        // a modal one in the shared slot first, which covers every column; else
        // the focused right column's own `D` slot; else the shared (left /
        // no-split) slot.
        if !self.modal_pager_open()
            && !self.state.pane_focused()
            && self.focused_side() == state::Side::Right
            && self.view.project().pager_right.is_some()
        {
            // `pager_right` doesn't use `overlay_column` (the right slot's column
            // is implicit) — leave it alone so an OPEN left pager stays pinned.
            self.view.project_mut().pager_right = None;
        } else {
            self.view.project_mut().pager = None;
            self.unpin_overlay_column();
        }
        // The top pager just closed — drop any stale `Pager(_)` focus this
        // frame (the loop top would catch it next tick regardless).
        self.recompute_focus();
    }

    /// Unpin the shared slot's column once its pager closes, unless a `V`/`;`
    /// top-overlay pty is still open in it (a modal `Overlay` pager like `?`
    /// help opened *over* the editor): it needs the pin to keep rendering in
    /// place, and clearing it would move the editor into the other column
    /// (blanking this one, artifacting that one).
    fn unpin_overlay_column(&mut self) {
        if self.runtime.project().top_overlay.is_none() {
            self.view.project_mut().overlay_column = None;
        }
    }

    /// Tear down a `^a-v` scrollback pager: snap the pty back to
    /// live, clear the pager, force a repaint, and flash the
    /// status change. Mirrors the Esc/q close path so chord-driven
    /// and focus-switch escapes land in the same final state. No-op
    /// when no pane_scroll pager is open — so the scrollback Esc/`q`
    /// close path (`pager_handler::motion`) can call it unconditionally.
    pub fn close_pane_scroll_pager(&mut self) {
        if self.view.project().scroll_pager.is_none() {
            return;
        }
        if let Some(tabs) = self.runtime.project_mut().pane_tabs.as_mut() {
            tabs.active_mut().exit_scroll_mode();
        }
        // The scrollback lives in its own region slot; the top/overlay pager
        // (if any) stays put.
        self.view.project_mut().scroll_pager = None;
        // A `T` flip lives exactly as long as the view it was made in, so the
        // next `^a v` starts from the automatic source choice again.
        self.view.scroll_source_override = None;
        self.view.needs_full_repaint = true;
        self.recompute_focus();
        self.state.flash_info("scroll: off");
    }

    /// Assign a new pager view, persisting the outgoing view's
    /// scroll position first. Drop-in replacement for the bare
    /// `pager = Some(view)` pattern at open / replace sites
    /// — covers the case where the user has one file open, opens
    /// another, then later wants to come back to the first one.
    pub fn set_pager(&mut self, view: PagerView) {
        self.remember_pager_position();
        self.view.project_mut().pager = Some(view);
    }

    /// Lay the open page out again for a new width: `open` builds and shows it,
    /// and the reader is put back where they were.
    pub(crate) fn reopen_in_place(&mut self, open: fn(&mut Self)) {
        let old = self.view.project_mut().pager.take();
        open(self);
        if let (Some(old), Some(view)) = (old, self.view.project_mut().pager.as_mut()) {
            view.keep_place_of(&old);
        }
    }

    /// Build a [`PagerView`] from a [`state::PagerRequest`] and install it.
    /// The single place that turns the pure-side "open a pager with these
    /// lines" request into the view — shared by the `Update::OpenPager`
    /// bridge (`actions.rs`) and the off-thread listing/file-type outcomes
    /// (`file_ops.rs`), so the `columns` / `fit_to_content` handling can't
    /// drift between them.
    pub(crate) fn open_pager_request(&mut self, req: state::PagerRequest) {
        let mut view = PagerView::new_plain(req.title, req.lines);
        view.columns = req.columns;
        if req.fit_to_content {
            view.fit_to_content = true;
            // Line-number gutter is noise for short summaries.
            view.show_line_numbers = false;
        }
        self.set_pager(view);
    }

    /// Spawn `cmd` as a top-overlay editor/`$PAGER` PTY (overlay geometry,
    /// focused listing dir as cwd) and install it into the focused column's
    /// slot, then focus it; `shows` is the file it opens, as the user knows it.
    /// The right column (`b`) uses its own
    /// `top_overlay_right` slot so it coexists with a `V`/`D` in `a`; both
    /// auto-dismiss on exit. Shared by `V` (`edit_in_pane`), `D` on a huge file,
    /// and the in-pager `v` editor handoff.
    ///
    /// Inside an archive the cwd is the directory holding it, not the staged
    /// copy's: the editor is handed that copy by its absolute path, and a file
    /// it writes beside it in spyc's staging tree is no member.
    pub(super) fn spawn_top_overlay(&mut self, cmd: &str, shows: &std::path::Path) {
        // The column `install_overlay_pty` puts it in.
        let size = self.overlay_start_size(Some(if self.overlay_targets_right() {
            state::Side::Right
        } else {
            state::Side::Left
        }));
        let cwd = self.state.cur_real_dir().to_path_buf();
        let wake = self.make_pane_wake();
        match self.overlay_pane(cmd, size, &cwd, wake) {
            Ok(p) => {
                let name = shows.file_name().unwrap_or(shows.as_os_str());
                self.install_overlay_pty(p, name.to_string_lossy().into_owned());
            }
            Err(e) => self.state.flash_error(format!("spawn: {e:#}")),
        }
    }

    /// A top overlay's pane running `cmd`, with the project's `:setenv`
    /// variables.
    pub(super) fn overlay_pane(
        &self,
        cmd: &str,
        (rows, cols): (u16, u16),
        cwd: &std::path::Path,
        wake: crate::pane::PaneWake,
    ) -> anyhow::Result<Pane> {
        let project_env = self.state.active_project().env.pairs();
        Pane::launch(
            crate::pane::Launch {
                command: cmd,
                rows,
                cols,
                cwd,
                context_path: &self.view.project().context_path,
                extra_env: &[],
                project_env: &project_env,
                shell: None,
                ssh_agent: None,
                jar: None,
                record: None,
                record_process: None,
                earlier: crate::pane::earlier::Earlier::None,
                forget: crate::pane::earlier::Forget::default(),
            },
            wake,
        )
    }

    fn install_overlay_pty(&mut self, p: Pane, shows: String) {
        if self.overlay_targets_right() {
            self.runtime.project_mut().top_overlay_right = Some(p);
            self.runtime.project_mut().overlay_shows.1 = shows;
        } else {
            self.runtime.project_mut().top_overlay = Some(p);
            self.runtime.project_mut().overlay_shows.0 = shows;
            // Interactive overlay (editor / pager): on exit, return to spyc
            // immediately rather than holding a "press any key" frame.
            self.view.project_mut().overlay_auto_dismiss = true;
            // This is the LEFT / single slot, so it scopes to the left column
            // when split (`None` when no split). The right column uses its own
            // slot above and never sets this.
            self.view.project_mut().overlay_column = self
                .state
                .active_project()
                .vsplit
                .map(|_| state::Side::Left);
        }
        self.state.active_project_mut().focus = state::Focus::Overlay;
    }

    /// Install a `D` `TopPane` pager into the focused column's slot, then focus
    /// it. Right column (`b`) → its own `pager_right` slot (coexists with a
    /// `V`/`D` in `a`); left / single / no-split → the shared `pager` slot with
    /// the column pin. Mirrors [`Self::install_overlay_pty`] for the in-process
    /// pager case.
    pub(super) fn install_top_pager(&mut self, view: PagerView) {
        if self.overlay_targets_right() {
            self.remember_pager_position();
            self.view.project_mut().pager_right = Some(view);
        } else {
            self.set_pager(view);
            // LEFT / single slot → scopes to the left column when split (`None`
            // with no split). The right column uses its own `pager_right` slot.
            self.view.project_mut().overlay_column = self
                .state
                .active_project()
                .vsplit
                .map(|_| state::Side::Left);
        }
        self.state.active_project_mut().focus = state::Focus::Pager(pager::Mount::TopPane);
        self.view.needs_full_repaint = true;
    }

    /// The pager the key handlers act on (read-only). The bottom pane-scrollback
    /// (`view.scroll_pager`) and the top/overlay pager (`view.pager`) live in
    /// separate region slots so a `D` top pager and a `^a v` bottom scrollback
    /// coexist; this picks the one that currently owns input. Keys reach a
    /// pager handler only when its region is focused (see `route_key`), so:
    /// pane focused + a scrollback open → the scrollback; otherwise the
    /// top/overlay pager.
    ///
    /// The `&mut` companion is the [`active_pager_mut!`] macro, not a method:
    /// a `fn(&mut self) -> &mut PagerView` borrows all of `*self` for the
    /// return's lifetime, which collides with handlers that also touch sibling
    /// fields (`pending_history_pick`, `state.config`) while
    /// holding the pager. The macro inlines the slot pick so the borrow stays
    /// field-level (`view.projects` only).
    pub(super) fn active_pager_ref(&self) -> Option<&PagerView> {
        match self.active_pager_slot() {
            PagerSlot::Modal | PagerSlot::Top => self.view.project().pager.as_ref(),
            PagerSlot::Scrollback => self.view.project().scroll_pager.as_ref(),
            PagerSlot::Right => self.view.project().pager_right.as_ref().or(self
                .view
                .project()
                .right_pager
                .as_ref()),
        }
    }

    /// Set the flash line on whichever pager currently owns input — how the
    /// `CopyToPagerClipboard` / `SavePagerOutput` executors land a yank/save
    /// confirmation in the pager title (where the user is looking). Mirrors
    /// `active_pager_mut!` without the macro, which the `effect` module can't see.
    pub(crate) fn set_active_pager_flash(&mut self, msg: String) {
        let view = match self.active_pager_slot() {
            PagerSlot::Modal | PagerSlot::Top => self.view.project_mut().pager.as_mut(),
            PagerSlot::Scrollback => self.view.project_mut().scroll_pager.as_mut(),
            PagerSlot::Right => {
                let pv = self.view.project_mut();
                pv.pager_right.as_mut().or(pv.right_pager.as_mut())
            }
        };
        if let Some(view) = view {
            view.flash = Some(msg);
        }
    }

    /// The pager in `slot`, mutably — a direct field lookup, with no reference to
    /// which region has focus.
    ///
    /// That independence is the point. Resolving a *pointer*-derived gesture
    /// through the focus-derived [`Self::active_pager_slot`] ladder made the result
    /// depend on `focus_region` having already succeeded, which it declines to do
    /// while `^a z`-zoomed — so a click could land on one pager and mutate another,
    /// or silently nothing.
    pub(super) fn pager_in_slot_mut(&mut self, slot: PagerSlot) -> Option<&mut PagerView> {
        match slot {
            PagerSlot::Modal | PagerSlot::Top => self.view.project_mut().pager.as_mut(),
            PagerSlot::Scrollback => self.view.project_mut().scroll_pager.as_mut(),
            PagerSlot::Right => {
                let pv = self.view.project_mut();
                pv.pager_right.as_mut().or(pv.right_pager.as_mut())
            }
        }
    }

    /// Which pager, if any, is painted under `(col, row)`.
    ///
    /// **This is what gives an open pager priority over the layout region beneath
    /// it.** `region_at` answers from `compute_layout` geometry, but a pager is
    /// drawn *over* that geometry: an `Overlay` renders into `frame.area()` and a
    /// `^a v` scrollback renders into the pane's own rect. Since `region_at` tests
    /// `layout.pane` first, both used to resolve as `Region::Pane` — so the wheel
    /// scrolled the agent *behind* a full-screen pager, and a click was forwarded
    /// to it (which is what made claude start its own selection under the pager).
    ///
    /// Answered from each pager's `last_content_area`, the rect the renderer
    /// actually drew it into — the same source of truth `PagerView::hit_test` uses,
    /// so "which pager did I click" and "which character did I click" can't
    /// disagree. Content rect, not the whole box: a press on the border or the
    /// title starts no selection.
    ///
    /// Checked in paint order (topmost first). A slot holding a pager that is not
    /// currently drawn would carry a stale rect; in practice a pager is `take`n out
    /// of its slot when it stops being drawn (closed, stashed on tab switch, split
    /// closed), so an occupied slot is a drawn slot.
    pub(super) fn pager_slot_at(&self, col: u16, row: u16) -> Option<PagerSlot> {
        let covers = |v: &PagerView| {
            let a = v.last_content_area.get();
            a.width > 0
                && a.height > 0
                && col >= a.x
                && row >= a.y
                && col < a.x.saturating_add(a.width)
                && row < a.y.saturating_add(a.height)
        };
        // A full-frame modal paints last, so it wins wherever it covers.
        if let Some(v) = self.view.project().pager.as_ref()
            && matches!(v.mount, crate::ui::pager::Mount::Overlay)
            && covers(v)
        {
            return Some(PagerSlot::Modal);
        }
        if let Some(v) = self
            .view
            .project()
            .scroll_pager
            .as_ref()
            .filter(|v| covers(v))
        {
            let _ = v;
            return Some(PagerSlot::Scrollback);
        }
        if let Some(v) = self
            .view
            .project()
            .pager_right
            .as_ref()
            .or(self.view.project().right_pager.as_ref())
            .filter(|v| covers(v))
        {
            let _ = v;
            return Some(PagerSlot::Right);
        }
        if let Some(v) = self.view.project().pager.as_ref().filter(|v| covers(v)) {
            let _ = v;
            return Some(PagerSlot::Top);
        }
        None
    }

    /// Scroll the pager in `slot` by `delta` lines. Targets the slot the pointer is
    /// over, not the focused one, so the wheel scrolls what you are looking at.
    pub(super) fn scroll_pager_in_slot(&mut self, slot: PagerSlot, delta: i32) {
        self.touch_worktree_list();
        let viewport = self.pager_viewport();
        // A wheel-down that can't move in a `^a v` scrollback exits it, the same as
        // the keyboard's `j` — see `exit_scrollback_past_the_end`. Decided against
        // THIS slot rather than the focused pager: the wheel follows the pointer, so
        // the view under it is the one that gets to close.
        let exit_scrollback = self.pager_in_slot_mut(slot).is_some_and(|view| {
            // It has yet to go to the place to scroll from.
            if view.holds_keys() {
                return false;
            }
            // Prefer the height the renderer recorded for THIS pager; `pager_viewport`
            // reports the focused one, which is a different box when the pointer is
            // over the other column.
            let h = view.last_viewport_h.get();
            let h = if h >= 2 { h } else { viewport };
            let is_scrollback = view.pane_scroll;
            let moved = motion::scrolled_down(view, delta, h);
            is_scrollback && delta > 0 && !moved
        });
        if exit_scrollback {
            self.close_pane_scroll_pager();
        }
    }

    /// Decide which pager slot owns input — the single source of truth shared by
    /// [`Self::active_pager_ref`] and the `active_pager_mut!` macro. A flat
    /// priority ladder: a full-frame modal first, then the focused region (right
    /// column / bottom-pane scrollback), else the shared top pager.
    pub(super) fn active_pager_slot(&self) -> PagerSlot {
        if self.modal_pager_open() {
            PagerSlot::Modal
        } else if !self.state.pane_focused() && self.focused_side() == state::Side::Right {
            PagerSlot::Right
        } else if self.state.pane_focused() && self.view.project().scroll_pager.is_some() {
            PagerSlot::Scrollback
        } else {
            PagerSlot::Top
        }
    }

    /// Take (remove + return) the pager that currently owns input — the same
    /// slot [`Self::active_pager_ref`] reads. Used by the `q`/Esc close path to
    /// move the focused pager into history without disturbing the OTHER column's
    /// pager (a hardcoded `view.pager.take()` would evict `a`'s pager while
    /// closing `b`'s — both columns went dark).
    pub(super) fn take_active_pager(&mut self) -> Option<PagerView> {
        match self.active_pager_slot() {
            PagerSlot::Modal | PagerSlot::Top => self.view.project_mut().pager.take(),
            PagerSlot::Scrollback => self.view.project_mut().scroll_pager.take(),
            PagerSlot::Right => self
                .view
                .project_mut()
                .pager_right
                .take()
                .or_else(|| self.view.project_mut().right_pager.take()),
        }
    }

    /// A full-frame modal pager (grep / git-view / help / `;cmd` output) is open
    /// in the shared slot — it owns input regardless of which column is focused.
    pub(super) fn modal_pager_open(&self) -> bool {
        matches!(
            self.view.project().pager.as_ref().map(|v| v.mount),
            Some(crate::ui::pager::Mount::Overlay)
        )
    }

    pub fn edit_in_pane(&mut self) -> Vec<Effect> {
        // Edit the FOCUSED column's cursor file. From the right commander the
        // editor opens INSIDE `b` (its own `top_overlay_right` slot), so it
        // coexists with a `V`/`D` already open in `a` instead of evicting it.
        let Some(row) = self.state.cur().rows.get(self.state.cur().cursor.index) else {
            return Vec::new();
        };
        let path = row.path.clone();
        if row.kind == EntryKind::Dir
            || (row.kind == EntryKind::Symlink && crate::fs::target_is_dir(&path))
        {
            self.state.flash_error("V: cannot edit a directory");
            return Vec::new();
        }
        // A member has no bytes on disk yet, so it is extracted first and the
        // editor opens on the extracted copy.
        if self.state.mounts.holds_member(&path) {
            return self.open_member(
                &path,
                crate::app::archive_ops::MaterializeThen::Edit { in_pane: true },
            );
        }
        self.edit_path_in_pane(&path);
        Vec::new()
    }

    /// Open `$VISUAL`/`$EDITOR` on `path` in the top overlay, the bottom pane
    /// left in view, as `V` does. A missing editor is flashed.
    pub(super) fn edit_path_in_pane(&mut self, path: &std::path::Path) {
        let argv = shell::resolve_editor();
        if argv.is_empty() {
            self.state.flash_error("no $VISUAL or $EDITOR set");
            return;
        }
        let cmd = format!(
            "{} {}",
            argv.join(" "),
            shell::shell_quote(&path.display().to_string()),
        );
        self.spawn_top_overlay(&cmd, path);
    }

    /// `D` — open the cursor file in spyc's in-app pager mounted in
    /// the top-pane slot, so the bottom pane (claude / zsh / etc.)
    /// stays visible. Mirror of `edit_in_pane` for the read path.
    /// Common workflow: `D` on a doc, `^a-j` into claude, work,
    /// `^a-k` back to scroll.
    ///
    /// It opens the in-app pager, and `$PAGER` in a pty top overlay only for a
    /// file past `MAX_PAGER_BYTES` (`plan_display_in_pane`). The in-app pager is
    /// more capable on every axis we care about (search, jump, syntax
    /// highlighting, range yank, markdown render, hex dump for binaries), and
    /// mounts at `Mount::TopPane`.
    pub fn display_in_pane(&mut self) -> Vec<Effect> {
        // Page the FOCUSED column's cursor file. From the right commander the
        // pager opens INSIDE `b` (its own `pager_right` slot), coexisting with a
        // `V`/`D` already open in `a` instead of evicting it.
        let Some(row) = self.state.cur().rows.get(self.state.cur().cursor.index) else {
            return Vec::new();
        };
        let path = row.path.clone();
        if row.kind == EntryKind::Dir
            || (row.kind == EntryKind::Symlink && crate::fs::target_is_dir(&path))
        {
            self.state.flash_error("D: cannot page a directory");
            return Vec::new();
        }
        // A member has no bytes on disk yet, so it is extracted first and
        // paged from the extracted copy.
        if self.state.mounts.holds_member(&path) {
            return self.open_member(
                &path,
                crate::app::archive_ops::MaterializeThen::OpenPager(PagerDest::TopPane),
            );
        }
        self.plan_display_in_pane(&path)
            .map(Effect::FileOp)
            .into_iter()
            .collect()
    }

    /// `D` on `path`, a file on disk: the in-app pager in the focused column's
    /// top pane, or `$PAGER` in the top overlay for a file past
    /// `MAX_PAGER_BYTES`, since `less` streams from disk while the in-app
    /// pager holds what it shows in memory. A special file
    /// comes back as the off-thread read to run.
    pub(super) fn plan_display_in_pane(&mut self, path: &Path) -> Option<FileOp> {
        let file_size = std::fs::metadata(path).map_or(0, |m| m.len());
        // A char device reports length 0, so it never lands here. `$PAGER`
        // takes a pty, which in a project out of view would wait unseen; the
        // in-app pager shows the file's first lines there instead.
        if file_size > loading::Limits::current().bytes && !self.state.in_background {
            self.spawn_pager_overlay_for_path(path);
            return None;
        }
        // With a vertical split open, `D`'s pager renders inside the focused
        // column (the carve scopes `top_unit` to it), so wrap to that column's
        // width — not the full terminal, or the markdown overflows the narrow
        // column. (`None` = full width, used when there's no split.)
        let wrap = self.state.active_project().vsplit.and_then(|v| {
            let (term_w, _) = self.view.term_size;
            super::vsplit::vsplit_column_widths(term_w, v.width_pct).map(
                |(left_w, right_w)| match v.focus {
                    state::Side::Left => left_w,
                    state::Side::Right => right_w,
                },
            )
        });
        // Regular file → built + mounted inline (no thread/flicker); a special
        // file → read off-thread so a blocking device can't freeze the input
        // thread.
        self.plan_pager_open(path, wrap, PagerDest::TopPane)
    }

    /// Load a one-shot preview of the file under the cursor into the right
    /// column of a vertical split (`view.right_pager`, `Mount::RightPane`).
    /// Mirrors `display_in_pane`'s dir/size checks; a directory or oversized
    /// file leaves the right region blank (the split still opens). It is
    /// re-rendered when the file changes on disk (`preview_ops.rs`).
    /// The path under the cursor if it's previewable in the right split — a
    /// readable file, **not** a directory (huge files page truncated). `None`
    /// for a directory (or no row); the caller flashes the warning.
    pub(super) fn previewable_cursor_path(&self) -> Option<std::path::PathBuf> {
        let col = self.state.cur();
        let row = col.rows.get(col.cursor.index)?;
        let path = row.path.clone();
        let is_dir = row.kind == EntryKind::Dir
            || (row.kind == EntryKind::Symlink && crate::fs::target_is_dir(&path));
        (!is_dir).then_some(path)
    }

    /// Load `path` into the right-split preview slot (`Mount::RightPane`),
    /// wrapping markdown to the right column's width (not the full terminal,
    /// or long lines overflow the narrow column). Caller has already checked
    /// `previewable_cursor_path`. Returns `true` iff the file loaded and the
    /// slot was (re)assigned; on a read/render failure `build_pager_view_for_file`
    /// flashes the error, this leaves any existing preview untouched, and it
    /// returns `false` — so callers can avoid announcing a file they didn't
    /// actually show, or restoring a split that never gained content.
    pub(super) fn load_right_preview(&mut self, path: &std::path::Path) -> bool {
        let wrap = self.right_preview_body_width();
        if let Some(mut view) = self.build_pager_view_for_file(path, Some(wrap)) {
            view.mount = crate::ui::pager::Mount::RightPane;
            view.no_history = true;
            self.view.project_mut().right_pager = Some(view);
            true
        } else {
            false
        }
    }

    /// Build a `PagerView` from a file on disk. Handles text (with
    /// markdown rendering / syntax highlighting / truncation banner
    /// for big files) and binary (hex dump). Flashes a read error
    /// and returns `None` on failure. The returned view has
    /// `mount = Overlay` (the default); callers override for
    /// `TopPane` / `LowerPane` mounts. Extracted from the old
    /// inline body of `ActivateIntent::Display` so both `Enter` /
    /// `d` (overlay) and `D` (top pane) share the same loading
    /// path.
    ///
    /// A large file comes back as a view that a worker fills (`loading`).
    ///
    /// The heavy load+render is the pure free fn [`build_pager_view`] (no
    /// `&mut self`), so the live-reload worker (`preview_ops`) can run it
    /// off-thread; this method adds the `&mut self` glue — flash on error,
    /// and the per-file scroll-position restore — that only makes sense on
    /// the main thread.
    pub fn build_pager_view_for_file(
        &mut self,
        path: &Path,
        wrap_width: Option<u16>,
    ) -> Option<PagerView> {
        let open_as_rendered = self.state.active_project().config.markdown.open_as_rendered;
        let other_side = loading::opens_on_its_other_side(path, open_as_rendered);
        let key = PagerPositions::key(path);
        let saved = self.view.pager_positions.get_by(&key);
        match self.view_of_file(path, wrap_width, other_side) {
            Ok(mut view) if view.loading.is_some() => {
                view.position_key = Some(key);
                if let Some(saved) = saved {
                    view.open_at(usize::try_from(saved).unwrap_or(usize::MAX));
                }
                Some(view)
            }
            Ok(mut view) => {
                // Restore the scroll position from the previous visit (if any).
                if let Some(saved) = saved {
                    let last = view.lines.len().saturating_sub(1);
                    view.scroll = usize::try_from(saved).unwrap_or(usize::MAX).min(last);
                    // Then clamp to the document END for the viewport, not just
                    // the last line — a saved row near the bottom (e.g. from a
                    // taller/wider column) would otherwise sit at the viewport
                    // TOP with everything below EOF blank. Uses the last rendered
                    // height (or a 40-row guess on the first frame). Keeps EOF
                    // pinned to the bottom so the last page fills the view.
                    view.clamp_scroll_auto();
                }
                Some(view)
            }
            Err(e) => {
                self.state.flash_error(e);
                None
            }
        }
    }

    /// The view of the file at `path`, at its top: read here if it is small,
    /// else filled by a worker.
    pub(super) fn view_of_file(
        &mut self,
        path: &Path,
        wrap_width: Option<u16>,
        other_side: bool,
    ) -> Result<PagerView, String> {
        let file = std::fs::metadata(path)
            .ok()
            .filter(std::fs::Metadata::is_file);
        let mut view = match file {
            Some(file) if file.len() > loading::READ_BEHIND => {
                let mut view = self.view_loading(path, wrap_width, other_side, false);
                view.file = Stamp::of(&file);
                view
            }
            _ => build_pager_view_on(path, &self.view.theme, other_side, wrap_width)?,
        };
        view.tab_width = self.state.active_project().config.pager.tab_width;
        Ok(view)
    }

    /// An `Effect::OpenImage` for `path` when it's an image spyc can decode.
    ///
    /// Detection is by magic bytes, not extension: a screenshot saved without a
    /// suffix is still an image, and a `.png` holding text is not. Callers put
    /// this ahead of their normal open so an image lands in the full-screen
    /// overlay rather than a hex dump.
    pub(crate) fn plan_image_open(&self, path: &Path) -> Option<Effect> {
        if !crate::fs::ops::is_decodable_image(path) {
            return None;
        }
        let (cols, rows) = self.view.term_size;
        Some(Effect::OpenImage(crate::app::image_ops::ImageOpenOp {
            path: path.to_path_buf(),
            cols,
            // Leave the footer row to the overlay's verb hints.
            rows: rows.saturating_sub(1),
        }))
    }

    /// Plan opening `path` in a pager at `dest`, off-loading the read of a
    /// *non-regular* file (char/block device, …) onto the file-op worker so a
    /// blocking read can't freeze the input thread. Returns:
    ///
    /// * `None` — `path` is a regular file (the common case): its view was
    ///   installed **inline**, here. A small one is read synchronously (no
    ///   thread spawn, no one-frame "computing" flicker, an immediate read
    ///   error flashes), a large one behind its view (`loading`). A stat
    ///   failure also counts as "regular" so a missing/typo'd path flashes its
    ///   real error now rather than after a worker round-trip.
    /// * `Some(op)` — `path` is non-regular: the caller runs `op` (a pure-side
    ///   caller wraps it in `Effect::FileOp`; the executor-layer `gF` caller
    ///   passes it to [`App::spawn_file_op`]). The worker reads it (sampling a
    ///   readable device, parking on a blocking one) and the drain installs the
    ///   result at `dest`.
    ///
    /// `fs::metadata` follows symlinks (a symlink to a device is non-regular),
    /// matching `build_pager_view`'s special-file guard.
    pub(crate) fn plan_pager_open(
        &mut self,
        path: &Path,
        wrap: Option<u16>,
        dest: PagerDest,
    ) -> Option<FileOp> {
        let is_regular = std::fs::metadata(path).map_or(true, |m| m.is_file());
        if is_regular {
            if let Some(view) = self.build_pager_view_for_file(path, wrap) {
                self.install_pager_at_dest(view, dest);
            }
            return None;
        }
        Some(FileOp::OpenSpecialFile {
            path: path.to_path_buf(),
            theme: self.view.theme.clone(),
            open_as_rendered: self.state.active_project().config.markdown.open_as_rendered,
            wrap,
            dest,
        })
    }

    /// Install an already-built `view` at `dest`. Shared by the inline regular
    /// path ([`Self::plan_pager_open`]) and the off-thread special-file drain
    /// ([`Self::apply_file_outcomes`]), so the mount + scroll handling can't
    /// drift between them.
    pub(crate) fn install_pager_at_dest(&mut self, mut view: PagerView, dest: PagerDest) {
        match dest {
            PagerDest::Overlay { scroll } => {
                // gF lands at its referenced line; Enter keeps the builder's
                // position (a regular file's restored scroll, or the top).
                if let Some(s) = scroll {
                    view.open_at(s);
                }
                self.set_pager(view);
            }
            PagerDest::TopPane => {
                view.mount = crate::ui::pager::Mount::TopPane;
                // A fresh open, not a page navigated away from → keep it out of
                // the `[b`/`]b` buffer history.
                view.no_history = true;
                self.install_top_pager(view);
            }
        }
    }
}

impl App {
    /// Pre-v1.5 `D` behaviour: spawn `\$PAGER` as a top overlay pty.
    /// Now used only as the huge-file fallback path from
    /// `plan_display_in_pane` — files past `MAX_PAGER_BYTES` benefit from
    /// `less`'s stream-from-disk over our in-memory pager.
    pub fn spawn_pager_overlay_for_path(&mut self, path: &Path) {
        let argv = shell::resolve_pager();
        if argv.is_empty() {
            self.state.flash_error("no $PAGER set");
            return;
        }
        let cmd = format!("{} {}", argv.join(" "), file_view::quoted_for_pager(path));
        self.spawn_top_overlay(&cmd, path);
    }
}
