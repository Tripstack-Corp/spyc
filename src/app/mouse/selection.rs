//! Mouse drag-selection: the `begin` / `extend` / `finish` triples for the
//! four selectable surfaces — pager text, chrome (status bar + divider), pane
//! text, and file-list rows. Extracted verbatim from `mouse/mod.rs`.
//!
//! The four clusters share a shape: a press anchors and *claims* the drag
//! (`view.mouse_selection`), motion extends it, release copies and clears.
//! Claiming is what diverts subsequent drags away from the pane's child, so a
//! press that fails to anchor must not claim.

use std::time::Instant;

use crossterm::event::{MouseButton, MouseEvent};
use ratatui::layout::Rect;

use super::super::Effect;
use super::super::pager_handler::PagerSlot;
use super::route::clamp_to_area;
use super::{ChromeSelection, ListSelection, MouseDragTarget};
use crate::ui::pager::below::Copied;
use crate::ui::status_segments::StatusSegment;

impl super::super::App {
    /// An owned drag keeps its press, motion and release on the same surface.
    pub(super) fn handle_selection_gesture(
        &mut self,
        ev: MouseEvent,
        now: Instant,
    ) -> Option<Vec<Effect>> {
        use crossterm::event::{MouseButton, MouseEventKind};
        if let Some(side) = self.mark_pressed_again(ev, now) {
            self.clear_chord_hint();
            return Some(self.begin_row_selection(ev, side, now));
        }
        if self.view.mouse_selection.is_none()
            && matches!(
                ev.kind,
                MouseEventKind::Down(_)
                    | MouseEventKind::ScrollUp
                    | MouseEventKind::ScrollDown
                    | MouseEventKind::ScrollLeft
                    | MouseEventKind::ScrollRight
            )
        {
            self.clear_pane_selection();
        }

        // A release is not a routing decision — it belongs to whoever received the
        // press, and forwarding it is an obligation rather than a choice. A child
        // that gets a press with no matching release believes the button is still
        // held: claude's own handler starts a selection on press and fires the
        // actual click on RELEASE, so a press-only click leaves it drag-selecting
        // forever and never clicks anything.
        // A gesture belongs to whoever received its press. When that was a pager,
        // spyc's own selection owns the drag and the release — checked BEFORE the
        // forwarding paths below, which would otherwise deliver mouse reports into
        // the agent while the user is selecting text somewhere else entirely.
        if let Some(target) = self.view.mouse_selection {
            match ev.kind {
                MouseEventKind::Drag(MouseButton::Left) => {
                    return Some(match target {
                        MouseDragTarget::Pager(_) => self.extend_pager_selection(ev),
                        MouseDragTarget::List(side) => self.extend_row_selection(ev, side),
                        MouseDragTarget::Pane => self.extend_pane_selection(ev),
                        MouseDragTarget::Chrome => self.extend_chrome_selection(ev),
                        MouseDragTarget::Project => self.extend_project_drag(ev, now),
                        MouseDragTarget::Tab => self.extend_tab_drag(ev, now),
                        MouseDragTarget::OutlineEdge(slot) => {
                            self.drag_outline_edge(ev, slot);
                            Vec::new()
                        }
                    });
                }
                MouseEventKind::Up(MouseButton::Left) => {
                    return Some(match target {
                        MouseDragTarget::Pager(_) => self.finish_pager_selection(ev),
                        MouseDragTarget::List(_) => self.finish_row_selection(ev),
                        MouseDragTarget::Pane => self.finish_pane_selection(ev),
                        MouseDragTarget::Chrome => self.finish_chrome_selection(ev),
                        MouseDragTarget::Project => self.finish_project_drag(),
                        MouseDragTarget::Tab => self.finish_tab_drag(),
                        MouseDragTarget::OutlineEdge(_) => {
                            self.view.mouse_selection = None;
                            Vec::new()
                        }
                    });
                }
                // Any other button mid-drag abandons the selection rather than
                // interleaving two gestures.
                MouseEventKind::Down(_) | MouseEventKind::Up(_) => self.abandon_drag(),
                MouseEventKind::ScrollUp
                | MouseEventKind::ScrollDown
                | MouseEventKind::ScrollLeft
                | MouseEventKind::ScrollRight
                    if target == MouseDragTarget::Pane =>
                {
                    self.clear_pane_selection();
                }
                _ => {}
            }
        }

        None
    }

    /// Drop the drag spyc owns, finishing nothing: no copy, no drop.
    pub(in crate::app) fn abandon_drag(&mut self) {
        self.clear_pane_selection();
        self.view.mouse_selection = None;
        self.view.project_drag = None;
        self.view.tab_drag = None;
    }

    /// Anchor a charwise selection where the pointer pressed.
    ///
    /// Claims the drag (`view.mouse_selection`) only if the press actually landed
    /// on a character. A press on the gutter or below the last line focuses the
    /// pager and nothing more, so it cannot strand a selection that never had an
    /// anchor — and, because claiming is what diverts drags away from the child,
    /// an unclaimed press leaves forwarding exactly as it was.
    pub(super) fn begin_pager_selection(&mut self, ev: MouseEvent, slot: PagerSlot) -> Vec<Effect> {
        if self.press_on_outline(ev, slot) {
            return Vec::new();
        }
        let Some(view) = self.pager_in_slot_mut(slot) else {
            return Vec::new();
        };
        let Some((line, col)) = view.hit_test(ev.column, ev.row) else {
            return Vec::new();
        };
        view.begin_char_selection(line, col);
        self.view.mouse_selection = Some(MouseDragTarget::Pager(slot));
        Vec::new()
    }

    /// Extend the in-progress selection to the pointer.
    ///
    /// A pointer past the content rect's top/bottom edge scrolls the pager toward
    /// it and extends to the new edge line — the pager keeps hold of the gesture
    /// (**"full priority" while it's open**) instead of freezing once the pointer
    /// leaves its rect, which read as the pager handing the drag off to whatever
    /// is on screen below it. `clamp_to_area` folds a horizontal miss (left/right
    /// of the box, or over a gutter) into the same treatment: extend to the
    /// nearest text cell rather than doing nothing.
    pub(super) fn extend_pager_selection(&mut self, ev: MouseEvent) -> Vec<Effect> {
        let Some(MouseDragTarget::Pager(slot)) = self.view.mouse_selection else {
            return Vec::new();
        };
        let Some(view) = self.pager_in_slot_mut(slot) else {
            return Vec::new();
        };
        let Some((col, row)) = clamp_to_area(view, ev.column, ev.row) else {
            return Vec::new(); // never rendered — nothing to scroll or clamp to
        };
        // Scroll toward the pointer BEFORE hit-testing the clamped edge row, so the
        // same on-screen row resolves to a new (further) line each time this fires
        // — which, since a physically-held drag keeps generating `Drag` events as
        // long as the pointer moves at all, gives a continuous scroll-and-extend
        // for as long as the user holds past the edge and wiggles the pointer.
        let area = view.last_content_area.get();
        if ev.row < area.y {
            view.scroll_by_within_content(-1, view.last_viewport_h.get());
        } else if ev.row >= area.y.saturating_add(area.height) {
            view.scroll_by_within_content(1, view.last_viewport_h.get());
        }
        if let Some((line, c)) = view.hit_test(col, row) {
            view.extend_char_selection(line, c);
        }
        Vec::new()
    }

    /// Finish the gesture: copy when it selected something, and treat a press that
    /// never moved as the plain click it was.
    ///
    /// The selection is left highlighted rather than cleared. Unlike the keyboard
    /// `y` key — vim convention: yank exits visual mode, unchanged here — a mouse
    /// release is the terminal-native "select, then it just sits there" contract,
    /// and it's what lets a follow-up `y` / `Y` / a fresh drag still find it.
    pub(super) fn finish_pager_selection(&mut self, ev: MouseEvent) -> Vec<Effect> {
        let Some(MouseDragTarget::Pager(slot)) = self.view.mouse_selection.take() else {
            return Vec::new();
        };
        let Some(view) = self.pager_in_slot_mut(slot) else {
            return Vec::new();
        };
        if let Some((col, row)) = clamp_to_area(view, ev.column, ev.row)
            && let Some((line, c)) = view.hit_test(col, row)
        {
            view.extend_char_selection(line, c);
        }
        if !view.char_selection_is_nonempty() {
            // A click, not a drag. Drop the zero-width selection so it doesn't
            // linger as a stray highlight, and leave the clipboard alone.
            view.visual = None;
            return Vec::new();
        }
        self.copy_dragged(slot)
    }

