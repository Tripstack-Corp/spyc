//! The pager under the pointer: which one it is, its wheel, and a press on the
//! outline beside its text or a drag of the outline's edge.

use crossterm::event::MouseEvent;

use super::{PagerSlot, motion};
use crate::app::App;
use crate::app::mouse::MouseDragTarget;
use crate::ui::pager::PagerView;
use crate::ui::pager::panel::Spot;

impl App {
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
    /// actually drew it into, and the outline beside that or a list's keys above
    /// it — the same source of truth `PagerView::hit_test` uses, so "which pager
    /// did I click" and "which character did I click" can't disagree. Content
    /// rect, not the whole box: a press on the border, the title or a list's keys
    /// starts no selection.
    ///
    /// Checked in paint order (topmost first). A slot holding a pager that is not
    /// currently drawn would carry a stale rect; in practice a pager is `take`n out
    /// of its slot when it stops being drawn (closed, stashed on tab switch, split
    /// closed), so an occupied slot is a drawn slot.
    pub(in crate::app) fn pager_slot_at(&self, col: u16, row: u16) -> Option<PagerSlot> {
        let covers = |v: &PagerView| {
            v.last_content_area.get().contains((col, row).into())
                || v.outline_spot(col, row).is_some()
                || v.on_its_keys(col, row)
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
        let viewport = self.pager_viewport();
        // A wheel-down that can't move in a `^a v` scrollback exits it, the same as
        // the keyboard's `j` — see `exit_scrollback_past_the_end`. Decided against
        // THIS slot rather than the focused pager: the wheel follows the pointer, so
        // the view under it is the one that gets to close.
        let exit_scrollback = self.pager_in_slot_mut(slot).is_some_and(|view| {
            // It has yet to go to the place to scroll from.
            if view.holds_keys() || view.waits_for_its_first_lines() {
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

    /// The wheel at `ev` over the pager in `slot`: the outline's list moves if
    /// the pointer is on that, else the text.
    pub(in crate::app) fn wheel_over_pager(&mut self, ev: MouseEvent, slot: PagerSlot, delta: i32) {
        let on_the_outline = |v: &&mut PagerView| v.outline_spot(ev.column, ev.row).is_some();
        match self.pager_in_slot_mut(slot).filter(on_the_outline) {
            Some(view) => view.scroll_outline(delta),
            None => self.scroll_pager_in_slot(slot, delta),
        }
    }

    /// A press on the pager in `slot`, if it is on the outline: a heading is
    /// gone to, and the edge follows the pointer from here on. A press on the
    /// text gives that the keys. Whether the outline took it.
    pub(in crate::app) fn press_on_outline(&mut self, ev: MouseEvent, slot: PagerSlot) -> bool {
        let Some(view) = self.pager_in_slot_mut(slot) else {
            return false;
        };
        view.give_outline_the_keys(false);
        match view.outline_spot(ev.column, ev.row) {
            Some(Spot::Edge) if view.diff_kept => {
                view.flash = Some(super::outline::KEPT.into());
            }
            Some(Spot::Edge) => {
                // What a drag left selected would hold the page to its width.
                view.cancel_visual();
                self.view.mouse_selection = Some(MouseDragTarget::OutlineEdge(slot));
            }
            Some(Spot::Entry(entry)) => {
                view.cancel_visual();
                view.cancel_placement();
                view.go_to_section(entry);
            }
            Some(Spot::Nothing) => {}
            None => return false,
        }
        true
    }

    /// Put the edge of the outline in `slot` under the pointer.
    pub(in crate::app) fn drag_outline_edge(&mut self, ev: MouseEvent, slot: PagerSlot) {
        let view = self.pager_in_slot_mut(slot);
        let to = view.and_then(|view| {
            let columns = view.outline_width_to(ev.column);
            Some(view.outline_widths(columns)?.1)
        });
        if to.is_some() {
            self.view.outline_by_hand.width = to;
            self.show_outlines_as_asked();
        }
    }
}
