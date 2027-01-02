//! Dragging a pane tab's label along the divider to move the tab, as
//! `:tab-order` does (#1679). It goes as a project's label does along the
//! status bar ([`super::project_drag`]): the press goes to the tab, each label
//! the pointer moves onto gives up its place at once, and a label is passed
//! only in the direction the pointer is moving.
//!
//! The tab is held by its id, so one that closes while it is held moves no
//! other.

use std::time::Instant;

use crossterm::event::MouseEvent;

use super::super::Effect;
use super::{Gesture, Held, MouseDragTarget, MouseSink, Pull, TabDrag, region_at, route_mouse};

impl super::super::App {
    /// A press on a tab's label: the click, then the drag it may start.
    pub(super) fn press_tab_label(
        &mut self,
        ev: MouseEvent,
        index: usize,
        now: Instant,
    ) -> Vec<Effect> {
        let effects = self.switch_to_clicked_tab(index);
        self.begin_tab_drag(ev, index, now);
        effects
    }

    /// Hold the tab a press on its label went to. A press that didn't go
    /// there holds nothing, nor does one with a single tab open.
    fn begin_tab_drag(&mut self, ev: MouseEvent, index: usize, now: Instant) {
        let tabs = self.runtime.project().pane_tabs.as_ref();
        let Some(tabs) = tabs.filter(|tabs| tabs.len() > 1 && tabs.active_index() == index) else {
            return;
        };
        self.view.tab_drag = Some(TabDrag {
            id: tabs.active_info().id.clone(),
            order: self.tab_ids().map(str::to_owned).collect(),
            pull: Pull::from(ev.column),
            held: Held::new(ev.column, now),
        });
        self.view.mouse_selection = Some(MouseDragTarget::Tab);
    }

    /// Where the tab `id` is in the project in view.
    fn held_tab_at(&self, id: &str) -> Option<usize> {
        self.tab_ids().position(|tab| tab == id)
    }

    /// What a press where the pointer is would do. Under a pager, a menu or a
    /// prompt it finds no label.
    pub(super) fn press_there(&self, ev: MouseEvent) -> MouseSink {
        let (cols, rows) = self.view.term_size;
        let frame = ratatui::layout::Rect::new(0, 0, cols, rows);
        let layout = self.frame_layout(frame);
        let region = region_at(&layout, ev.column, ev.row);
        let snap = self.mouse_snapshot(ev, Gesture::Left, &layout, frame, region);
        route_mouse(snap, Gesture::Left)
    }

    /// Move the held tab to the place of the label under the pointer, when the
    /// pointer is moving towards it, from the last label it was on.
    pub(super) fn extend_tab_drag(&mut self, ev: MouseEvent, now: Instant) -> Vec<Effect> {
        if let Some(drag) = self.view.tab_drag.as_mut() {
            drag.held.moved(ev.column, now);
        }
        let MouseSink::PaneTab(to) = self.press_there(ev) else {
            return Vec::new();
        };
        let id = self.view.tab_drag.as_ref().map(|drag| drag.id.as_str());
        let Some(at) = id.and_then(|id| self.held_tab_at(id)) else {
            return Vec::new();
        };
        let drag = self.view.tab_drag.as_mut();
        if drag.is_some_and(|drag| drag.pull.takes(ev.column, at, to)) {
            self.move_tab(at, to);
        }
        Vec::new()
    }

    /// The ids of the project's tabs, in their order.
    fn tab_ids(&self) -> impl Iterator<Item = &str> {
        let tabs = self.runtime.project().pane_tabs.as_ref();
        tabs.into_iter()
            .flat_map(|tabs| tabs.tabs().iter().map(|tab| tab.info.id.as_str()))
    }

    /// Let go: the tab stays where the divider shows it, and the message says
    /// where that is, as `:tab-order` does, when it moved. Another that closed,
    /// opened or restarted beside it is no move.
    pub(super) fn finish_tab_drag(&mut self) -> Vec<Effect> {
        self.view.mouse_selection = None;
        let Some(drag) = self.view.tab_drag.take() else {
            return Vec::new();
        };
        let now: Vec<String> = self.tab_ids().map(str::to_owned).collect();
        if let Some(at) = self.held_tab_at(&drag.id)
            && !in_one_order(&drag.order, &now)
        {
            self.say_tab_place(at);
        }
        Vec::new()
    }
}

/// Whether those in both lists come in the same order in each.
pub(super) fn in_one_order<T: PartialEq>(was: &[T], now: &[T]) -> bool {
    let was_still = was.iter().filter(|id| now.contains(id));
    was_still.eq(now.iter().filter(|id| was.contains(id)))
}