    /// Copy what a drag selected in the pager of `slot`, once all of it has
    /// come.
    pub(in crate::app) fn copy_dragged(&mut self, slot: PagerSlot) -> Vec<Effect> {
        let Some(view) = self.pager_in_slot_mut(slot) else {
            return Vec::new();
        };
        if let Some(asked) = view.copy_waits(Copied::Drag) {
            self.wait_to_copy(asked);
            return Vec::new();
        }
        // Captured before `visual_yank_text` consumes it (exits visual mode — the
        // contract the `y` key relies on), so it can be reinstated below.
        let sel = view.visual;
        let Some((text, lines, _)) = view.visual_yank_text(false) else {
            return Vec::new();
        };
        view.visual = sel;
        if text.is_empty() {
            return Vec::new();
        }
        // `CopyToPagerClipboard`, not `CopyToClipboard`: it lands the confirmation
        // in the pager title where the user is already looking, which is the same
        // place the `y` key reports to. A status-bar flash would be behind the
        // full-frame mount.
        let ok_msg = format!("copied {lines} line{}", if lines == 1 { "" } else { "s" });
        let ok_msg = view.copied(&text, &ok_msg);
        vec![Effect::CopyToPagerClipboard { text, ok_msg }]
    }

    /// The chrome row under the pointer, and the pointer's column within it.
    ///
    /// Matched on the recorded row's `y`, which is its identity — each chrome
    /// surface is exactly one screen row. Reads what the renderer actually drew, so
    /// the column the user pressed maps to the character they saw.
    ///
    /// Bounded on BOTH x edges. `route_mouse` tests this ahead of the region so
    /// chrome painted over the layout wins, which makes a missing right edge a
    /// silent mis-route rather than a cosmetic one: in a full-height vsplit the
    /// status row stops at the left column's width and column `b` occupies the
    /// rest of that same row.
    pub(super) fn chrome_col_at(&self, ev: MouseEvent) -> Option<(u16, u16)> {
        let rows = self.view.chrome_rows.borrow();
        let row = rows
            .iter()
            .find(|r| r.y == ev.row && (r.x..r.x.saturating_add(r.width)).contains(&ev.column))?;
        Some((row.y, ev.column - row.x))
    }

    /// Anchor a chrome-line selection where the pointer pressed.
    ///
    /// A press that lands on the row a previous press just left, inside
    /// [`DOUBLE_CLICK`](super::DOUBLE_CLICK), is a double-click: it selects the
    /// whole row instead of anchoring a drag. Status lines are one atomic string —
    /// an error with its `source()` chain, a path, a git summary — and picking the
    /// whole thing up is the common case that a drag makes fiddly.
    pub(super) fn begin_chrome_selection(
        &mut self,
        ev: MouseEvent,
        now: std::time::Instant,
    ) -> Vec<Effect> {
        let Some((y, col)) = self.chrome_col_at(ev) else {
            return Vec::new();
        };
        let pressed = self.chrome_press(ev);
        let whole_row = super::is_double_click(self.view.last_chrome_click, pressed, now);
        self.view.last_chrome_click = Some((pressed, now));
        if whole_row && self.on_agent_hud(y) {
            // The strip's double-click opens its dump; a drag still copies.
            self.view.last_chrome_click = None;
            self.view.chrome_selection = None;
            self.view.mouse_selection = None;
            return self.cmd_agent_hud("dump");
        }
        self.view.chrome_selection = Some(ChromeSelection {
            y,
            anchor_col: col,
            focus_col: col,
            whole_row,
        });
        self.view.mouse_selection = Some(MouseDragTarget::Chrome);
        Vec::new()
    }

    /// What a press at `ev`, on a chrome row, is on.
    fn chrome_press(&self, ev: MouseEvent) -> super::ChromePress {
        super::ChromePress {
            y: ev.row,
            on_session: self.status_segment_under(ev) == Some(StatusSegment::Session),
        }
    }

    /// A press on the session's name: the second of a double-click opens the `:`
    /// line to rename it, and any other is one on the bar's text.
    pub(super) fn press_session_name(
        &mut self,
        ev: MouseEvent,
        now: std::time::Instant,
    ) -> Vec<Effect> {
        let pressed = self.chrome_press(ev);
        if !super::is_double_click(self.view.last_chrome_click, pressed, now) {
            return self.begin_chrome_selection(ev, now);
        }
        self.view.last_chrome_click = None;
        self.view.chrome_selection = None;
        self.view.mouse_selection = None;
        self.open_command_line_holding(self.session_name_line())
    }

    /// Extend it. The pointer is clamped to the row it started on: these surfaces
    /// are one row each, so drifting vertically mid-drag should widen the selection
    /// rather than abandon it.
    pub(super) fn extend_chrome_selection(&mut self, ev: MouseEvent) -> Vec<Effect> {
        let Some(sel) = self.view.chrome_selection else {
            return Vec::new();
        };
        let col = {
            let rows = self.view.chrome_rows.borrow();
            let Some(row) = rows.iter().find(|r| r.y == sel.y) else {
                return Vec::new();
            };
            ev.column.saturating_sub(row.x)
        };
        if let Some(s) = self.view.chrome_selection.as_mut() {
            s.focus_col = col;
        }
        Vec::new()
    }

    /// Copy the selected columns, keeping the highlight up.
    ///
    /// A press that never moved is a click, not a selection — the highlight is
    /// dropped and the clipboard left alone, matching every other surface. That is
    /// also why this replaced click-copies-everything: a click now does nothing
    /// surprising.
    pub(super) fn finish_chrome_selection(&mut self, ev: MouseEvent) -> Vec<Effect> {
        self.view.mouse_selection = None;
        self.extend_chrome_selection(ev);
        let Some(sel) = self.view.chrome_selection else {
            return Vec::new();
        };
        if sel.anchor_col == sel.focus_col && !sel.whole_row {
            self.view.chrome_selection = None;
            return Vec::new();
        }
        let (lo, hi) = sel.range();
        let (text, whole_row) = {
            let rows = self.view.chrome_rows.borrow();
            let Some(row) = rows.iter().find(|r| r.y == sel.y) else {
                return Vec::new();
            };
            let selected = crate::ui::line_select::text_between_columns(
                &row.line,
                usize::from(lo),
                usize::from(hi),
            );
            // The echo lands on the flash row. If that's the row just copied
            // from, carry its full text so the confirmation appends to the
            // message instead of replacing it with a fragment of itself.
            let whole_row = self
                .selection_row_is_the_flash_row(sel.y)
                .then(|| crate::ui::line_select::text_between_columns(&row.line, 0, usize::MAX));
            (selected, whole_row)
        };
        // A row copied from twice already carries the marker the first copy
        // echoed onto it. It is spyc's annotation, not the line's content — it
        // belongs on neither the clipboard nor the front of a second marker.
        let text = crate::app::effect::strip_copy_marker(text.trim()).to_string();
        let whole_row =
            whole_row.map(|row| crate::app::effect::strip_copy_marker(row.trim_end()).to_string());
        if text.is_empty() {
            return Vec::new();
        }
        vec![Effect::CopyToClipboard {
            text,
            ok: super::super::effect::ClipMsg::StatusLine { whole_row },
        }]
    }

    /// Is `y` the row a flash echo will be drawn on? True only while a flash is
    /// actually up: that's the case where copying from the row and echoing to it
    /// collide. `render_prompt_line` owns this row, so its rect is the authority
    /// on where it is (in a vsplit it is narrowed, never moved sideways).
    fn selection_row_is_the_flash_row(&self, y: u16) -> bool {
        if self.state.flash.is_none() {
            return false;
        }
        let (cols, rows) = self.view.term_size;
        self.frame_layout(Rect::new(0, 0, cols, rows)).prompt.y == y
    }

    /// Translate the pointer into the pane's own grid coordinates, clamped into it.
    ///
    /// Clamped rather than rejected outside the rect: dragging a little past the
    /// pane's edge is normal, and it should extend to the edge cell instead of
    /// stalling. `None` only when there is no pane rect at all.
    fn pane_cell_at(&self, ev: MouseEvent) -> Option<(u16, u16)> {
        let (cols, rows) = self.view.term_size;
        let pane = self.frame_layout(Rect::new(0, 0, cols, rows)).pane?;
        if pane.width == 0 || pane.height == 0 {
            return None;
        }
        let col = ev.column.clamp(pane.x, pane.x + pane.width - 1) - pane.x;
        let row = ev.row.clamp(pane.y, pane.y + pane.height - 1) - pane.y;
        Some((row, col))
    }

