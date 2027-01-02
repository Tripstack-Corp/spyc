//! Pane/overlay sizing: `^W +`/`^W -` resize, `^a z` zoom (and its
//! fullscreen-tab follow-up), and the size each program is told
//! ([`App::fit_tabs`]) or starts at ([`App::tab_start_size`],
//! [`App::overlay_start_size`]), all from the layout the frame is drawn by.

use super::scheduler::Deadline;
use super::{App, state};
use crate::pane::PaneTabs;
use crate::state::sessions::AgentKind;
use crate::ui::agent_hud::Strip;
use ratatui::layout::Rect;
use std::time::Instant;

impl App {
    /// ^W + / ^W - — change the bottom pane's share of the middle rect
    /// in 5% steps, clamped to [10%, 90%].
    pub fn resize_pane(&mut self, delta_pct: i32) {
        if self.runtime.project().pane_tabs.is_none() {
            return;
        }
        if self.state.active_project().pane.zoom != state::ZoomTarget::None {
            self.state.flash_info("pane is zoomed (^a z to exit)");
            return;
        }
        let current = i32::from(self.state.active_project().pane.pane_height_pct);
        let new = (current + delta_pct).clamp(10, 90);
        self.state.active_project_mut().pane.pane_height_pct = new as u16;
        // Force a full clear+redraw: the divider moves, and dirty-frame
        // rendering otherwise leaves a stale row at the old boundary.
        self.view.needs_full_repaint = true;
    }

    /// The pane percentage to use for layout/sizing computations. Zoom drives
    /// it to a sentinel the stored `pane_height_pct` can never reach (it's
    /// clamped to `[10, 90]`): `BottomPane` → 100 (list collapses to 0 rows),
    /// `TopList` → 0 (the pane collapses to a single bottom tab-bar row and
    /// the list fills the rest — `compute_layout` drops the pane rect to
    /// `None` at 0). The stored split is left untouched, so un-zoom restores
    /// it exactly.
    pub fn effective_pane_pct(&self) -> u16 {
        match self.state.active_project().pane.zoom {
            state::ZoomTarget::BottomPane => 100,
            // Both collapse the pane and fill the body: `TopList` renders the
            // list there, `RightColumn` renders the preview (see `render_inner`).
            state::ZoomTarget::TopList | state::ZoomTarget::RightColumn => 0,
            state::ZoomTarget::None => self.state.active_project().pane.pane_height_pct,
        }
    }

    /// ^a z / ^w z — toggle "zoom" on the *active* region. Zoom-on
    /// enlarges whichever region currently has focus: the bottom pane
    /// (`BottomPane` — list collapses to 0 rows) or the file list
    /// (`TopList` — the pane collapses off-screen, the list fills the
    /// frame). Toggling again restores the prior split. Focus is left
    /// where it is — it already names the zoomed region, so no save/restore
    /// is needed (this is the fix for the old "zoom always grabbed the
    /// bottom pane" bug). The stored `pane_height_pct` is preserved across
    /// the round-trip. No-op (with a flash) when the pane is closed.
    pub fn toggle_pane_zoom(&mut self) {
        // Need *something* zoomable: a pane or a vertical split.
        if self.runtime.project().pane_tabs.is_none()
            && self.state.active_project().vsplit.is_none()
        {
            self.state.flash_info("nothing to zoom");
            return;
        }
        if self.state.active_project().pane.zoom != state::ZoomTarget::None {
            self.state.active_project_mut().pane.zoom = state::ZoomTarget::None;
            self.state.flash_info("zoom: off");
        } else if self.right_column_focused() {
            // Right split column focused → fullscreen the preview.
            self.state.active_project_mut().pane.zoom = state::ZoomTarget::RightColumn;
            self.state.flash_info("zoom: b (^a z to exit)");
        } else if self.state.pane_focused() {
            self.state.active_project_mut().pane.zoom = state::ZoomTarget::BottomPane;
            self.state.flash_info("zoom: pane (^a z to exit)");
        } else {
            // File list (or the left split column) focused.
            self.state.active_project_mut().pane.zoom = state::ZoomTarget::TopList;
            self.state.flash_info("zoom: list (^a z to exit)");
        }
        // Resize every pane pty to the new layout so child shells re-render at
        // the right dimensions; otherwise Claude's UI is the wrong size until
        // the next terminal resize.
        self.fit_tabs(self.window());
        self.view.needs_full_repaint = true;
    }

