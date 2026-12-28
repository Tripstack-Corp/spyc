//! Rendering: frame-layout computation and the top-level `render` pass.
//!
//! This is the `render` module root. It owns the frame lifecycle — layout
//! (`compute_layout`), the `render` entry point, and the pre-draw settle
//! (`prepare_frame` / `prepare_panes` / `settle_list_grid`) — and delegates
//! the painting itself to child modules:
//!   - `inner`    — the main draw pass (`render_inner`)
//!   - `chrome`   — pane status-line, status-bar header, list-rows cache
//!   - `overlays` — harpoon menu + activity (`A`) monitor
//!
//! These are `impl App` methods living in child modules, so they read App's
//! private state directly via the descendant-module rule — no field is made
//! `pub`. Only the two entry points the run loop calls (`render` and the
//! `compute_layout` associated fn) are `pub`; the render-internal helpers are
//! `pub(super)` (visible across the `render` module group, nowhere else).
//! `FrameLayout` stays in `app` because callers on both sides of the split
//! construct and read it.

use ratatui::Frame;

#[cfg(test)]
use crate::config::StatusPosition;
use crate::spyc_debug;
use crate::ui::list_view::{Row, gutter};

use super::{App, FrameLayout, state};

mod activity_hud;
pub(super) mod agent_hud;
pub(super) mod chrome;
#[cfg(test)]
mod dim_tests;
#[cfg(test)]
mod divider_tests;
#[cfg(test)]
mod grid_settle_tests;
mod inner;
mod layout;
pub(super) mod overlays;
#[cfg(test)]
mod tiny_terminal_tests;
mod view_keys;

/// What to do with the top overlay when its child has (or hasn't) exited.
/// Editor/pager overlays auto-close; command overlays hold for a dismiss key.
#[derive(Debug, PartialEq, Eq)]
enum OverlayExit {
    /// Child still running, or the exit frame is already being held — no change.
    Hold,
    /// Interactive overlay (editor / pager) exited — tear it down immediately.
    AutoClose,
    /// Command overlay exited — hold the "[process exited]" frame for a keypress.
    AwaitDismiss,
}

/// Pure dismissal policy for a top overlay (see [`OverlayExit`]). Extracted so
/// the editor-vs-command rule is unit-tested without spawning a pty.
const fn overlay_exit(closed: bool, awaiting: bool, auto_dismiss: bool) -> OverlayExit {
    if !closed || awaiting {
        OverlayExit::Hold
    } else if auto_dismiss {
        OverlayExit::AutoClose
    } else {
        OverlayExit::AwaitDismiss
    }
}