    /// Anchor a pane text selection where the pointer pressed.
    ///
    /// With `click`, the press is kept: a release where it began hands it to the
    /// child as a click ([`super::route::MouseSink::FocusAndHoldPress`]).
    pub(super) fn begin_pane_selection(&mut self, ev: MouseEvent, click: bool) -> Vec<Effect> {
        let Some(cell) = self.pane_cell_at(ev) else {
            return Vec::new();
        };
        if let Some(tabs) = self.runtime.project_mut().pane_tabs.as_mut() {
            tabs.active_mut().tell_held_size();
        }
        let Some(tabs) = self.runtime.project().pane_tabs.as_ref() else {
            return Vec::new();
        };
        let frame = Rect::new(0, 0, self.view.term_size.0, self.view.term_size.1);
        let layout = self.frame_layout(frame);
        let Some(area) = layout.pane else {
            return Vec::new();
        };
        let Some(screen) = tabs
            .active()
            .with_screen(crate::pane::snapshot::ScreenSnapshot::capture)
        else {
            self.clear_pane_selection();
            return Vec::new();
        };
        use crate::pane::engine::TerminalScreen as _;
        if screen.size() != (area.height, area.width) {
            return Vec::new();
        }
        self.view.pane_selection_snapshot = Some(super::PaneSelectionSnapshot {
            tab_id: tabs.active_info().id.clone(),
            term_size: self.view.term_size,
            area,
            screen,
            frame,
            layout,
            click: click.then_some(ev),
            last_event: std::time::Instant::now(),
        });
        self.view.pane_selection = Some((cell, cell));
        self.view.mouse_selection = Some(MouseDragTarget::Pane);
        Vec::new()
    }

    /// Extend it to the pointer.
    pub(super) fn extend_pane_selection(&mut self, ev: MouseEvent) -> Vec<Effect> {
        if let Some(held) = self.view.pane_selection_snapshot.as_mut() {
            held.last_event = std::time::Instant::now();
        }
        if let Some(cell) = self.pane_cell_at(ev)
            && let Some((_, focus)) = self.view.pane_selection.as_mut()
        {
            *focus = cell;
        }
        Vec::new()
    }

    /// Copy the selected grid text, keeping the highlight up.
    ///
    /// A press that never moved is a click, not a selection: the highlight is
    /// dropped and the clipboard left alone, matching the pager, and a kept
    /// press reaches the child with this release. Ordering happens
    /// here (`(row, col)` pairs, not per-axis) so a backwards drag copies the same
    /// text as the forward one.
    pub(super) fn finish_pane_selection(&mut self, ev: MouseEvent) -> Vec<Effect> {
        let (cols, rows) = self.view.term_size;
        let area = self.frame_layout(Rect::new(0, 0, cols, rows)).pane;
        if self.pane_drag_screen(area).is_none() {
            self.clear_pane_selection();
            return Vec::new();
        }
        // Hit-tested while the press-time layout still holds.
        if let Some(cell) = self.pane_cell_at(ev)
            && let Some((_, focus)) = self.view.pane_selection.as_mut()
        {
            *focus = cell;
        }
        self.view.mouse_selection = None;
        let Some((a, b)) = self.view.pane_selection else {
            return Vec::new();
        };
        if a == b {
            let click = self
                .view
                .pane_selection_snapshot
                .as_ref()
                .and_then(|held| held.click);
            self.clear_pane_selection();
            return click.map_or_else(Vec::new, |press| self.click_through(press, ev));
        }
        let (start, end) = if a.0 < b.0 || (a.0 == b.0 && a.1 <= b.1) {
            (a, b)
        } else {
            (b, a)
        };
        let Some(tabs) = self.runtime.project().pane_tabs.as_ref() else {
            return Vec::new();
        };
        let snapshot = self
            .view
            .pane_selection_snapshot
            .as_ref()
            .expect("the drag was validated above");
        let text = crate::pane::selection_text(&snapshot.screen, start, end);
        if tabs.active().selection_text(start, end) != text {
            // Release resumes the live grid. Do not paint the held selection over
            // different text, even though its original bytes are already captured.
            self.clear_pane_selection();
        }
        if text.trim().is_empty() {
            return Vec::new();
        }
        vec![Effect::CopyToClipboard {
            text,
            ok: super::super::effect::ClipMsg::PaneLines,
        }]
    }

    /// Hand a kept press and its release to the child, as the click they were.
    fn click_through(&mut self, press: MouseEvent, release: MouseEvent) -> Vec<Effect> {
        let frame = Rect::new(0, 0, self.view.term_size.0, self.view.term_size.1);
        let layout = self.frame_layout(frame);
        let mut effects = self.forward_to_child(press, &layout);
        effects.extend(self.forward_release(release, MouseButton::Left, frame));
        effects
    }

    /// The layout a live pane drag was pressed in, for `frame`: whatever would
    /// move or resize the pane waits for the release, so the text under the
    /// pointer holds still (#1098). A resized terminal or another tab in front
    /// ends the hold, and the drag with it ([`Self::pane_drag_screen`]).
    pub(in crate::app) fn held_drag_layout(&self, frame: Rect) -> Option<crate::app::FrameLayout> {
        if self.view.mouse_selection != Some(MouseDragTarget::Pane) {
            return None;
        }
        let held = self.view.pane_selection_snapshot.as_ref()?;
        let tabs = self.runtime.project().pane_tabs.as_ref()?;
        (held.tab_id == tabs.active_info().id && held.frame == frame).then_some(held.layout)
    }

    /// Drop a live pane drag that has heard no mouse event for
    /// [`super::HELD_DRAG_LIMIT`] by `now`. Returns whether it dropped one, and
    /// else when to look again.
    pub(in crate::app) fn expire_held_drag(&mut self, now: Instant) -> (bool, Option<Instant>) {
        if self.view.mouse_selection != Some(MouseDragTarget::Pane) {
            return (false, None);
        }
        let Some(held) = self.view.pane_selection_snapshot.as_ref() else {
            return (false, None);
        };
        let due = held.last_event + super::HELD_DRAG_LIMIT;
        if now < due {
            return (false, Some(due));
        }
        self.clear_pane_selection();
        (true, None)
    }

    /// [`Self::expire_held_drag`] on the loop's clock, arming its wake, then the
    /// label a drag holds (`held_label.rs`).
    pub(in crate::app) fn settle_held_drag(
        &mut self,
        now: Instant,
        ctx: &mut crate::app::run::RunCtx,
    ) -> bool {
        use crate::app::scheduler::Deadline;
        let (dropped, due) = self.expire_held_drag(now);
        match due {
            Some(due) => ctx.scheduler.arm(Deadline::HeldDrag, due),
            None => ctx.scheduler.disarm(Deadline::HeldDrag),
        }
        self.settle_held_label(now, ctx);
        dropped
    }

    /// Retire the grid and its gesture together so a late release cannot copy.
    pub(in crate::app) fn clear_pane_selection(&mut self) {
        self.view.pane_selection = None;
        self.view.pane_selection_snapshot = None;
        if self.view.mouse_selection == Some(MouseDragTarget::Pane) {
            self.view.mouse_selection = None;
        }
    }

    /// Only the pane and layout that received the press may show or copy this grid.
    pub(in crate::app) fn pane_drag_screen(
        &self,
        pane_area: Option<Rect>,
    ) -> Option<&crate::pane::snapshot::ScreenSnapshot> {
        let held = self.view.pane_selection_snapshot.as_ref()?;
        let tabs = self.runtime.project().pane_tabs.as_ref()?;
        (held.tab_id == tabs.active_info().id
            && held.term_size == self.view.term_size
            && Some(held.area) == pane_area)
            .then_some(&held.screen)
    }

    /// The row of `side`'s list under the pointer.
    pub(super) fn list_row_at(
        &self,
        side: crate::app::state::Side,
        ev: MouseEvent,
    ) -> Option<usize> {
        self.in_list(side, |list, area| list.row_at(area, ev.column, ev.row))
    }

    /// The row of `side`'s list whose claim mark is under the pointer.
    fn claim_mark_at(&self, side: crate::app::state::Side, ev: MouseEvent) -> Option<usize> {
        self.in_list(side, |list, area| list.mark_at(area, ev.column, ev.row))
    }