    /// The window everything is laid out for.
    pub(super) const fn window(&self) -> Rect {
        let (cols, rows) = self.view.term_size;
        Rect::new(0, 0, cols, rows)
    }

    /// Give each of the active project's tabs, in view or not, the size it is
    /// drawn at in `area`, or will be once shown. One already told it hears
    /// nothing, and a smaller one is held for a moment (`Pane::fit`). Only a program that runs before it is a tab (taken back from
    /// its jar, still starting, a task) is told a size elsewhere, as it lands.
    ///
    /// SPYC-TRAP(pane-size-once): a size the pane doesn't have, put right a
    /// moment later, leaves a program drawn wrong until it next looks at its
    /// size. One that prints full rows, leans on the wrap and draws only at a
    /// new size can stay wrong after that.
    ///
    /// The tabs keep their size while a drag holds the pane still, and under a
    /// list or preview zoom, which leaves them no rows. So does a shell just
    /// taken back with its agent's (`TabInfo::size_kept`).
    pub(super) fn fit_tabs(&mut self, area: Rect) {
        let now = self.fits_at();
        if self.held_drag_layout(area).is_some() {
            return;
        }
        let Some(pane) = self.split_layout(area, true, None).pane else {
            return;
        };
        let Some(tabs) = self.runtime.project().pane_tabs.as_ref() else {
            return;
        };
        let in_view = tabs.active_index();
        let sizes: Vec<_> = (tabs.tabs().iter().enumerate())
            .map(|(index, entry)| {
                let strip = if index == in_view {
                    self.active_strip()
                } else {
                    self.tab_strip(entry)
                };
                (!entry.info.size_kept).then(|| above_strip(pane, strip))
            })
            .collect();
        if let Some(tabs) = self.runtime.project_mut().pane_tabs.as_mut() {
            for (entry, size) in tabs.tabs_mut().iter_mut().zip(sizes) {
                if let Some((rows, cols)) = size {
                    let _ = entry.pane.fit(rows, cols, now);
                }
            }
        }
    }

    /// After a tab switch from a fullscreen list (`TopList` zoom), fullscreen
    /// the newly-active tab (flip to `BottomPane` zoom) — so `^a n`/`^a p`/`^a #`
    /// navigate between fullscreen views instead of flipping a hidden pane.
    /// No-op when not list-zoomed.
    pub(super) fn fullscreen_tab_if_list_zoomed(&mut self) {
        if self.state.active_project().pane.zoom == state::ZoomTarget::TopList {
            self.state.active_project_mut().pane.zoom = state::ZoomTarget::BottomPane;
            self.fit_tabs(self.window());
        }
    }

    /// Lay everything out for the window as it is now, unless it is already.
    /// A size `told` is one the window had: a change read before `$` or the
    /// editor ran is handled after it, and one made meanwhile went to that
    /// program alone (#2610). It counts only when the terminal can't be asked.
    pub(super) fn follow_window(&mut self, told: Option<(u16, u16)>) {
        // The terminal dropped cells even if it is back at its size (#1885).
        self.view.needs_full_repaint |= told.is_some();
        let now = crossterm::terminal::size().ok();
        if let Some((cols, rows)) = changed_to(now, told, self.view.term_size) {
            self.handle_resize(cols, rows);
        }
    }

    /// A restored shell may hold an agent its record doesn't name, which has
    /// the size its strip left it, and keeps that until the shell is looked at.
    pub(super) fn may_keep_its_agents_size(&self, start: &crate::pane::jar::Watch, command: &str) {
        if crate::shell::command_is_shell(command) {
            start.may_keep(self.tab_start_size(AgentKind::Claude, true));
        }
    }

    /// The (rows, cols) a program of `kind` starts at in a tab of the active
    /// project: those [`Self::fit_tabs`] gives it, so it is told none after.
    /// `fed` is the tab's [`crate::pane::TabInfo::feeds_strip`].
    pub(super) fn tab_start_size(&self, kind: AgentKind, fed: bool) -> (u16, u16) {
        let (cols, rows) = self.view.term_size;
        match self.split_layout(self.window(), true, None).pane {
            Some(pane) => above_strip(pane, self.strip_for(kind, fed)),
            None => (rows.saturating_sub(3).max(1), cols.max(1)),
        }
    }