#[cfg(test)]
thread_local! {
    static BUILD_ROWS_CALLS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Count how many times `settle_list_grid` rebuilds all `Row`s while `f` runs.
#[cfg(test)]
pub(super) fn build_rows_calls_during(f: impl FnOnce()) -> usize {
    BUILD_ROWS_CALLS.with(|n| n.set(0));
    f();
    BUILD_ROWS_CALLS.with(std::cell::Cell::get)
}

impl App {
    /// Carve a single-column [`FrameLayout`] into a left/right vertical split.
    /// Pure geometry (no `self`, no IO) — unit-tested without a TUI, the
    /// `route.rs`/`focus.rs` template. Returns the layout **unchanged** when
    /// the frame is too narrow to host two usable columns (single-column
    /// fallback for that frame — never builds a 0/1-col rect). `TopOnly`
    /// splits only the list region (the PTY pane stays full-width below);
    /// `FullHeight` runs the divider the full frame height and clamps the
    /// left-column chrome — including the PTY pane — to the left width.
    pub fn carve_vsplit(
        layout: FrameLayout,
        vsplit: state::VSplit,
        area: ratatui::layout::Rect,
        // The column hosting an open V/D overlay/pager, if any. `top_unit`
        // (the overlay region) scopes to it so the overlay stays in the column
        // it opened from even when `^a l`/`^a h` moves focus to the other one.
        // `None` (no overlay) leaves `top_unit` on the focused column — unused
        // then, since nothing paints into it.
        overlay_side: Option<state::Side>,
    ) -> FrameLayout {
        use ratatui::layout::Rect;
        // Column widths come from the shared, clamped helper (same source as
        // the markdown wrap widths, so they can't drift). `None` = too narrow
        // for two usable columns → stay single-column this frame.
        let w = area.width;
        let Some((left_w, right_w)) = super::vsplit::vsplit_column_widths(w, vsplit.width_pct)
        else {
            return layout;
        };
        let vdiv_x = area.x + left_w; // 1 column for the vertical divider
        let right_x = vdiv_x + 1;
        let mut out = layout;
        match vsplit.mode {
            state::VsplitMode::TopOnly => {
                // Split the list region into left | divider | right. Both
                // columns and the divider span exactly the left list's height,
                // so they end on the same row — the prompt/arming row stays
                // reserved as the spyc unit's shared lowest line BELOW both
                // columns, keeping them symmetrical. That row keeps its full
                // frame width: nothing renders beside it (the columns end above
                // it), and a flash / `:` command line / chord hint is global,
                // not column-scoped — clamping it to the left column truncated
                // flash messages (e.g. a long worktree path) at the divider.
                let list = out.list;
                out.list = Rect {
                    width: left_w,
                    ..list
                };
                let height = list.height;
                out.vdivider = Some(Rect {
                    x: vdiv_x,
                    y: list.y,
                    width: 1,
                    height,
                });
                let right_rect = Rect {
                    x: right_x,
                    y: list.y,
                    width: right_w,
                    height,
                };
                out.right = Some(right_rect);
                // The V/D overlay + TopPane-pager region (`top_unit`) follows the
                // focused column, so a V/D opens *inside* that column. It sits
                // BELOW the shared status row (occupying the column's list
                // region, mirroring `right`), so the top status bar stays
                // visible whichever column a V/D is open in. The other column
                // keeps rendering its list/preview beside it.
                let left_rect = Rect {
                    x: area.x,
                    y: list.y,
                    width: left_w,
                    height,
                };
                out.top_unit = match overlay_side.unwrap_or(vsplit.focus) {
                    state::Side::Left => left_rect,
                    state::Side::Right => right_rect,
                };
            }
            state::VsplitMode::FullHeight => {
                // Divider runs the full frame height; clamp every left-column
                // rect (they all start at `area.x`) to `left_w`, including the
                // PTY pane — that's what confines the pane under the left
                // column. The right column spans the whole frame height.
                out.status.width = out.status.width.min(left_w);
                out.list.width = out.list.width.min(left_w);
                out.prompt.width = out.prompt.width.min(left_w);
                out.top_unit.width = out.top_unit.width.min(left_w);
                if let Some(p) = out.pane.as_mut() {
                    p.width = p.width.min(left_w);
                }
                if let Some(d) = out.divider.as_mut() {
                    d.width = d.width.min(left_w);
                }
                out.vdivider = Some(Rect {
                    x: vdiv_x,
                    y: area.y,
                    width: 1,
                    height: area.height,
                });
                out.right = Some(Rect {
                    x: right_x,
                    y: area.y,
                    width: right_w,
                    height: area.height,
                });
            }
        }
        out
    }

    /// Draw a full frame. Thin wrapper so the activity (`A`) monitor renders
    /// LAST and unconditionally — visible over the `$EDITOR` / `;cmd` overlay
    /// / top-pager paths too, which `return` early from `render_inner`
    /// (BUGS.md: "`A` monitoring should be omnipresent").
    pub fn render(&mut self, frame: &mut Frame) {
        self.render_once(frame);
        // A pager opened at its tail before it was ever drawn learned its
        // height from this pass: put the tail where that height fits it and
        // draw the frame again, so no frame shows the 40-row guess and `j`/`k`
        // move one line from what's on screen.
        if self.settle_pager_tails() {
            frame.buffer_mut().reset();
            self.render_once(frame);
        }
    }

    /// Settle what a frame settles without writing one, for a key taken before
    /// the next is drawn. Nothing reaches the terminal, and the buffer is left
    /// as [`ratatui::Terminal::draw`] expects to find it.
    pub(super) fn settle_unseen_frame(&mut self, terminal: &mut crate::Tui) {
        if !self.has_terminal() {
            return;
        }
        self.render(&mut terminal.get_frame());
        terminal.current_buffer_mut().reset();
    }

    /// Settle every pager of the project in view still owed its tail
    /// (`pending_scroll_to_bottom`) once a frame has measured it. Whether any
    /// moved.
    fn settle_pager_tails(&mut self) -> bool {
        let pv = self.view.project_mut();
        let mut settled = false;
        let pagers = [
            pv.pager.as_mut(),
            pv.right_pager.as_mut(),
            pv.pager_right.as_mut(),
            pv.scroll_pager.as_mut(),
        ];
        for view in pagers.into_iter().flatten() {
            let h = view.last_viewport_h.get();
            if view.pending_scroll_to_bottom.get() && h > 0 {
                view.settle_tail(h);
                settled = true;
            }
        }
        settled
    }

    /// One pass of [`Self::render`].
    fn render_once(&mut self, frame: &mut Frame) {
        // A terminal squeezed below a usable size gets one line and nothing
        // else: no layout, no pane resize, until it grows again (#1874).
        if !layout::frame_fits(frame.area()) {
            self.forget_drawn_rows();
            self.render_too_small(frame);
            return;
        }
        // Settle the frame's derived state (layout + the list rows/grid) BEFORE
        // drawing, so the draw path itself performs no domain/view transitions.
        let layout = self.prepare_frame(frame.area());
        self.forget_drawn_rows();
        // The two structural rules a centred popup border could land on (and so
        // visually merge with): the horizontal pane divider and the vertical
        // split separator. Captured before `layout` is consumed by render_inner.
        let h_divider_row = layout.divider.map(|r| r.y);
        let v_divider_col = layout.vdivider.map(|r| r.x);
        self.render_inner(frame, layout);
        let frame_area = frame.area();
        // which-key chord-hint popup — over the content but under the always-on
        // activity HUD (different corners; the HUD wins any overlap).
        self.render_chord_hint(frame, frame_area, h_divider_row, v_divider_col);
        self.render_activity_hud(frame, frame_area);
        // Visual bell: the spice-heat gradient border pulse over the outer
        // ring, above the chrome + HUD (an attention flash), below the mermaid
        // image. A no-op unless a flash is live (only armed on a transition).
        self.render_visual_bell(frame, frame_area);
        // First-launch status-hooks consent — a centred modal pop-up drawn over
        // everything (chrome + HUD), so an auto-fired ask can't be mistaken for a
        // frozen pane while the user's eyes are on the agent. Also draws a
        // project's startup-tab consent. No-op unless one of them is active.
        self.render_hook_consent_popup(frame, h_divider_row, v_divider_col);
        // Full-screen mermaid image overlay (the `i` key) — drawn last so it
        // sits on top of everything, including the HUD.
        self.render_image_overlay(frame, frame_area);
    }

    /// Drop the rows the last frame recorded for the mouse. Chrome rows are
    /// re-recorded every frame by `draw_chrome_line`. Clearing here (not on
    /// read) means a row that stops being drawn — the status bar yields its row
    /// to the prompt when the pane is zoomed, the divider vanishes with the
    /// pane, the whole frame shrinks to the too-small line — leaves no stale
    /// rect behind for the mouse to hit-test against, which is the trap
    /// `pager_slot_at` documents for pager rects.
    fn forget_drawn_rows(&self) {
        self.view.chrome_rows.borrow_mut().clear();
        self.view.status_row.borrow_mut().take();
        self.view.held_chords.borrow_mut().clear();
        self.view.tasks_indicator.borrow_mut().take();
        self.view.confirm_choices.borrow_mut().clear();
    }

    /// The frame's geometry for `area` — **the single source of truth**.
    ///
    /// `&self` and side-effect-free, so anything that needs to know where a rect
    /// is can ask, rather than reassembling the pipeline and getting a subtly
    /// different answer. `prepare_frame` calls this and then settles render state;
    /// `App::handle_mouse` calls it to hit-test the pointer.
    ///
    /// It exists because the mouse *did* reassemble it, and got three things
    /// wrong: it omitted `pane_hidden`, used the raw `pane_height_pct` instead of
    /// `effective_pane_pct()` (so `^a z` zoom was invisible), and never called
    /// `carve_vsplit` — which meant `layout.right`/`vdivider` were permanently
    /// `None` there and the whole right column hit-tested as the left one. Any
    /// future consumer would have had the same three chances to diverge.
    pub(crate) fn frame_layout(&self, area: ratatui::layout::Rect) -> FrameLayout {
        if let Some(held) = self.held_drag_layout(area) {
            return held;
        }
        // `pane_hidden` makes the toggle act like "no pane" for layout
        // purposes — the file list reclaims the full middle region; the pty
        // stays alive in `pane_tabs`, just no rect for it this frame.
        let pane_open = self.runtime.project().pane_tabs.is_some()
            && !self.state.active_project().pane.pane_hidden;
        let mut layout = self.split_layout(area, pane_open, self.view.project().overlay_column);
        // Grow the prompt upward to fit a long, wrapped command line (runs after
        // the carve so it uses the final, possibly column-scoped, prompt width).
        if let Some(rect) = layout.pane {
            let parts = crate::ui::agent_hud::partition(rect, self.active_strip());
            layout.pane = Some(parts.child);
            layout.agent_hud = parts.strip;
        }
        self.grow_prompt_for_wrap(&mut layout, area);
        layout
    }

    /// The project's regions in `area`, its zoom and its split taken in, with
    /// a pane if `pane_open` and the overlay in `overlay_side`'s column. The
    /// pane is whole here: a tab's strip comes off it last ([`Self::fit_tabs`]).
    ///   - No pane: status (top row), list (middle), prompt (bottom row).
    ///   - With pane: status (top row of the top *pane*), list (rest of
    ///     top pane), divider row, pane, prompt (bottom row).
    pub(in crate::app) fn split_layout(
        &self,
        area: ratatui::layout::Rect,
        pane_open: bool,
        overlay_side: Option<state::Side>,
    ) -> FrameLayout {
        let layout = Self::compute_layout(
            area,
            pane_open,
            self.effective_pane_pct(),
            self.state.active_project().config.layout.status_position,
        );
        // Carve the single-column layout into a left/right split when one is
        // open AND no zoom is active — a `^a z` zoom fills one region full-screen
        // and takes precedence over the split (otherwise the zoomed pane would
        // be clamped to the left column). The split state is kept, so un-zoom
        // restores it.
        match self.state.active_project().vsplit {
            Some(vsplit) if self.state.active_project().pane.zoom == state::ZoomTarget::None => {
                Self::carve_vsplit(layout, vsplit, area, overlay_side)
            }
            _ => layout,
        }
    }

    /// Pre-draw pass: compute the frame layout and settle the derived list
    /// state (rows cache + the `view_top`↔grid stabilization) before any
    /// drawing, so `render_inner` draws from already-settled state. Returns
    /// the layout the draw reuses (computed once). The list settle runs only
    /// on the file-list path — when a top-overlay owns the screen the list
    /// isn't drawn and its derived state isn't consulted, matching
    /// `render_inner`'s overlay early-return.
    fn prepare_frame(&mut self, area: ratatui::layout::Rect) -> FrameLayout {
        let layout = self.frame_layout(area);
        if self.runtime.project().top_overlay.is_none() {
            self.settle_list_grid(&layout);
        }
        if layout.pane.is_some() {
            self.fit_tabs(area);
        }
        self.prepare_claimers();
        self.prepare_panes(&layout);
        self.show_outlines_as_asked();
        layout
    }

    /// While a prompt is open, expand `layout.prompt` upward so a command line
    /// too wide for one row **wraps** across multiple rows instead of being
    /// truncated at the edge. The extra rows are drawn over the bottom of the
    /// list/pane — transient, only while typing — so no other rect is resized.
    /// Capped at half the frame and never grows over the top status/header row.
    /// The wrapped height comes from the same `PromptLine` the draw renders, so
    /// the reserved rows match the drawn rows exactly.
    fn grow_prompt_for_wrap(&self, layout: &mut FrameLayout, area: ratatui::layout::Rect) {
        let crate::app::Mode::Prompting(p) = &self.state.mode else {
            return;
        };
        if layout.prompt.width == 0 || layout.prompt.height == 0 {
            return;
        }
        let pl = p.line(&self.view.theme);
        let cap = (area.height / 2).max(1);
        let lines = pl.line_count(layout.prompt.width).min(cap);
        if lines <= layout.prompt.height {
            return;
        }
        let bottom = layout.prompt.y + layout.prompt.height;
        let min_y = area.y.saturating_add(1); // keep the top row (status/header)
        let new_y = bottom.saturating_sub(lines).max(min_y);
        layout.prompt.y = new_y;
        layout.prompt.height = bottom.saturating_sub(new_y);
    }

    /// Settle the Runtime-owned pane/overlay state for this frame BEFORE the
    /// draw: resize the overlays to their laid-out rects, drain pending
    /// output, clear the per-pane `output_dirty`, flag overlay dismissal, and
    /// run the LowerPane pager's first-frame scroll snap. Kept out of
    /// `render_inner` so the draw path performs no mutations.
    ///
    /// Behaviour-equivalent to the old in-draw calls: `prepare_frame` runs
    /// immediately before `render_inner` with nothing between them, so the
    /// resize → drain → (clear/snap) → draw ordering each branch relied on is
    /// preserved. The conditions mirror `render_inner`'s branches — the bottom
    /// pane's drain is uniform across all of them; `output_dirty` is cleared only on the non-overlay draw
    /// paths (the overlay path leaves it set); the snap is the LowerPane,
    /// not-in-help, pending-only case. Uses `drain_all` only — never
    /// `clear_wake`, which stays owned by the pre-recv loop scan (the
    /// lost-wakeup CAS hazard). `drain_all` and the overlays' `catch_up` keep
    /// a generation of their own, so the loop's `drain_output` still sees
    /// output a frame saw first and takes the program's reports in it.
    fn prepare_panes(&mut self, layout: &FrameLayout) {
        if self.view.pane_selection_snapshot.is_some()
            && (!crate::mouse_capture_is_on() || self.pane_drag_screen(layout.pane).is_none())
        {
            self.clear_pane_selection();
        }
        let overlay_active = self.runtime.project().top_overlay.is_some();

        // Top overlay (`;cmd`/`V`/`D`): resize to the spyc area, drain, and
        // flag dismissal once the child exits.
        let overlay_closed = if let Some(overlay) = self.runtime.project_mut().top_overlay.as_mut()
        {
            // Resize to the region the overlay actually paints (`top_unit`),
            // so the pty's row count matches what render_inner draws under
            // both status positions.
            let h = layout.top_unit.height;
            let w = layout.top_unit.width;
            let _ = overlay.resize(h, w);
            overlay.catch_up();
            overlay.is_closed()
        } else {
            false
        };
        match overlay_exit(
            overlay_closed,
            self.view.project().overlay_awaiting_dismiss,
            self.view.project().overlay_auto_dismiss,
        ) {
            OverlayExit::Hold => {}
            OverlayExit::AutoClose => {
                // Interactive overlay (editor / pager): no output to read, so
                // return to spyc immediately rather than holding a "press any
                // key" frame. `recompute_focus` at the next loop top drops the
                // stale `Overlay` focus; this frame already redraws without it.
                self.runtime.project_mut().top_overlay = None;
                self.view.project_mut().overlay_auto_dismiss = false;
                self.view.project_mut().overlay_column = None;
                self.view.needs_full_repaint = true;
            }
            OverlayExit::AwaitDismiss => {
                self.view.project_mut().overlay_awaiting_dismiss = true;
            }
        }

        // Right-column overlay (`b`'s `V` / `D`-on-a-huge-file): resize to its
        // column rect (`layout.right`, where `render_right_split` paints it),
        // drain, and auto-close on exit. It only ever holds an interactive
        // editor/pager (never a `;cmd`), so there's no await-dismiss frame — it
        // returns straight to the commander, the dual-overlay twin of the
        // `AutoClose` arm above.
        let right_overlay_closed =
            if let Some(overlay) = self.runtime.project_mut().top_overlay_right.as_mut() {
                if let Some(rect) = layout.right {
                    let _ = overlay.resize(rect.height, rect.width);
                }
                overlay.catch_up();
                overlay.is_closed()
            } else {
                false
            };
        if right_overlay_closed {
            self.runtime.project_mut().top_overlay_right = None;
            self.view.needs_full_repaint = true;
        }

        // Bottom pane: drain, sized by `fit_tabs` (uniform across the overlay,
        // TopPane-pager, and default draw paths). `output_dirty` is cleared
        // only on the non-overlay paths, matching `render_inner`.
        if let (Some(tabs), Some(_)) = (self.runtime.project_mut().pane_tabs.as_mut(), layout.pane)
        {
            tabs.drain_all();
            if !overlay_active {
                tabs.active_mut().output_dirty = false;
            }
            // Pick up any landed live-cwd + kick a stale refresh HERE (the
            // &mut settle point), so the active pane's status line can read
            // the cache purely in the draw — `cwd_for_pid` is an `lsof`
            // fork-exec that must never run on the render thread. Only the
            // active tab's cwd is shown (render_pane_status_line), so only it
            // is refreshed.
            tabs.active_tab_mut().refresh_live_cwd();
        }

        // Bottom-scrollback first-frame snap: the opener can't know the viewport
        // height, so it sets `pending_scroll_to_bottom` and the snap happens
        // here, before the draw — so the user never sees a jump frame.
        // `TranscriptStream::drain` re-arms the flag when its lines arrive
        // off-thread. Keyed only on the scrollback's presence + its rect, NOT on
        // which top region is up: `render_bottom_region` draws the scrollback
        // identically under the file list, a `D` TopPane pager, and a
        // `;cmd`/`$EDITOR` overlay, so the snap must fire in all three. (Gating
        // this on `!overlay_active` is what left the scrollback parked at the
        // top under an open editor — the draw and the snap have to agree on the
        // one fact "the bottom region is the scrollback", which is exactly
        // `scroll_pager.is_some()`.)
        if let Some(rect) = layout.pane
            && let Some(view) = self.view.project_mut().scroll_pager.as_mut()
            && view.pending_scroll_to_bottom.get()
        {
            view.settle_tail(rect.height);
        }
    }

    /// Column `a`'s display rows: the ones `view.cached_rows` holds.
    fn build_rows(&self) -> Vec<Row> {
        self.build_rows_for(&self.state.active_project().left)
    }

    /// Rebuild the list-rows cache and place each column on the page holding
    /// its cursor. Pure derived state: reads the listing/cursor + the list rect,
    /// writes `cached_rows`, the page caches, `grid_dims`, `page` and
    /// `cursor.view_top`. No drawing, no IO — extracted from the draw path so
    /// `render` stays mutation-free.
    fn settle_list_grid(&mut self, layout: &FrameLayout) {
        if self.view.project().cached_rows_gen != self.state.active_project().left.list_generation {
            #[cfg(test)]
            BUILD_ROWS_CALLS.with(|n| n.set(n.get() + 1));
            self.view.project_mut().cached_rows = self.build_rows();
            self.view.project_mut().cached_rows_gen =
                self.state.active_project().left.list_generation;
            self.view.project_mut().cached_picks_gen =
                self.state.active_project().left.picks_generation;
            self.state.active_project_mut().left.pick_dirty = super::state::PickDirty::Clean;
        } else if self.view.project().cached_picks_gen
            != self.state.active_project().left.picks_generation
        {
            let pv = self.view.project_mut();
            let left = &mut self.state.active_project_mut().left;
            sync_cached_picks(&mut pv.cached_rows, left);
            pv.cached_picks_gen = left.picks_generation;
        }
        self.note_project_in_view();
        for (side, rect) in [
            (state::Side::Left, Some(layout.list)),
            (state::Side::Right, layout.right),
        ] {
            self.settle_claim_marks(side);
            self.settle_claim_cell(side, rect);
        }
        // Disjoint field borrows: cached_rows (read) + pages/cached_grid_key
        // (write) on `view`, and `state.left` (write) — all distinct fields, so
        // this passes the borrow checker without an accessor that locks all of
        // `self`.
        let pv = self.view.project_mut();
        let left = &mut self.state.active_project_mut().left;
        let left_geom_gen = left.geometry_generation;
        settle_page(
            &pv.cached_rows,
            &mut pv.claim_cells[state::Side::Left as usize],
            left_geom_gen,
            left,
            layout.list,
            &mut pv.pages,
            &mut pv.cached_grid_key,
            &mut pv.cached_grid,
        );

        // The right column's second commander (`state.right`) settles the same
        // way against its own row cache, pages and grid key. No-op until `^s`
        // opens one.
        if self.state.active_project().right.is_some() {
            let (right_gen, right_picks_gen) = self
                .state
                .active_project()
                .right
                .as_ref()
                .map_or((u64::MAX, u64::MAX), |r| {
                    (r.list_generation, r.picks_generation)
                });
            if self.view.project().right_cached_rows_gen != right_gen
                && let Some(right) = self.state.active_project().right.as_ref()
            {
                #[cfg(test)]
                BUILD_ROWS_CALLS.with(|n| n.set(n.get() + 1));
                self.view.project_mut().right_cached_rows = self.build_rows_for(right);
                self.view.project_mut().right_cached_rows_gen = right_gen;
                self.view.project_mut().right_cached_picks_gen = right_picks_gen;
                if let Some(right) = self.state.active_project_mut().right.as_mut() {
                    right.pick_dirty = super::state::PickDirty::Clean;
                }
            } else if self.view.project().right_cached_picks_gen != right_picks_gen
                && let Some(right) = self.state.active_project_mut().right.as_mut()
            {
                let pv = self.view.project_mut();
                sync_cached_picks(&mut pv.right_cached_rows, right);
                pv.right_cached_picks_gen = right.picks_generation;
            }
            if let (Some(rect), Some(right)) =
                (layout.right, self.state.active_project_mut().right.as_mut())
            {
                let pv = self.view.project_mut();
                let right_geom_gen = right.geometry_generation;
                settle_page(
                    &pv.right_cached_rows,
                    &mut pv.claim_cells[state::Side::Right as usize],
                    right_geom_gen,
                    right,
                    rect,
                    &mut pv.right_pages,
                    &mut pv.right_cached_grid_key,
                    &mut pv.right_cached_grid,
                );
            }
        }
    }
}

/// Update `Row::picked` in place when only `commander.picks` changed, skipping
/// `build_rows_for`'s full `Vec<Row>` rebuild and `String` clones.
fn sync_cached_picks(cached: &mut [Row], commander: &mut state::Commander) {
    use super::state::PickDirty;
    let dirty = std::mem::take(&mut commander.pick_dirty);
    if cached.len() != commander.rows.len() {
        return;
    }
    let is_dir = commander.view == super::View::Dir;
    match dirty {
        PickDirty::Clean => {}
        PickDirty::One(idx) => {
            if let (Some(row), Some(rd)) = (cached.get_mut(idx), commander.rows.get(idx)) {
                row.picked = is_dir && commander.picks.contains(&rd.path);
            }
        }
        PickDirty::All => {
            for (row, rd) in cached.iter_mut().zip(&commander.rows) {
                row.picked = is_dir && commander.picks.contains(&rd.path);
            }
        }
    }
}

/// Put one commander column on the fixed page holding its cursor
/// ([`crate::ui::list_view::Pages`]), and record that page's grid and its
/// neighbours for PageDown / PageUp. A row's page depends only on the listing
/// and the list's size, never on where the view was before.
///
/// A page turned also settles whether the list has the claims' cell
/// (`app::claimed_files::cell`), as the names of another page move anyway.
///
/// Skips the work when nothing changed since the last frame (the
/// `cached_grid_key` guard), and skips `Pages::around` / `grid_at` whenever
/// the cursor stays on the already-settled page under unchanged geometry.
/// Pure derived state: mutates only the commander's `cursor.view_top` /
/// `grid_dims` / `page` and the caller's caches, no drawing or IO.
#[allow(clippy::too_many_arguments)]
fn settle_page(
    rows: &[Row],
    cell: &mut super::claimed_files::ClaimCell,
    geom_gen: u64,
    commander: &mut state::Commander,
    rect: ratatui::layout::Rect,
    pages: &mut crate::ui::list_view::Pages,
    cached_grid_key: &mut (u64, usize, usize, u16, u16, u16),
    cached_grid: &mut Option<crate::ui::list_view::Grid>,
) {
    let key = |c: &state::Commander, marker_w| {
        (
            geom_gen,
            c.cursor.view_top,
            c.cursor.index,
            rect.width,
            rect.height,
            marker_w,
        )
    };
    let mut marker_w = gutter(cell.is_on(), rect.width);
    if key(commander, marker_w) == *cached_grid_key && cached_grid.is_some() {
        return;
    }
    let (last_gen, last_top, _, last_w, last_h, last_mw) = *cached_grid_key;
    // Fast path: geometry, rect and marker width are unchanged and the cursor
    // stayed within the already-settled page. Reuse the cached Grid directly.
    if cached_grid.is_some()
        && last_gen == geom_gen
        && last_top == commander.cursor.view_top
        && last_w == rect.width
        && last_h == rect.height
        && last_mw == marker_w
        && (rows.is_empty()
            || (commander.cursor.index >= commander.page.start
                && commander.cursor.index < commander.page.end(rows.len())))
    {
        *cached_grid_key = key(commander, marker_w);
        return;
    }
    let index = commander.cursor.index;
    let mut page = pages.around(rows, marker_w, rect, geom_gen, index);
    if cell.is_changing() && last_gen == geom_gen && page.start != last_top {
        // The pages are cut anew with the claims' cell or without, and the one
        // that then holds the cursor may be the last one again, or one further
        // on. The cell stays as it is then, until the next change.
        let changed_w = gutter(!cell.is_on(), rect.width);
        let mut recut = crate::ui::list_view::Pages::default();
        let changed = recut.around(rows, changed_w, rect, geom_gen, index);
        if changed.can_stand_for(&page, &commander.page, rows.len()) {
            cell.change();
            (marker_w, page, *pages) = (changed_w, changed, recut);
        }
    }
    commander.cursor.view_top = page.start;
    commander.page = page;
    let grid = crate::ui::list_view::grid_at(rows, marker_w, page.start, rect);
    commander.grid_dims = grid.dims();
    *cached_grid = Some(grid);
    spyc_debug!(
        "page settled: vt={} cursor={} grid={}x{} prev={:?} next={:?}",
        page.start,
        commander.cursor.index,
        commander.grid_dims.cols,
        commander.grid_dims.rows_per_col,
        page.prev,
        page.next,
    );
    *cached_grid_key = key(commander, marker_w);
}

#[cfg(test)]
mod render_tests {
    //! Full-frame render snapshots (ratatui `TestBackend` + `insta`).
    //!
    //! These pin the *composed* paneless frame — status bar + file list +
    //! prompt and their layout — at a fixed geometry, so the
    //! `prepare_frame` extraction (rows-cache + grid-stabilization settle
    //! moved out of the draw path) and the `&self` `render_inner` stay
    //! behaviour-equivalent: a regression that shifts a glyph makes
    //! the `.snap` diff. Pane *content* is intentionally not snapshotted — it
    //! needs a live `PtyHost`; these cover the file-list surface, which is
    //! exactly what `prepare_frame` touches.
    use std::path::PathBuf;

    use super::*;
    use crate::app::Mode;
    use crate::app::prompt::{Prompt, PromptKind};
    use ratatui::{Terminal, backend::TestBackend};

    /// A paneless App with a fixed listing dir (keeps the status-bar path
    /// deterministic across machines — a real cwd would otherwise leak into
    /// the snapshot) and seeded rows. Forces the render-side rows cache to
    /// rebuild so the seeded rows actually paint (`seed_rows` sets `rows`
    /// without bumping `list_generation`, which the cache is keyed on).
    /// A user past their first object's menu, so the status bar's `. menu`
    /// lesson (`mouse::hint_tests`) doesn't crowd what these frames are about.
    fn demo_app(names: &[&str]) -> App {
        let mut app = App::test_app(std::env::temp_dir());
        app.state.learned.menu_seen = true;
        app.state.active_project_mut().left.listing.dir = PathBuf::from("/projects/demo");
        app.seed_rows(names);
        app.view.project_mut().cached_rows_gen = app
            .state
            .active_project()
            .left
            .list_generation
            .wrapping_sub(1);
        app
    }

    /// Draw one frame into a `TestBackend` and dump the glyphs (no styling),
    /// trailing whitespace trimmed — same shape as the `ui::*` widget tests.
    fn render_to_string(app: &mut App, w: u16, h: u16) -> String {
        let mut terminal = Terminal::new(TestBackend::new(w, h)).unwrap();
        terminal.draw(|f| app.render(f)).unwrap();
        let buf = terminal.backend().buffer().clone();
        let mut out = String::new();
        for y in 0..buf.area.height {
            for x in 0..buf.area.width {
                out.push_str(buf.cell((x, y)).map_or(" ", |c| c.symbol()));
            }
            out.push('\n');
        }
        out.trim_end().to_string()
    }

    fn files() -> [&'static str; 6] {
        ["README.md", "Cargo.toml", "src", "tests", "docs", "BUGS.md"]
    }

    #[test]
    fn snapshot_frame_list_top_status() {
        let mut app = demo_app(&files());
        insta::assert_snapshot!(render_to_string(&mut app, 80, 24));
    }

    /// The bar reports only what differs from rest, and `:set flags=` changes
    /// how it's written.
    #[test]
    fn the_status_bar_reports_what_differs_and_follows_set_flags() {
        let mut app = demo_app(&files());
        app.state
            .active_project_mut()
            .left
            .picks
            .insert(&PathBuf::from("/projects/demo/README.md"));
        let bar = |app: &mut App| {
            render_to_string(app, 80, 24)
                .lines()
                .next()
                .unwrap()
                .to_string()
        };
        assert!(bar(&mut app).contains("[picks:1]"), "{}", bar(&mut app));
        // Too narrow for the words beside the uncut path, wide enough for the
        // short forms: auto keeps the path whole.
        let narrow = render_to_string(&mut app, 31, 24);
        let narrow = narrow.lines().next().unwrap();
        assert!(narrow.contains("[p:1]"), "{narrow}");
        assert!(narrow.contains("/projects/demo"), "{narrow}");
        app.state.dispatch_command("set flags=short");
        assert!(bar(&mut app).contains("[p:1]"), "{}", bar(&mut app));
        app.state.dispatch_command("set flags=full");
        assert!(
            bar(&mut app).contains("[picks:1 inv:0 m1:on m2:on hidden:0 sort:name]"),
            "{}",
            bar(&mut app)
        );
    }

    #[test]
    fn snapshot_frame_status_bottom() {
        let mut app = demo_app(&files());
        app.state.active_project_mut().config.layout.status_position = StatusPosition::Bottom;
        insta::assert_snapshot!(render_to_string(&mut app, 80, 24));
    }

    #[test]
    fn snapshot_frame_list_scrolled() {
        // A list long enough to overflow the multi-column grid (spyc lays
        // files out in columns), with the cursor deep in it → forces the
        // `view_top` grid-stabilization that `prepare_frame` will own.
        let names: Vec<String> = (0..200).map(|i| format!("file-{i:03}.txt")).collect();
        let refs: Vec<&str> = names.iter().map(String::as_str).collect();
        let mut app = demo_app(&refs);
        app.state.active_project_mut().left.cursor.index = 180;
        insta::assert_snapshot!(render_to_string(&mut app, 80, 24));
    }

    #[test]
    fn snapshot_frame_prompting_command() {
        let mut app = demo_app(&files());
        app.state.mode = Mode::Prompting(Prompt::shell(PromptKind::Command, ":"));
        insta::assert_snapshot!(render_to_string(&mut app, 80, 24));
    }

    #[test]
    fn hook_consent_draws_a_centered_popup_not_the_prompt_line() {
        let mut app = demo_app(&files());
        app.state.mode = Mode::Prompting(Prompt::simple(
            PromptKind::HookConsent {
                agent: crate::state::sessions::AgentKind::Claude,
            },
            "Show claude's live status on its tab, and give it spyc's tools? spyc \
             adds its hooks to ~/.claude/settings.json and its MCP entry to \
             claude's own settings, once, for every project."
                .to_string(),
        ));
        let out = render_to_string(&mut app, 80, 24);
        // The pop-up drew: the question, the prominent y/n footer, and a border.
        assert!(
            out.contains("live status"),
            "consent question shown:\n{out}"
        );
        assert!(
            out.contains("[y]") && out.contains("[n]"),
            "y/n keys shown in the popup:\n{out}"
        );
        assert!(
            out.contains('┌') && out.contains('│'),
            "a bordered box drew:\n{out}"
        );
        // It's a CENTRED modal, NOT the one-line prompt bar: the question must
        // not sit on the final (chrome) row — that's the confusing old behaviour.
        let last = out.lines().last().unwrap_or_default();
        assert!(
            !last.contains("live status"),
            "question must not be on the prompt-line row:\n{out}"
        );
    }

    #[test]
    fn snapshot_frame_flash() {
        let mut app = demo_app(&files());
        app.state.flash_info("yanked 3 paths");
        insta::assert_snapshot!(render_to_string(&mut app, 80, 24));
    }

    /// A command of spyc's a flash gives is drawn whole or not at all: cut, it
    /// could name another session. The words before it stay.
    #[test]
    fn a_flashed_command_is_drawn_whole_or_not_at_all() {
        let mut app = demo_app(&files());
        let command = "`spyc attach -d WORK_ALPHA`";
        let said = "WORK_ALPHA is open in another terminal";
        app.state.flash_info(format!("{said}: {command} takes it"));
        let (mut whole, mut without) = (0, 0);
        for width in 40..=120 {
            let screen = render_to_string(&mut app, width, 24);
            let row = screen.lines().find(|l| l.contains(said)).unwrap();
            if row.contains(command) {
                whole += 1;
            } else {
                without += 1;
                assert!(!row.contains('`'), "at {width}: {row:?}");
            }
        }
        assert_eq!((whole, without), (120 - 66, 67 - 40));
    }

    /// Vertical-split preview (Stage-1 `^a |`), top-only, right column focused:
    /// the file list narrows to the left, a one-column divider runs down the
    /// list region, and the preview pager paints into the right column. The
    /// dual-column layout had zero snapshot coverage — this guards the carve
    /// geometry, divider placement, and left-list narrowing.
    fn preview_app(mode: state::VsplitMode, focus: state::Side) -> App {
        let mut app = demo_app(&files());
        let mut pv = crate::ui::pager::PagerView::new_plain(
            "preview.md",
            (0..30).map(|i| format!("preview line {i}")).collect(),
        );
        pv.mount = crate::ui::pager::Mount::RightPane;
        app.view.project_mut().right_pager = Some(pv);
        app.state.active_project_mut().vsplit = Some(state::VSplit {
            width_pct: 50,
            mode,
            focus,
        });
        app
    }

    #[test]
    fn snapshot_frame_vsplit_preview_top_only() {
        let mut app = preview_app(state::VsplitMode::TopOnly, state::Side::Right);
        insta::assert_snapshot!(render_to_string(&mut app, 80, 24));
    }

    /// Full-height vsplit: the divider runs the whole frame height (vs top-only,
    /// where it stops at the list region). Different carve path — covered too.
    #[test]
    fn snapshot_frame_vsplit_preview_full_height() {
        let mut app = preview_app(state::VsplitMode::FullHeight, state::Side::Right);
        insta::assert_snapshot!(render_to_string(&mut app, 80, 24));
    }

    // NOTE: no focus-direction snapshot here — `render_to_string` dumps glyphs
    // only, and the inactive-column dim is a *style* (colour), so a focus-left vs
    // focus-right frame is byte-identical. The dim direction isn't snapshot-
    // covered; `decide_focus` / vsplit focus unit tests guard the focus state.

    /// Which rows of the split's divider are drawn bold (lit) in one frame.
    fn lit_divider_rows(app: &mut App, w: u16, h: u16) -> Vec<u16> {
        let mut terminal = Terminal::new(TestBackend::new(w, h)).unwrap();
        terminal.draw(|f| app.render(f)).unwrap();
        let buf = terminal.backend().buffer().clone();
        let vd = app
            .frame_layout(ratatui::layout::Rect::new(0, 0, w, h))
            .vdivider
            .expect("a split is open");
        (vd.y..vd.y + vd.height)
            .filter(|&y| {
                let cell = buf.cell((vd.x, y)).unwrap();
                assert_eq!(cell.symbol(), "│", "row {y} is the divider");
                cell.modifier.contains(ratatui::style::Modifier::BOLD)
            })
            .collect()
    }

    /// The split's divider is lit beside where the keys go (#1175). In a
    /// full-height split the pane sits under the left column, so the divider is
    /// lit above the pane's rule while the left column has the keys, from the
    /// rule down while the pane has them, and all the way while the right
    /// column has them. Below a top-only split the pane touches no row of it.
    #[test]
    fn the_vsplit_divider_is_lit_beside_the_focused_region() {
        use crate::pane::Pane;
        use crate::pane::tabs::{PaneTabs, TabEntry, TabInfo};
        let tmp = tempfile::tempdir().unwrap();
        crate::state::with_state_root(tmp.path(), || {
            let mut app = preview_app(state::VsplitMode::FullHeight, state::Side::Left);
            let wake = app.make_pane_wake();
            let root = std::path::Path::new("/");
            let pane =
                Pane::spawn("cat", 24, 80, root, &app.view.project().context_path, wake).unwrap();
            app.runtime.project_mut().pane_tabs = Some(PaneTabs::new(TabEntry::new(
                pane,
                TabInfo::new("cat", root),
            )));
            let rule = app
                .frame_layout(ratatui::layout::Rect::new(0, 0, 80, 24))
                .divider
                .expect("the pane is open")
                .y;
            assert!(rule > 0 && rule < 23, "the rule splits the divider: {rule}");

            assert_eq!(
                lit_divider_rows(&mut app, 80, 24),
                (0..rule).collect::<Vec<_>>()
            );

            app.state.active_project_mut().focus = state::Focus::Pane;
            assert_eq!(
                lit_divider_rows(&mut app, 80, 24),
                (rule..24).collect::<Vec<_>>()
            );

            app.state.active_project_mut().focus = state::Focus::FileList;
            if let Some(v) = app.state.active_project_mut().vsplit.as_mut() {
                v.focus = state::Side::Right;
            }
            assert_eq!(
                lit_divider_rows(&mut app, 80, 24),
                (0..24).collect::<Vec<_>>()
            );

            if let Some(v) = app.state.active_project_mut().vsplit.as_mut() {
                v.mode = state::VsplitMode::TopOnly;
            }
            app.state.active_project_mut().focus = state::Focus::Pane;
            assert_eq!(lit_divider_rows(&mut app, 80, 24), Vec::<u16>::new());
        });
    }

    /// A second file-commander (`^s n`) open in the right column, focused: both
    /// columns paint their own listing with the divider between. Deterministic
    /// via a cloned commander with a fixed dir (no real fs), and the right
    /// rows-cache forced to rebuild the way `demo_app` does for the left.
    #[test]
    fn snapshot_frame_second_commander() {
        // The status bar describes `b` here, because `b` is what's focused — see
        // `the_status_bar_describes_the_focused_column`.

        let tmp = tempfile::tempdir().unwrap();
        crate::state::with_state_root(tmp.path(), || {
            // Real files so `b`'s listing has deterministic basenames; the
            // displayed dir is overridden below so the header is machine-
            // independent (open_second_commander_at reads the real path).
            for n in ["lib.rs", "main.rs", "mod.rs"] {
                std::fs::write(tmp.path().join(n), "").unwrap();
            }
            let mut app = demo_app(&files()); // a = /projects/demo
            app.open_second_commander_at(tmp.path()); // b reads the 3 files, focused
            app.state
                .active_project_mut()
                .right
                .as_mut()
                .unwrap()
                .listing
                .dir = PathBuf::from("/projects/other");
            insta::assert_snapshot!(render_to_string(&mut app, 80, 24));
        });
    }

    /// The status bar follows focus, so it can't describe one column's path beside
    /// the other's branch — `render_status_bar` takes the git half from `cur()`,
    /// and taking the rest from `left` is how an archive badge for a mount browsed
    /// in `b` never appeared at all.
    #[test]
    fn the_status_bar_describes_the_focused_column() {
        let tmp = tempfile::tempdir().unwrap();
        crate::state::with_state_root(tmp.path(), || {
            let mut app = demo_app(&files()); // a = /projects/demo
            app.open_second_commander_at(tmp.path());
            app.state
                .active_project_mut()
                .right
                .as_mut()
                .unwrap()
                .listing
                .dir = PathBuf::from("/projects/other");

            let flip = |app: &mut App, side| {
                if let Some(v) = app.state.active_project_mut().vsplit.as_mut() {
                    v.focus = side;
                }
            };

            flip(&mut app, crate::app::state::Side::Right);
            let (path, _) = app.header_parts();
            assert!(path.contains("other"), "b focused: {path}");

            flip(&mut app, crate::app::state::Side::Left);
            let (path, _) = app.header_parts();
            assert!(path.contains("demo"), "a focused: {path}");
        });
    }

    /// The `A` overlay's `list:` counts the focused column's entries, like the
    /// status bar beside it. It counted column `a`'s.
    #[test]
    fn the_activity_hud_counts_the_focused_columns_listing() {
        let tmp = tempfile::tempdir().unwrap();
        crate::state::with_state_root(tmp.path(), || {
            let a = std::fs::canonicalize(tmp.path()).unwrap();
            let b = a.join("b");
            std::fs::create_dir(&b).unwrap();
            for name in ["one", "two", "three"] {
                std::fs::write(b.join(name), name).unwrap();
            }
            let mut app = App::test_app(a);
            app.state.refresh_listing(); // a holds just `b`
            app.open_second_commander_at(&b);
            app.view.show_activity = true;

            let out = render_to_string(&mut app, 140, 24);
            assert!(out.contains("list:3 "), "{out}");
        });
    }

    /// The HUD's `mcp` row leads with the live connection count and how many
    /// are bound to a tab, before any tool has been called.
    #[test]
    fn the_activity_hud_counts_mcp_connections() {
        let tmp = tempfile::tempdir().unwrap();
        crate::state::with_state_root(tmp.path(), || {
            let mut app = App::test_app(tmp.path().to_path_buf());
            app.execute_mcp_command(crate::mcp_cmd::McpCommand::ConnectionInitialized {
                conn: 1,
                pane_id: Some("p".into()),
            });
            app.execute_mcp_command(crate::mcp_cmd::McpCommand::ConnectionInitialized {
                conn: 2,
                pane_id: None,
            });
            app.view.show_activity = true;

            let out = render_to_string(&mut app, 140, 24);
            assert!(out.contains("mcp conn:2 bound:1"), "{out}");
        });
    }

    /// A prompt opened from `b` must still render when `a` has a `D` TopPane
    /// pager filling its column — the pager branch returns early, so the prompt
    /// is painted into its reserved bottom row rather than swallowed. (Reported:
    /// `O` from `b` with a pager in `a` showed no input line.)
    #[test]
    fn prompt_shows_below_a_column_pager_in_a_split() {
        let tmp = tempfile::tempdir().unwrap();
        crate::state::with_state_root(tmp.path(), || {
            let mut app = App::test_app(tmp.path().to_path_buf());
            app.seed_rows(&["a.txt", "b.txt"]);
            // a (left) has a D TopPane pager pinned to its column.
            let mut pv = crate::ui::pager::PagerView::new_plain(
                "doc",
                (0..40).map(|i| format!("line {i}")).collect(),
            );
            pv.mount = crate::ui::pager::Mount::TopPane;
            app.view.project_mut().pager = Some(pv);
            app.view.project_mut().overlay_column = Some(state::Side::Left);
            // open b (right), focused.
            app.open_second_commander_at(tmp.path());
            // open a prompt (as `O` would) from the focused column.
            app.state.mode = Mode::Prompting(Prompt::simple(PromptKind::NewFile, "new file: "));

            let out = render_to_string(&mut app, 80, 24);
            assert!(
                out.contains("new file:"),
                "prompt must show below a's column pager:\n{out}"
            );
        });
    }

    /// A centred `Overlay` pager (`?` help / `:grep` / git-view / version)
    /// opened while a `V`/`;` `top_overlay` editor is live must still render.
    /// The overlay branch returns early before the default Overlay-pager draw,
    /// so it has to paint the pager on top itself — otherwise the pager owns
    /// input but is invisible (the reported "hit `?`, the overlay doesn't
    /// work"). Repro: vsplit + editor in the left column, focus on the right,
    /// then `?`.
    #[test]
    fn overlay_pager_renders_over_a_live_top_overlay() {
        let tmp = tempfile::tempdir().unwrap();
        crate::state::with_state_root(tmp.path(), || {
            let mut app = demo_app(&files());
            // A live top-overlay pty (stands in for the `V` editor), pinned to
            // the left column of a vsplit; keyboard on the right column.
            let wake = app.make_pane_wake();
            let overlay = crate::pane::Pane::spawn(
                "cat",
                24,
                80,
                tmp.path(),
                &app.view.project().context_path,
                wake,
            )
            .expect("spawn overlay");
            app.runtime.project_mut().top_overlay = Some(overlay);
            app.view.project_mut().overlay_column = Some(state::Side::Left);
            app.state.active_project_mut().vsplit = Some(state::VSplit {
                width_pct: 50,
                mode: state::VsplitMode::TopOnly,
                focus: state::Side::Right,
            });
            // Help opened as a modal Overlay pager, owning focus (as recompute
            // would set it), with a recognizable marker line.
            let mut help =
                crate::ui::pager::PagerView::new_plain("Help", vec!["ZZHELPMARKERZZ".to_string()]);
            help.mount = crate::ui::pager::Mount::Overlay;
            app.view.project_mut().pager = Some(help);
            app.state.active_project_mut().focus =
                state::Focus::Pager(crate::ui::pager::Mount::Overlay);

            let out = render_to_string(&mut app, 80, 24);
            assert!(
                out.contains("ZZHELPMARKERZZ"),
                "the Overlay pager must draw on top of the editor overlay:\n{out}"
            );
        });
    }

    /// `build_rows` must flag exactly the rows whose path is in
    /// `pending_delete_preview` — and only those. Locks the set-membership
    /// refactor (the old per-row linear `any(p == path)` scan was quadratic
    /// when deleting picks in a big directory) as behaviour-equivalent.
    #[test]
    fn build_rows_marks_only_pending_delete_paths() {
        let mut app = demo_app(&files()); // dir = /projects/demo
        let dir = PathBuf::from("/projects/demo");
        app.state.pending_delete_preview = Some(vec![dir.join("Cargo.toml"), dir.join("docs")]);

        let rows = app.build_rows();
        let marked: Vec<&str> = rows
            .iter()
            .filter(|r| r.pending_delete)
            .map(|r| r.display.as_str())
            .collect();
        assert_eq!(
            marked,
            ["Cargo.toml", "docs"],
            "only the previewed paths are flagged, in row order"
        );

        // No preview → nothing flagged.
        app.state.pending_delete_preview = None;
        assert!(
            app.build_rows().iter().all(|r| !r.pending_delete),
            "no rows are flagged without a delete preview"
        );
    }

    /// An executable file must surface its git marker. `display_name` decorates
    /// executables with a trailing `*` (`run*`), but `git.files` keys them by the
    /// bare basename (`run`) — so a raw `display` lookup silently missed every
    /// executable. `build_rows` now keys via `RowData::git_key`, which strips the
    /// `*`. Guards the exec-file marker regression (and that a plain file's
    /// lookup is unaffected).
    #[test]
    fn build_rows_resolves_git_status_for_executables() {
        use crate::app::RowData;
        use crate::fs::EntryKind;
        use crate::ui::list_view::{GitChange, GitFileStatus};

        let mut app = demo_app(&files()); // dir = /projects/demo
        let dir = PathBuf::from("/projects/demo");
        app.state.active_project_mut().left.rows = vec![
            RowData {
                path: dir.join("run"),
                display: "run*".to_string(), // ls -F decoration for an executable
                kind: EntryKind::Executable,
                deleted: false,
                entry_id: None,
            },
            RowData {
                path: dir.join("a.rs"),
                display: "a.rs".to_string(),
                kind: EntryKind::File,
                deleted: false,
                entry_id: None,
            },
        ];
        // git status keys BOTH by bare basename (no `*`).
        let files = &mut app.state.active_project_mut().left.git.files;
        files.insert(
            "run".to_string(),
            GitFileStatus::unstaged(GitChange::Modified),
        );
        files.insert(
            "a.rs".to_string(),
            GitFileStatus::unstaged(GitChange::Modified),
        );

        let rows = app.build_rows();
        let by_name = |d: &str| rows.iter().find(|r| r.display == d).unwrap().git_status;
        assert!(
            !by_name("run*").is_clean(),
            "executable row must resolve its git marker (git_key strips the `*`)"
        );
        assert!(
            !by_name("a.rs").is_clean(),
            "plain file marker still resolves"
        );
    }
}

#[cfg(test)]
mod purity_guard {
    //! Mechanical guard for the AGENTS.md contract "Render is pure (`&self`);
    //! the draw pass reads … and mutates nothing." It once had three OS-in-draw
    //! violations, where the `&self` draw spawned threads / forked `lsof` /
    //! read env per frame — each individually plausible, collectively a
    //! documented invariant that had silently eroded. The fixes (#346–#348)
    //! moved every side effect to the `&mut` `prepare_*` settle steps or an
    //! `Effect`. This test stops the regression at write time, the same way
    //! `mod_rs_stays_decomposed` / the `COMMAND_TABLE` build-error guard turn
    //! prose rules into failures.
    //!
    //! Scope: the PURE DRAW modules only — `inner` / `chrome` / `overlays` /
    //! `activity_hud`.
    //! `render/mod.rs` is deliberately NOT covered: it holds the `&mut`
    //! settle (`prepare_frame` / `prepare_panes`), which is exactly where the
    //! OS kicks legitimately live. As further off-thread fixes land (e.g. the
    //! remaining Tier-5 `apply.rs` / `clipboard.rs` items), add each newly-pure
    //! module to `PURE_DRAW` to lock the fix in.
    //!
    //! Why a grep test and not clippy `disallowed-methods`: that config is
    //! crate-global, so it would also fire on the executor / worker bodies that
    //! SHOULD do this IO. Per-module scoping needs a source scan.

    /// `(label, source)` for each module that must stay free of OS access.
    const PURE_DRAW: &[(&str, &str)] = &[
        ("render/inner.rs", include_str!("inner.rs")),
        ("render/chrome.rs", include_str!("chrome.rs")),
        ("render/overlays.rs", include_str!("overlays.rs")),
        ("render/activity_hud.rs", include_str!("activity_hud.rs")),
        ("render/agent_hud.rs", include_str!("agent_hud.rs")),
        ("render/layout.rs", include_str!("layout.rs")),
        ("render/view_keys.rs", include_str!("view_keys.rs")),
        ("ui/agent_hud.rs", include_str!("../../ui/agent_hud.rs")),
        ("ui/status.rs", include_str!("../../ui/status.rs")),
        (
            "ui/project_chips.rs",
            include_str!("../../ui/project_chips.rs"),
        ),
        (
            "ui/agent_hud/claude.rs",
            include_str!("../../ui/agent_hud/claude.rs"),
        ),
        (
            "ui/agent_hud/codex.rs",
            include_str!("../../ui/agent_hud/codex.rs"),
        ),
        (
            "ui/agent_hud/resets.rs",
            include_str!("../../ui/agent_hud/resets.rs"),
        ),
    ];

    /// High-signal tokens for blocking IO / OS access / thread spawning that
    /// must never appear in a pure draw pass. Not exhaustive — a backstop for
    /// the realistic full-path style spyc uses, not a formal proof.
    const FORBIDDEN: &[&str] = &[
        "thread::spawn",
        "std::fs::",
        "crate::fs::",
        "read_to_string",
        "env::var",
        "Command::new",
        "process::id",
    ];

    #[test]
    fn pure_draw_modules_touch_no_os() {
        for (label, src) in PURE_DRAW {
            for pat in FORBIDDEN {
                assert!(
                    !src.contains(pat),
                    "`{label}` contains `{pat}` — the draw pass must stay pure (&self). \
                     Move the side effect to a `prepare_*` settle step (&mut) or an `Effect`; \
                     see AGENTS.md \"Render is pure\" and the #346–#348 fixes."
                );
            }
        }
    }

    /// Interior mutability the draw pass reaches for, and why each is allowed.
    ///
    /// `&self` is what the compiler checks; it does not stop a `RefCell` from
    /// making the draw pass write. Every such write is a place "render is pure"
    /// stops being enforced by the type system, so each one is named here with
    /// its justification rather than discovered later.
    const DRAW_TIME_CACHES: &[(&str, &str)] = &[
        (
            "chrome_rows",
            "Where each chrome row was painted, for the mouse hit-test. Genuinely \
             draw-time knowledge — the spans come from the lines actually laid out, \
             so computing it in `prepare_*` would mean running the same layout twice \
             and keeping the two in step. Cleared at the top of every frame \
             (`render/mod.rs`), so it is a per-frame record, never accumulated state.",
        ),
        (
            "status_row",
            "Where the status bar's segments were drawn, for a click on a project's \
             label or another segment: the spans come from the pass that laid the bar \
             out, for `chrome_rows`'s reason, and are cleared with it every frame.",
        ),
        (
            "held_chords",
            "Where the divider names the chords for the lines the active tab holds, \
             for a click on one: their columns come from the pass that laid the \
             divider out, for `chrome_rows`'s reason, and are cleared with it every \
             frame.",
        ),
        (
            "tasks_indicator",
            "Where the background tasks' indicator was drawn, on the divider or the \
             status bar, for a click on it: its columns come from the pass that laid \
             that row out, for `chrome_rows`'s reason, and are cleared with it every \
             frame.",
        ),
        (
            "confirm_choices",
            "Where an open confirm's `y` and `n` were drawn, on the prompt row or a \
             consent's pop-up, for a click on one: their cells come from the pass that \
             wrapped the prompt or laid the pop-up out, for `chrome_rows`'s reason, and \
             are cleared with it every frame.",
        ),
    ];

    /// Tokens that mean "this `&self` function mutates".
    ///
    /// The OS list above describes *what the draw pass may reach*; it says
    /// nothing about *what it may change*, so the one interior-mutability write
    /// in these modules was invisible to it. A new one now has to be justified
    /// in `DRAW_TIME_CACHES` — which is the point: not to ban the technique, but
    /// to stop it spreading silently.
    #[test]
    fn draw_time_mutation_is_named_and_justified() {
        const MUTATORS: &[&str] = &["borrow_mut()", "RefCell", "Cell::", "set(", "replace("];

        let mut seen = 0usize;
        for (label, src) in PURE_DRAW {
            let lines: Vec<&str> = src.lines().collect();
            for (i, line) in lines.iter().enumerate() {
                let code = line.split_once("//").map_or(*line, |(c, _)| c);
                if code.trim_start().starts_with("//") {
                    continue;
                }
                let Some(pat) = MUTATORS.iter().find(|p| code.contains(**p)) else {
                    continue;
                };
                seen += 1;
                // rustfmt splits `self.view.chrome_rows.borrow_mut()` across
                // lines, so the field name can sit a few lines above the token.
                let window = &lines[i.saturating_sub(4)..=i];
                let justified = DRAW_TIME_CACHES
                    .iter()
                    .any(|(name, _)| window.iter().any(|l| l.contains(name)));
                assert!(
                    justified,
                    "`{label}:{}` mutates through `{pat}` in a pure draw module. \
                     The draw pass is `&self` by contract; interior mutability is the \
                     one way around that, so either move this to a `prepare_*` settle \
                     step (&mut) or add the field to DRAW_TIME_CACHES with why it has \
                     to happen at draw time.",
                    i + 1
                );
            }
        }
        // A guard that matches nothing passes for the wrong reason. The draw pass
        // does contain interior mutability today (the `chrome_rows` record), so
        // zero hits means the token list stopped describing the code.
        assert!(
            seen > 0,
            "no interior mutability found in the pure draw modules — MUTATORS no \
             longer matches how they're written, so this guard is checking nothing"
        );
    }
}

#[cfg(test)]
mod overlay_exit_tests {
    use super::{OverlayExit, overlay_exit};

    #[test]
    fn running_or_already_held_does_nothing() {
        // Not closed yet → hold, regardless of the flags.
        assert_eq!(overlay_exit(false, false, false), OverlayExit::Hold);
        assert_eq!(overlay_exit(false, false, true), OverlayExit::Hold);
        // Closed but already awaiting dismissal → hold (don't re-fire).
        assert_eq!(overlay_exit(true, true, false), OverlayExit::Hold);
        assert_eq!(overlay_exit(true, true, true), OverlayExit::Hold);
    }

    #[test]
    fn closed_editor_overlay_auto_closes() {
        // Interactive overlay (V editor / D pager): return to spyc immediately.
        assert_eq!(overlay_exit(true, false, true), OverlayExit::AutoClose);
    }

    #[test]
    fn closed_command_overlay_awaits_dismiss() {
        // `;cmd` / `:`-spawned command: hold the exit frame so output (e.g.
        // `;ls`) doesn't flash and vanish before the user reads it.
        assert_eq!(overlay_exit(true, false, false), OverlayExit::AwaitDismiss);
    }
}