    /// Ask a `ListView` over a column's cached rows, and the rect the list is
    /// drawn into — the same pair the renderer builds, so a hit-test can't
    /// disagree with what's on screen.
    fn in_list(
        &self,
        side: crate::app::state::Side,
        ask: impl FnOnce(&crate::ui::list_view::ListView<'_>, Rect) -> Option<usize>,
    ) -> Option<usize> {
        use crate::app::state::Side;
        let (cols, rows) = self.view.term_size;
        let layout = self.frame_layout(Rect::new(0, 0, cols, rows));
        let (area, cached, commander) = match side {
            Side::Left => (
                layout.list,
                &self.view.project().cached_rows,
                self.state.col(side),
            ),
            Side::Right => (
                layout.right?,
                &self.view.project().right_cached_rows,
                self.state.get_col(side)?,
            ),
        };
        let list = crate::ui::list_view::ListView {
            rows: cached,
            claims: self.view.project().claims_of(side),
            cursor: commander.cursor.index,
            view_top: commander.cursor.view_top,
            no_rows: &[],
            focused: true,
            theme: &self.view.theme,
            selection: None,
        };
        ask(&list, area)
    }

    /// The column whose claim mark this press is on for the second time, as
    /// quick as a double-click, while what the first click opened may lie over
    /// it.
    fn mark_pressed_again(&self, ev: MouseEvent, now: Instant) -> Option<crate::app::state::Side> {
        let press = crossterm::event::MouseEventKind::Down(MouseButton::Left);
        let menu = self.view.chord_hint.as_ref()?.menu.as_ref()?;
        let (side, path, at) = self.view.last_list_click.as_ref()?;
        if ev.kind != press || !menu.is_claims {
            return None;
        }
        let row = self.claim_mark_at(*side, ev)?;
        let row = self.state.get_col(*side)?.rows.get(row)?;
        super::is_double_click(Some((path, *at)), &row.path, now).then_some(*side)
    }

    /// Anchor a row selection where the pointer pressed, and move the cursor there.
    ///
    /// Moving the cursor is deliberate: it is all that a click does, as only a
    /// drag copies. Claims the drag only if the press landed on a row, so a press in
    /// the gutter between columns leaves forwarding and focus untouched.
    ///
    /// A press on the row's claim mark is a row's press too, so a drag from there
    /// selects; let go on the same row, it opens who claimed it
    /// ([`Self::finish_row_selection`]).
    ///
    /// The second press of a double-click on one row does what `Enter` does there
    /// instead: see [`Self::open_double_clicked_row`].
    ///
    /// The modifier is read HERE rather than carried in the sink because it selects
    /// the copy's *content*, not its routing. Ctrl, not Shift — Shift is the
    /// terminal's own selection-bypass and is frequently consumed before spyc sees
    /// it.
    pub(super) fn begin_row_selection(
        &mut self,
        ev: MouseEvent,
        side: crate::app::state::Side,
        now: std::time::Instant,
    ) -> Vec<Effect> {
        // The rows are about to be another folder's.
        if self.folder_is_opening(side) {
            return Vec::new();
        }
        let Some(idx) = self.list_row_at(side, ev) else {
            return Vec::new();
        };
        let full_path = ev
            .modifiers
            .contains(crossterm::event::KeyModifiers::CONTROL);
        self.state.col_mut(side).cursor.index = idx;
        self.drop_keys_after_a_removal(side);
        if self.is_list_double_click(side, idx, now) {
            return self.open_double_clicked_row();
        }
        self.view.list_selection = Some(ListSelection {
            side,
            anchor: idx,
            focus: idx,
            full_path,
            on_mark: !full_path && self.claim_mark_at(side, ev).is_some(),
            pressed: (ev.column, ev.row),
        });
        self.view.mouse_selection = Some(MouseDragTarget::List(side));
        Vec::new()
    }

    /// Is this press on row `idx` of `side` the second of a double-click? Records
    /// it as the last press when it is not.
    fn is_list_double_click(
        &mut self,
        side: crate::app::state::Side,
        idx: usize,
        now: std::time::Instant,
    ) -> bool {
        let Some(path) = self.state.col(side).rows.get(idx).map(|r| r.path.clone()) else {
            return false;
        };
        let prev = self
            .view
            .last_list_click
            .as_ref()
            .map(|(s, p, at)| ((*s, p.as_path()), *at));
        if super::is_double_click(prev, (side, path.as_path()), now) {
            self.view.last_list_click = None;
            return true;
        }
        self.view.last_list_click = Some((side, path, now));
        false
    }

    /// Do what `Enter` does on the row under the cursor: go into a directory,
    /// open a file in the pager. The press's column already has the keyboard,
    /// and no drag starts, so the release copies nothing.
    fn open_double_clicked_row(&mut self) -> Vec<Effect> {
        self.view.list_selection = None;
        self.view.mouse_selection = None;
        match self.apply(&crate::keymap::Action::EnterOrDisplay) {
            Ok(effects) => effects,
            Err(e) => {
                self.state.flash_error(format!("open: {e:#}"));
                Vec::new()
            }
        }
    }

    /// Extend the row selection to the pointer, dragging the cursor with it.
    ///
    /// A pointer off the rows holds the selection where it was, matching the pager:
    /// drifting a few pixels past the last row mid-drag is normal, and collapsing
    /// there would read as a bug.
    pub(super) fn extend_row_selection(
        &mut self,
        ev: MouseEvent,
        side: crate::app::state::Side,
    ) -> Vec<Effect> {
        if let Some(idx) = self.list_row_at(side, ev) {
            if let Some(sel) = self.view.list_selection.as_mut() {
                sel.focus = idx;
                sel.on_mark &= idx == sel.anchor;
            }
            self.state.col_mut(side).cursor.index = idx;
        }

        Vec::new()
    }

    /// Copy the names (or absolute paths) of the rows dragged over and keep the
    /// highlight.
    ///
    /// Let go on the row that was pressed, it is a click, whatever way the pointer
    /// went meanwhile: it copies nothing and leaves nothing highlighted. So is one
    /// let go on the cell that was pressed, though the list changed under it.
    ///
    /// Paths are resolved from the LIVE listing here rather than captured at press
    /// time, so a selection can't paste stale paths after a refresh.
    pub(super) fn finish_row_selection(&mut self, ev: MouseEvent) -> Vec<Effect> {
        self.view.mouse_selection = None;
        let Some(sel) = self.view.list_selection else {
            return Vec::new();
        };
        if let Some(idx) = self.list_row_at(sel.side, ev)
            && let Some(s) = self.view.list_selection.as_mut()
        {
            s.focus = idx;
        }
        let sel = self.view.list_selection.expect("checked above");
        if sel.anchor == sel.focus || sel.pressed == (ev.column, ev.row) {
            self.view.list_selection = None;
            return if sel.on_mark && sel.anchor == sel.focus {
                self.open_claims_menu()
            } else {
                Vec::new()
            };
        }
        let (lo, hi) = sel.range();
        let commander = self.state.col(sel.side);
        let picked: Vec<String> = commander
            .rows
            .iter()
            .skip(lo)
            .take(hi.saturating_sub(lo) + 1)
            .map(|r| {
                if sel.full_path {
                    crate::remote::far_path::copied(&r.path)
                } else {
                    r.display.clone()
                }
            })
            .collect();
        if picked.is_empty() {
            return Vec::new();
        }
        let count = picked.len();
        vec![Effect::CopyToClipboard {
            text: picked.join("\n"),
            ok: super::super::effect::ClipMsg::ListNames {
                count,
                paths: sel.full_path,
            },
        }]
    }
}

#[cfg(test)]
mod tests {

    use crate::app::App;
    use crate::app::pager_handler::PagerSlot;
    use crate::app::state::Side;

    use crate::ui::pager::{PagerView, VisualKind};
    use crossterm::event::{KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
    use ratatui::layout::Rect;
    // ── pager selection: begin / extend / finish (App methods, not the pure
    // `route_mouse` decision) ──────────────────────────────────────────────

    use crate::app::Effect;

    /// A pager mounted at a known, small content rect — as if it had just
    /// rendered — with enough lines to scroll. Lines are single chars at a
    /// known width so column math in the tests is easy to check by hand.
    fn mounted_pager() -> PagerView {
        let mut view = PagerView::new_plain("t", (0..10).map(|i| format!("line{i}")).collect());
        // Small on purpose: a 2-row viewport out of 10 lines guarantees both
        // "past the bottom" and "past the top" are reachable within a few
        // Drag events, without wrap complicating the row math.
        view.wrap = false;
        view.show_line_numbers = false;
        view.last_content_area.set(Rect::new(0, 0, 10, 2));
        view.last_viewport_h.set(2);
        view
    }

    fn app_with_pager(view: PagerView) -> App {
        let tmp = tempfile::tempdir().expect("tempdir");
        // `test_app` reads/writes under the state root; leak the tempdir for
        // the test's lifetime rather than threading a closure through every
        // call site below.
        let path = tmp.keep();
        crate::state::with_state_root(&path, || {
            let mut app = App::test_app(path.clone());
            app.view.project_mut().pager = Some(view);
            app
        })
    }

    fn left_down(col: u16, row: u16) -> MouseEvent {
        MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: col,
            row,
            modifiers: KeyModifiers::NONE,
        }
    }