    /// The (rows, cols) an overlay over the list starts at, and is drawn at,
    /// in `side`'s column of a split.
    pub(super) fn overlay_start_size(&self, side: Option<state::Side>) -> (u16, u16) {
        let layout = self.overlay_layout(side);
        let over = match side {
            Some(state::Side::Right) => layout.right.unwrap_or(layout.top_unit),
            _ => layout.top_unit,
        };
        (over.height.max(1), over.width.max(1))
    }

    /// The regions a frame has with an overlay in `side`'s column.
    fn overlay_layout(&self, side: Option<state::Side>) -> super::FrameLayout {
        let pane_open = self.runtime.project().pane_tabs.is_some()
            && !self.state.active_project().pane.pane_hidden;
        self.split_layout(self.window(), pane_open, side)
    }

    /// Tell the active project's overlays the size they are drawn at. The
    /// right column's keeps its size while a zoom hides that column.
    pub(super) fn fit_overlays(&mut self) {
        let layout = self.overlay_layout(self.view.project().overlay_column);
        let now = self.fits_at();
        let project = self.runtime.project_mut();
        if let Some(overlay) = project.top_overlay.as_mut() {
            let _ = overlay.fit(layout.top_unit.height, layout.top_unit.width, now);
        }
        if let (Some(overlay), Some(rect)) = (project.top_overlay_right.as_mut(), layout.right) {
            let _ = overlay.fit(rect.height, rect.width, now);
        }
    }

    /// The clock a smaller size is held by. `None` before the loop runs, as nothing
    /// would tell the size then.
    pub(super) fn fits_at(&self) -> Option<Instant> {
        self.runtime.pane_wake_tx.as_ref().map(|_| Instant::now())
    }

    /// Tell every project's programs the smaller sizes their panes have kept by `now`.
    /// Returns whether one was told, and when the next is due.
    pub(super) fn tell_rested_sizes(&mut self, now: Instant) -> (bool, Option<Instant>) {
        let mut any_told = false;
        let mut next = None;
        for (_, project) in self.runtime.every_project_mut() {
            let tabs = project.pane_tabs.iter_mut().flat_map(PaneTabs::tabs_mut);
            let panes = (tabs.map(|entry| &mut entry.pane))
                .chain(project.top_overlay.as_mut())
                .chain(project.top_overlay_right.as_mut());
            for pane in panes {
                let (told, due) = pane.tell_rested_size(now);
                any_told |= told;
                next = next.into_iter().chain(due).min();
            }
        }
        (any_told, next)
    }

    /// [`Self::tell_rested_sizes`] on the loop's clock, arming its wake.
    pub(super) fn settle_pane_sizes(&mut self, now: Instant, ctx: &mut super::RunCtx) -> bool {
        let (told, due) = self.tell_rested_sizes(now);
        match due {
            Some(due) => ctx.scheduler.arm(Deadline::PaneSize, due),
            None => ctx.scheduler.disarm(Deadline::PaneSize),
        }
        told
    }
}

/// The (rows, cols) `strip` leaves a program in `pane`.
fn above_strip(pane: Rect, strip: Strip) -> (u16, u16) {
    let child = crate::ui::agent_hud::partition(pane, strip).child;
    (child.height.max(1), child.width.max(1))
}

/// The size to lay everything out for: the terminal's own `now`, or the one
/// `told` where it can't be asked. `None` once that is what's `laid_out`.
fn changed_to(
    now: Option<(u16, u16)>,
    told: Option<(u16, u16)>,
    laid_out: (u16, u16),
) -> Option<(u16, u16)> {
    now.or(told).filter(|size| *size != laid_out)
}

#[cfg(test)]
mod tests {
    use super::changed_to;

    /// #2610: a change told of late never undoes a newer one.
    #[test]
    fn the_terminals_own_size_counts_before_one_told_of() {
        let (old, new) = ((120, 30), (90, 30));
        assert_eq!(changed_to(Some(new), Some(old), new), None);
        assert_eq!(changed_to(Some(new), Some(old), old), Some(new));
        assert_eq!(changed_to(None, Some(new), old), Some(new));
        assert_eq!(changed_to(None, None, old), None);
    }
}