    fn left_drag(col: u16, row: u16) -> MouseEvent {
        MouseEvent {
            kind: MouseEventKind::Drag(MouseButton::Left),
            column: col,
            row,
            modifiers: KeyModifiers::NONE,
        }
    }

    fn left_up(col: u16, row: u16) -> MouseEvent {
        MouseEvent {
            kind: MouseEventKind::Up(MouseButton::Left),
            column: col,
            row,
            modifiers: KeyModifiers::NONE,
        }
    }

    /// The headline fix: a drag held past the BOTTOM edge scrolls the pager
    /// toward the pointer and keeps extending, rather than freezing once the
    /// pointer leaves the content rect — which is what made the pager seem to
    /// hand the gesture off to whatever is on screen below it.
    #[test]
    fn drag_past_the_bottom_edge_scrolls_and_keeps_extending() {
        let mut app = app_with_pager(mounted_pager());
        app.begin_pager_selection(left_down(0, 0), PagerSlot::Modal);
        let before = app.view.project().pager.as_ref().unwrap().scroll;

        // Row 5 is three rows past the 2-row viewport — squarely "in the pane".
        app.extend_pager_selection(left_drag(0, 5));

        let view = app.view.project().pager.as_ref().expect("still mounted");
        assert!(
            view.scroll > before,
            "a drag past the bottom edge must scroll the pager, not freeze it"
        );
        let sel = view
            .visual
            .expect("selection survives a drag past the edge");
        assert!(
            sel.cursor > sel.anchor,
            "the selection must keep growing, not stick at the edge"
        );
    }

    /// The symmetric case: past the TOP edge scrolls up. The rect is offset
    /// from row 0 specifically so there is screen space above it to drag into.
    #[test]
    fn drag_past_the_top_edge_scrolls_up() {
        let mut view = mounted_pager();
        view.scroll = 5; // start mid-document so there's room to scroll up
        view.last_content_area.set(Rect::new(0, 3, 10, 2)); // rows 3-4; row 0 is "above"
        let mut app = app_with_pager(view);
        app.begin_pager_selection(left_down(0, 3), PagerSlot::Modal);

        app.extend_pager_selection(left_drag(0, 0));

        let view = app.view.project().pager.as_ref().expect("still mounted");
        assert!(view.scroll < 5, "a drag past the top edge must scroll up");
    }

    /// A pointer beside (not above/below) the rect clamps horizontally and
    /// keeps extending — it must not require the drag to stay inside the box
    /// pixel-perfectly to keep selecting.
    #[test]
    fn drag_beyond_the_right_edge_clamps_without_scrolling() {
        let mut app = app_with_pager(mounted_pager());
        app.begin_pager_selection(left_down(0, 0), PagerSlot::Modal);
        let scroll_before = app.view.project().pager.as_ref().unwrap().scroll;

        app.extend_pager_selection(left_drag(50, 0)); // same row, way past the right edge

        let view = app.view.project().pager.as_ref().expect("still mounted");
        assert_eq!(
            view.scroll, scroll_before,
            "a horizontal miss must not scroll"
        );
        let sel = view.visual.expect("still selecting");
        // The rect's right edge (col 9) clamps first, and THEN `hit_test` clamps
        // again to the line's own length ("line0" is 5 chars, max index 4) — the
        // same end-of-line behaviour `hit_test_clamps_past_end_of_line` pins.
        assert_eq!(
            sel.cursor_col, 4,
            "clamped into the rect, then to end-of-line"
        );
    }

    /// The other half of the report: releasing after a real drag must leave
    /// the selection highlighted (the terminal-native "it just sits there"
    /// contract), not clear it — while still copying and reporting the count.
    #[test]
    fn release_after_a_drag_copies_and_keeps_the_highlight() {
        let mut app = app_with_pager(mounted_pager());
        app.begin_pager_selection(left_down(0, 0), PagerSlot::Modal);
        app.extend_pager_selection(left_drag(3, 1));

        let effects = app.finish_pager_selection(left_up(3, 1));

        assert!(
            matches!(effects.as_slice(), [Effect::CopyToPagerClipboard { .. }]),
            "a real drag must copy on release: {effects:?}"
        );
        let sel = app
            .view
            .project()
            .pager
            .as_ref()
            .and_then(|v| v.visual)
            .expect("selection must survive the copy, unlike the keyboard `y` contract");
        assert_eq!(sel.kind, VisualKind::Char);
    }

    /// Text dragged out of a file that isn't all UTF-8 says so when a mark
    /// stands for some of it, as `y` does (#2486).
    #[test]
    fn a_drag_over_a_mark_says_the_file_has_other_bytes_there() {
        for (line, marks) in [("caf\u{fffd}", true), ("cafe", false)] {
            let mut view = mounted_pager();
            view.lines[0] = line.to_owned().into();
            view.not_utf8 = true;
            let mut app = app_with_pager(view);
            app.begin_pager_selection(left_down(0, 0), PagerSlot::Modal);
            app.extend_pager_selection(left_drag(3, 0));
            let effects = app.finish_pager_selection(left_up(3, 0));
            let [Effect::CopyToPagerClipboard { text, ok_msg }] = effects.as_slice() else {
                panic!("a drag copies: {effects:?}");
            };
            assert_eq!(text, line);
            assert_eq!(ok_msg.contains("UTF-8"), marks, "{ok_msg}");
        }
    }

    /// [`mounted_pager`] with a transcript's time gutter, so its text starts
    /// `TIME_GUTTER_COLS` cells right of the content rect's left edge.
    fn timed_pager() -> PagerView {
        let mut view = mounted_pager();
        view.last_content_area.set(Rect::new(0, 0, 20, 2));
        view.display_only.set_time(0, "09:00".to_owned());
        view
    }

    /// The text column `n` cells into a [`timed_pager`]'s body.
    fn text_col(n: u16) -> u16 {
        u16::try_from(crate::ui::pager::TIME_GUTTER_COLS).expect("a narrow gutter") + n
    }

    /// A release over the time gutter selects to the start of that row, as
    /// one left of the box does, rather than stopping at the last text cell
    /// the pointer crossed (#2292).
    #[test]
    fn a_drag_released_over_the_time_gutter_reaches_that_rows_first_character() {
        let mut app = app_with_pager(timed_pager());
        app.begin_pager_selection(left_down(text_col(2), 0), PagerSlot::Modal);

        let effects = app.finish_pager_selection(left_up(2, 1));

        let [Effect::CopyToPagerClipboard { text, .. }] = effects.as_slice() else {
            panic!("the drag selected text, so its release copies it: {effects:?}");
        };
        assert_eq!(text, "ne0\nl");
    }

    /// A drag that moves over the time gutter extends the selection to the
    /// start of the row it is on.
    #[test]
    fn a_drag_over_the_time_gutter_extends_to_that_rows_first_character() {
        let mut app = app_with_pager(timed_pager());
        app.begin_pager_selection(left_down(text_col(2), 0), PagerSlot::Modal);

        app.extend_pager_selection(left_drag(1, 1));

        let sel = app
            .view
            .project()
            .pager
            .as_ref()
            .and_then(|v| v.visual)
            .expect("still selecting");
        assert_eq!((sel.cursor, sel.cursor_col), (1, 0));
    }

    /// A press that never moves is a plain click: no copy, and no stray
    /// zero-width highlight left behind.
    #[test]
    fn release_without_motion_is_a_click_not_a_selection() {
        let mut app = app_with_pager(mounted_pager());
        app.begin_pager_selection(left_down(2, 0), PagerSlot::Modal);

        let effects = app.finish_pager_selection(left_up(2, 0));

        assert!(effects.is_empty(), "a plain click must not copy anything");
        assert!(
            app.view.project().pager.as_ref().unwrap().visual.is_none(),
            "a plain click must not leave a stray highlight"
        );
    }
    // ── file list + status bar selection ─────────────────────────────────

    /// The `Row`s the renderer would have cached for `rows`. Built here rather than
    /// via `build_rows` (scoped to `app::render`) so the test doesn't widen
    /// production visibility; `row_at` only reads `len` and `display`.
    fn cached_for(rows: &[crate::app::RowData]) -> Vec<crate::ui::list_view::Row> {
        rows.iter()
            .map(|rd| crate::ui::list_view::Row {
                display: rd.display.clone(),
                kind: rd.kind,
                picked: false,
                taken: false,
                deleted: false,
                away: false,
                git_status: crate::ui::list_view::GitFileStatus::clean(),
                pending_delete: false,
            })
            .collect()
    }

    /// A list drag copies the dragged rows' NAMES, and with Ctrl held their absolute
    /// PATHS — the modifier is read at press time because it selects the copy's
    /// content, not its routing.
    ///
    /// Ctrl and not Shift: Shift is the terminal's own selection-bypass modifier and
    /// is frequently consumed before spyc ever sees the event.
    #[test]
    fn a_list_drag_copies_names_or_full_paths_with_ctrl() {
        use crossterm::event::KeyModifiers;

        for (mods, want_paths) in [(KeyModifiers::NONE, false), (KeyModifiers::CONTROL, true)] {
            let tmp = tempfile::tempdir().expect("tempdir").keep();
            let effects = crate::state::with_state_root(&tmp, || {
                let mut app = App::test_app(tmp.clone());
                app.state.active_project_mut().left.rows = ["alpha.rs", "beta.rs", "gamma.rs"]
                    .iter()
                    .map(|n| crate::app::RowData {
                        path: tmp.join(n),
                        display: (*n).to_string(),
                        kind: crate::fs::EntryKind::File,
                        deleted: false,
                        away: false,
                        entry_id: None,
                    })
                    .collect();
                // Geometry the renderer would have settled.
                app.view.term_size = (80, 24);
                app.view.project_mut().cached_rows =
                    cached_for(&app.state.active_project().left.rows);

                let at = |kind, row, m| MouseEvent {
                    kind,
                    column: 0,
                    row,
                    modifiers: m,
                };
                app.begin_row_selection(
                    at(MouseEventKind::Down(MouseButton::Left), 1, mods),
                    Side::Left,
                    std::time::Instant::now(),
                );
                app.extend_row_selection(
                    at(MouseEventKind::Drag(MouseButton::Left), 3, mods),
                    Side::Left,
                );
                app.finish_row_selection(at(MouseEventKind::Up(MouseButton::Left), 3, mods))
            });

            let [Effect::CopyToClipboard { text, .. }] = effects.as_slice() else {
                panic!("expected one clipboard copy, got {effects:?}");
            };
            let lines: Vec<&str> = text.lines().collect();
            if want_paths {
                assert!(
                    lines.iter().all(|l| l.starts_with('/')),
                    "Ctrl held must copy absolute paths, got {lines:?}"
                );
                assert!(lines.iter().any(|l| l.ends_with("alpha.rs")));
            } else {
                assert!(
                    lines.iter().all(|l| !l.contains('/')),
                    "without Ctrl must copy bare names, got {lines:?}"
                );
            }
            assert!(lines.len() > 1, "a drag across rows selects a range");
        }
    }

    /// The highlight survives the copy, so it's visible and a follow-up yank can
    /// still find it — the same contract the pager's selection has.
    #[test]
    fn a_list_selection_persists_after_the_copy() {
        use crossterm::event::KeyModifiers;
        let tmp = tempfile::tempdir().expect("tempdir").keep();
        crate::state::with_state_root(&tmp, || {
            let mut app = App::test_app(tmp.clone());
            app.state.active_project_mut().left.rows = (0..4)
                .map(|i| crate::app::RowData {
                    path: tmp.join(format!("f{i}")),
                    display: format!("f{i}"),
                    kind: crate::fs::EntryKind::File,
                    deleted: false,
                    away: false,
                    entry_id: None,
                })
                .collect();
            app.view.term_size = (80, 24);
            app.view.project_mut().cached_rows = cached_for(&app.state.active_project().left.rows);
            let at = |kind, row| MouseEvent {
                kind,
                column: 0,
                row,
                modifiers: KeyModifiers::NONE,
            };
            // Screen row 1 is the list's first row — row 0 is the status bar, which
            // `row_at` correctly refuses.
            app.begin_row_selection(
                at(MouseEventKind::Down(MouseButton::Left), 1),
                Side::Left,
                std::time::Instant::now(),
            );
            app.extend_row_selection(at(MouseEventKind::Drag(MouseButton::Left), 3), Side::Left);
            let _ = app.finish_row_selection(at(MouseEventKind::Up(MouseButton::Left), 3));

            let sel = app
                .view
                .list_selection
                .expect("highlight must survive the copy");
            assert_eq!(sel.range(), (0, 2));
            assert!(
                app.view.mouse_selection.is_none(),
                "the drag itself must end, even though the selection stays"
            );
        });
    }
    // ── pane text selection (a child that ignores mouse) ──────────────────

    /// A mouse selection holds POSITIONS, not content, so the next keyboard action
    /// must retire it — otherwise navigating away leaves a highlight band sitting on
    /// whatever file now occupies those row indices, which is how this was reported.
    ///
    /// The pager's `visual` selection is exempt: it's modal by request, so `j`/`k`
    /// extend it and `Esc` cancels.
    #[test]
    fn a_key_retires_a_mouse_selection_but_not_the_pagers_visual_mode() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

        let tmp = tempfile::tempdir().expect("tempdir").keep();
        crate::state::with_state_root(&tmp, || {
            let mut app = App::test_app(tmp.clone());
            app.view.list_selection = Some(super::ListSelection {
                side: Side::Left,
                anchor: 1,
                focus: 3,
                full_path: false,
                on_mark: false,
                pressed: (0, 2),
            });
            app.view.pane_selection = Some(((0, 0), (2, 4)));
            app.view.chrome_selection = Some(super::ChromeSelection {
                y: 0,
                anchor_col: 2,
                focus_col: 8,
                whole_row: false,
            });

            let mut pager = PagerView::new_plain("p", vec!["a".into(), "b".into()]);
            pager.visual = Some(crate::ui::pager::VisualSelection {
                anchor: 0,
                cursor: 1,
                anchor_col: 0,
                cursor_col: 0,
                kind: VisualKind::Char,
            });
            app.view.project_mut().pager = Some(pager);

            let _ = app.handle_key(KeyEvent::new(KeyCode::Char('j'), KeyModifiers::NONE));

            assert!(
                app.view.list_selection.is_none(),
                "a keypress must retire the list selection"
            );
            assert!(
                app.view.pane_selection.is_none(),
                "a keypress must retire the pane selection"
            );
            assert!(
                app.view.chrome_selection.is_none(),
                "a keypress must retire the chrome selection"
            );
            assert!(
                app.view
                    .project()
                    .pager
                    .as_ref()
                    .and_then(|v| v.visual)
                    .is_some(),
                "the pager's visual mode is modal and must survive"
            );
        });
    }
    /// End-to-end: a drag across part of a chrome line copies exactly those columns
    /// — the point of the feature being substring selection rather than
    /// copy-the-whole-line (so you can take just a session id or a branch name).
    #[test]
    fn a_chrome_drag_copies_only_the_dragged_columns() {
        use crossterm::event::KeyModifiers;
        let tmp = tempfile::tempdir().expect("tempdir").keep();
        crate::state::with_state_root(&tmp, || {
            let mut app = App::test_app(tmp.clone());
            // Stand in for what the renderer records: one chrome row at y=0, x=0,
            // spanning a full-width frame.
            app.view
                .chrome_rows
                .borrow_mut()
                .push(crate::app::mouse::ChromeRow {
                    y: 0,
                    x: 0,
                    width: 80,
                    line: ratatui::text::Line::from(vec![
                        ratatui::text::Span::raw("spyc"),
                        ratatui::text::Span::raw("|"),
                        ratatui::text::Span::raw("main*"),
                    ]),
                });
            let at = |kind, col| MouseEvent {
                kind,
                column: col,
                row: 0,
                modifiers: KeyModifiers::NONE,
            };
            // Drag columns 5..9 — "main*", crossing no segment seam of its own but
            // starting past two.
            app.begin_chrome_selection(
                at(MouseEventKind::Down(MouseButton::Left), 5),
                std::time::Instant::now(),
            );
            app.extend_chrome_selection(at(MouseEventKind::Drag(MouseButton::Left), 9));
            let effects = app.finish_chrome_selection(at(MouseEventKind::Up(MouseButton::Left), 9));

            let [Effect::CopyToClipboard { text, .. }] = effects.as_slice() else {
                panic!("expected one clipboard copy, got {effects:?}");
            };
            assert_eq!(text, "main*");
            assert!(
                app.view.chrome_selection.is_some(),
                "the highlight stays up after the copy, like the other surfaces"
            );
        });
    }

    /// Dragging part of a live FLASH copies the fragment but echoes the whole
    /// message, so the message survives being copied from. Reported from a real
    /// drag over `directory not found, returning to project home`: the echo
    /// replaced the line with the fragment, and because the highlight holds
    /// COLUMNS the surviving text appeared to jump left under it.
    ///
    /// Drawn through a real frame rather than a hand-pushed `ChromeRow`, because
    /// the bug is in which row the echo lands on relative to the row copied from —
    /// a fabricated row can't tell those apart.
    #[test]
    fn copying_part_of_a_flash_echoes_the_whole_flash() {
        use crossterm::event::KeyModifiers;
        use ratatui::{Terminal, backend::TestBackend};

        let tmp = tempfile::tempdir().expect("tempdir").keep();
        crate::state::with_state_root(&tmp, || {
            let mut app = App::test_app(tmp.clone());
            let whole = "directory not found, returning to project home";
            app.state.flash_info(whole);
            // Hit-testing resolves the layout from `term_size` (the resize handler
            // keeps it current in production), so it must match the frame drawn.
            app.view.term_size = (100, 24);

            // One real frame, so the flash row records itself where it is drawn.
            let mut terminal = Terminal::new(TestBackend::new(100, 24)).expect("backend");
            terminal.draw(|f| app.render(f)).expect("draw");
            let flash_y = {
                let rows = app.view.chrome_rows.borrow();
                rows.iter()
                    .find(|r| {
                        crate::ui::line_select::text_between_columns(&r.line, 0, usize::MAX)
                            .contains("returning to project")
                    })
                    .map(|r| r.y)
                    .expect("the flash row was recorded")
            };

            let at = |kind, col| MouseEvent {
                kind,
                column: col,
                row: flash_y,
                modifiers: KeyModifiers::NONE,
            };
            // The reported drag: from "found" (col 14) to just past "project".
            app.begin_chrome_selection(
                at(MouseEventKind::Down(MouseButton::Left), 14),
                std::time::Instant::now(),
            );
            app.extend_chrome_selection(at(MouseEventKind::Drag(MouseButton::Left), 41));
            let effects =
                app.finish_chrome_selection(at(MouseEventKind::Up(MouseButton::Left), 41));

            let [Effect::CopyToClipboard { text, ok }] = effects.as_slice() else {
                panic!("expected one clipboard copy, got {effects:?}");
            };
            assert_eq!(
                text, "found, returning to project",
                "the clipboard still gets exactly the dragged columns"
            );
            let crate::app::effect::ClipMsg::StatusLine { whole_row } = ok else {
                panic!("a chrome copy must echo as a status line, got {ok:?}");
            };
            assert_eq!(
                whole_row.as_deref(),
                Some(whole),
                "the echo carries the whole message, so copying from it doesn't erase it"
            );
        });
    }

    /// Reported: copying the flash row a second time produced
    /// `…then confirm to clear (c… (copied)` — the message rewritten shorter, with
    /// the first copy's marker chopped mid-word and a second one stacked behind it.
    ///
    /// Two compounding causes, both pinned here: the echo capped the whole row at
    /// 60 chars (so it re-truncated the very line it was preserving), and nothing
    /// stripped the marker the previous copy had written onto that row.
    ///
    /// Round-trips through the real `success` formatter, because the bug only
    /// exists across the two copies — each one alone looks correct.
    #[test]
    fn copying_a_flash_twice_neither_nests_the_marker_nor_truncates_it() {
        use crossterm::event::KeyModifiers;
        use ratatui::{Terminal, backend::TestBackend};

        let tmp = tempfile::tempdir().expect("tempdir").keep();
        crate::state::with_state_root(&tmp, || {
            let mut app = App::test_app(tmp.clone());
            // The reported message, longer than the 60-char preview cap so a
            // capped echo would visibly eat it.
            let whole = "graveyard is using 100 MB of 500 MB — oldest entries auto-move to the system trash";
            assert!(whole.chars().count() > 60, "or the cap is never exercised");
            app.state.flash_info(whole);
            app.view.term_size = (120, 24);

            let mut terminal = Terminal::new(TestBackend::new(120, 24)).expect("backend");
            let copy_once = |app: &mut App, terminal: &mut Terminal<TestBackend>| -> String {
                terminal.draw(|f| app.render(f)).expect("draw");
                let flash_y = {
                    let rows = app.view.chrome_rows.borrow();
                    rows.iter()
                        .find(|r| {
                            crate::ui::line_select::text_between_columns(&r.line, 0, usize::MAX)
                                .contains("graveyard is using")
                        })
                        .map(|r| r.y)
                        .expect("the flash row was recorded")
                };
                let at = |kind, col| MouseEvent {
                    kind,
                    column: col,
                    row: flash_y,
                    modifiers: KeyModifiers::NONE,
                };
                app.begin_chrome_selection(
                    at(MouseEventKind::Down(MouseButton::Left), 0),
                    std::time::Instant::now(),
                );
                app.extend_chrome_selection(at(MouseEventKind::Drag(MouseButton::Left), 18));
                let effects =
                    app.finish_chrome_selection(at(MouseEventKind::Up(MouseButton::Left), 18));
                let [Effect::CopyToClipboard { text, ok }] = effects.as_slice() else {
                    panic!("expected one clipboard copy, got {effects:?}");
                };
                // What `run_effects` does on a successful write — the echo becomes
                // the flash, which is the row the NEXT copy reads back.
                let echo = ok.success(text);
                app.state.flash_info(echo.clone());
                echo
            };

            let first = copy_once(&mut app, &mut terminal);
            assert_eq!(
                first,
                format!("{whole}{}", crate::app::effect::COPY_MARKER),
                "the whole row is echoed intact — capping it here is what shortened \
                 the message every time it was copied"
            );

            let second = copy_once(&mut app, &mut terminal);
            assert_eq!(
                second, first,
                "copying the echo again is idempotent: one marker, same message"
            );
            assert_eq!(
                second.matches(crate::app::effect::COPY_MARKER).count(),
                1,
                "the marker must not stack"
            );
            assert!(!second.contains('…'), "nothing is truncated: {second}");
        });
    }

    /// Double-click on a chrome row selects and copies the whole row. Status lines
    /// are one atomic string — an error with its `source()` chain, a path, a git
    /// summary — and dragging column-perfectly across one is fiddly.
    #[test]
    fn a_double_click_copies_the_whole_chrome_row() {
        use crossterm::event::KeyModifiers;
        let tmp = tempfile::tempdir().expect("tempdir").keep();
        crate::state::with_state_root(&tmp, || {
            let mut app = App::test_app(tmp.clone());
            // One time for every press: a double-click is two presses close in time.
            let t0 = std::time::Instant::now();
            app.view
                .chrome_rows
                .borrow_mut()
                .push(crate::app::mouse::ChromeRow {
                    y: 0,
                    x: 0,
                    width: 80,
                    line: ratatui::text::Line::from(vec![
                        ratatui::text::Span::raw("spyc"),
                        ratatui::text::Span::raw("|"),
                        ratatui::text::Span::raw("main*"),
                    ]),
                });
            let at = |kind, col| MouseEvent {
                kind,
                column: col,
                row: 0,
                modifiers: KeyModifiers::NONE,
            };
            // First click: a plain press-and-release on one column. It selects
            // nothing (a click, not a drag) and copies nothing.
            app.begin_chrome_selection(at(MouseEventKind::Down(MouseButton::Left), 6), t0);
            assert!(
                app.finish_chrome_selection(at(MouseEventKind::Up(MouseButton::Left), 6))
                    .is_empty(),
                "a single click still copies nothing"
            );

            // Second click, same row, immediately after — and no motion between
            // press and release, which is what a real double-click looks like.
            // That leaves anchor == focus, the shape the release otherwise
            // discards as an empty click.
            app.begin_chrome_selection(at(MouseEventKind::Down(MouseButton::Left), 6), t0);
            assert!(
                app.view.chrome_selection.is_some_and(|s| s.whole_row),
                "the second press claims the row"
            );
            let effects = app.finish_chrome_selection(at(MouseEventKind::Up(MouseButton::Left), 6));

            let [Effect::CopyToClipboard { text, .. }] = effects.as_slice() else {
                panic!("expected one clipboard copy, got {effects:?}");
            };
            assert_eq!(text, "spyc|main*", "the whole row, not the clicked column");
            assert_eq!(
                app.view.chrome_selection.map(super::ChromeSelection::range),
                Some((0, u16::MAX)),
                "the highlight lights the whole row, matching what was copied"
            );

            // A cell of pointer drift between the second press and its release is
            // normal and must not narrow the row back down to those columns.
            app.begin_chrome_selection(at(MouseEventKind::Down(MouseButton::Left), 6), t0);
            app.extend_chrome_selection(at(MouseEventKind::Drag(MouseButton::Left), 7));
            let effects = app.finish_chrome_selection(at(MouseEventKind::Up(MouseButton::Left), 7));
            let [Effect::CopyToClipboard { text, .. }] = effects.as_slice() else {
                panic!("expected one clipboard copy, got {effects:?}");
            };
            assert_eq!(text, "spyc|main*", "drift leaves the whole row selected");
        });
    }

    /// Two presses far apart in time are two clicks, not a double-click — the
    /// second must anchor a fresh drag rather than grab the row.
    #[test]
    fn presses_outside_the_double_click_window_stay_separate_clicks() {
        use super::super::{DOUBLE_CLICK, is_double_click};
        use std::time::Instant;

        let t0 = Instant::now();
        assert!(
            !is_double_click(None, 3, t0),
            "nothing precedes the first press"
        );
        assert!(
            is_double_click(Some((3, t0)), 3, t0 + DOUBLE_CLICK),
            "the boundary itself counts, so a slow-but-deliberate pair still works"
        );
        assert!(
            !is_double_click(
                Some((3, t0)),
                3,
                t0 + DOUBLE_CLICK + std::time::Duration::from_millis(1)
            ),
            "one tick past the window is two clicks"
        );
        assert!(
            !is_double_click(Some((3, t0)), 4, t0),
            "a different row is a different surface, however fast"
        );
    }

    /// The same drag on the STATUS BAR carries no whole-row echo: that row is not
    /// the one the flash lands on, so it survives its own echo and showing the
    /// fragment is the point of substring selection.
    #[test]
    fn copying_the_status_bar_still_echoes_only_the_fragment() {
        use crossterm::event::KeyModifiers;
        use ratatui::{Terminal, backend::TestBackend};

        let tmp = tempfile::tempdir().expect("tempdir").keep();
        crate::state::with_state_root(&tmp, || {
            let mut app = App::test_app(tmp.clone());
            app.state
                .flash_info("directory not found, returning to project home");
            app.view.term_size = (100, 24);

            let mut terminal = Terminal::new(TestBackend::new(100, 24)).expect("backend");
            terminal.draw(|f| app.render(f)).expect("draw");
            // The status bar owns the top row (`status_position` defaults to top);
            // the flash owns the bottom one. Located by position, because a fixture's
            // status bar is all temp paths with no stable word to search for.
            let status_y = 0;
            {
                let rows = app.view.chrome_rows.borrow();
                assert!(
                    rows.iter().any(|r| r.y == status_y),
                    "the status row was recorded"
                );
                assert!(
                    rows.iter().any(|r| r.y != status_y),
                    "the flash row is a different row, or this test proves nothing"
                );
            }

            let at = |kind, col| MouseEvent {
                kind,
                column: col,
                row: status_y,
                modifiers: KeyModifiers::NONE,
            };
            app.begin_chrome_selection(
                at(MouseEventKind::Down(MouseButton::Left), 0),
                std::time::Instant::now(),
            );
            app.extend_chrome_selection(at(MouseEventKind::Drag(MouseButton::Left), 40));
            let effects =
                app.finish_chrome_selection(at(MouseEventKind::Up(MouseButton::Left), 40));

            let [Effect::CopyToClipboard { ok, .. }] = effects.as_slice() else {
                panic!("expected one clipboard copy, got {effects:?}");
            };
            let crate::app::effect::ClipMsg::StatusLine { whole_row } = ok else {
                panic!("a chrome copy must echo as a status line, got {ok:?}");
            };
            assert!(
                whole_row.is_none(),
                "the status bar is not the flash row: {whole_row:?}"
            );
        });
    }

    /// A click that never moved is a click: no copy, no lingering highlight. This is
    /// what makes replacing click-copies-the-whole-line safe — a stray click on the
    /// status bar no longer silently overwrites the clipboard.
    #[test]
    fn a_chrome_click_without_motion_copies_nothing() {
        use crossterm::event::KeyModifiers;
        let tmp = tempfile::tempdir().expect("tempdir").keep();
        crate::state::with_state_root(&tmp, || {
            let mut app = App::test_app(tmp.clone());
            app.view
                .chrome_rows
                .borrow_mut()
                .push(crate::app::mouse::ChromeRow {
                    y: 0,
                    x: 0,
                    width: 80,
                    line: ratatui::text::Line::from(vec![ratatui::text::Span::raw("spyc|main*")]),
                });
            let at = |kind| MouseEvent {
                kind,
                column: 3,
                row: 0,
                modifiers: KeyModifiers::NONE,
            };
            app.begin_chrome_selection(
                at(MouseEventKind::Down(MouseButton::Left)),
                std::time::Instant::now(),
            );
            let effects = app.finish_chrome_selection(at(MouseEventKind::Up(MouseButton::Left)));
            assert!(effects.is_empty(), "a click must not copy: {effects:?}");
            assert!(
                app.view.chrome_selection.is_none(),
                "and leaves no highlight"
            );
        });
    }

    /// A chrome row's hit area is the rectangle it drew — both edges, not just the
    /// left one.
    ///
    /// In a full-height vsplit the status bar is width-clamped to the left column
    /// while column `b` spans the whole frame height, so the two genuinely share
    /// row 0. Matching on `ev.column >= r.x` alone therefore made the status row
    /// answer for every column on its row, including the ones `b` had drawn: a
    /// press on `b`'s first row anchored a status-bar selection instead of the
    /// column, and dragging from there replaced the clipboard with status-bar
    /// columns from a gesture meant as a row selection.
    ///
    /// Driven through `handle_mouse` rather than `chrome_col_at` directly, because
    /// the consequence is which *sink* the press reaches — `over_chrome_row` is
    /// region-independent by design, so a wrong hit-test outranks the region
    /// silently.
    #[test]
    fn a_press_on_the_right_column_is_not_a_press_on_the_status_bar() {
        use ratatui::{Terminal, backend::TestBackend};

        let _lock = crate::mouse_test_lock();
        let tmp = tempfile::tempdir().expect("tempdir").keep();
        crate::state::with_state_root(&tmp, || {
            let mut app = App::test_app(tmp.clone());
            app.view.term_size = (120, 24);
            // The user's own path to this shape: `^s n` opens `b` top-only, `^s f`
            // makes it full-height. `^a a` puts the keyboard back on `a`, so a
            // press landing in `b` has somewhere to move focus FROM.
            app.open_second_commander_at(&tmp);
            app.toggle_vsplit_height();
            app.vsplit_focus(Side::Left);

            let mut terminal = Terminal::new(TestBackend::new(120, 24)).expect("backend");
            terminal.draw(|f| app.render(f)).expect("draw");

            let layout = app.frame_layout(Rect::new(0, 0, 120, 24));
            let right = layout.right.expect("a second commander occupies column b");
            // The premise, asserted rather than assumed: a chrome row really does
            // sit on `b`'s first row, starting to its left. Without this the test
            // could pass by drawing no chrome there at all.
            {
                let rows = app.view.chrome_rows.borrow();
                assert!(
                    rows.iter().any(|r| r.y == right.y && r.x < right.x),
                    "no chrome row shares column b's first row — the geometry \
                     changed and this test no longer reproduces anything: {:?}",
                    rows.iter().map(|r| (r.y, r.x)).collect::<Vec<_>>()
                );
            }

            crate::set_mouse_capture_for_test(true);
            let press = |col, row| MouseEvent {
                kind: MouseEventKind::Down(MouseButton::Left),
                column: col,
                row,
                modifiers: KeyModifiers::NONE,
            };

            let inside_b = press(right.x + 2, right.y);
            assert!(
                app.chrome_col_at(inside_b).is_none(),
                "column b's own cells are not part of the status bar's row"
            );
            app.handle_mouse(inside_b);
            assert!(
                app.view.chrome_selection.is_none(),
                "a press in column b must not anchor a chrome selection"
            );
            assert_eq!(
                app.state.active_project().vsplit.map(|v| v.focus),
                Some(Side::Right),
                "the press focuses the column it landed in"
            );

            // And the surface still works where it was actually drawn — the fix
            // must bound the row, not disable it. Same row, a column the status
            // bar really did draw.
            app.vsplit_focus(Side::Left);
            let on_the_status_bar = press(right.x.saturating_sub(2), right.y);
            assert!(
                app.chrome_col_at(on_the_status_bar).is_some(),
                "the status bar still answers for its own columns"
            );
            app.handle_mouse(on_the_status_bar);
            assert_eq!(
                app.view.mouse_selection,
                Some(crate::app::mouse::MouseDragTarget::Chrome),
                "a press on the status bar still anchors a chrome selection"
            );
            assert_eq!(
                app.state.active_project().vsplit.map(|v| v.focus),
                Some(Side::Left),
                "and selecting chrome doesn't move the keyboard"
            );
            crate::set_mouse_capture_for_test(false);
        });
    }
}
