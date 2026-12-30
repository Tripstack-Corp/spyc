//! Dragging a pane tab's label along the divider to move the tab, as
//! `:tab-order` does (#1679). It goes as a project's label does along the
//! status bar ([`super::project_drag`]): the press goes to the tab, each label
//! the pointer moves onto gives up its place at once, and a label is passed
//! only in the direction the pointer is moving.
//!
//! The tab is held by its id, so one that closes while it is held moves no
//! other.

use crossterm::event::MouseEvent;

use super::super::Effect;
use super::{MouseDragTarget, TabDrag, region_at};

impl super::super::App {
    /// A press on a tab's label: the click, then the drag it may start.
    pub(super) fn press_tab_label(&mut self, ev: MouseEvent, index: usize) -> Vec<Effect> {
        let effects = self.switch_to_clicked_tab(index);
        self.begin_tab_drag(ev, index);
        effects
    }

    /// Hold the tab a press on its label went to. A press that didn't go
    /// there holds nothing, nor does one with a single tab open.
    fn begin_tab_drag(&mut self, ev: MouseEvent, index: usize) {
        let tabs = self.runtime.project().pane_tabs.as_ref();
        let Some(tabs) = tabs.filter(|tabs| tabs.len() > 1 && tabs.active_index() == index) else {
            return;
        };
        self.view.tab_drag = Some(TabDrag {
            id: tabs.active_info().id.clone(),
            from: index,
            col: ev.column,
        });
        self.view.mouse_selection = Some(MouseDragTarget::Tab);
    }

    /// Where the tab `id` is in the project in view.
    fn held_tab_at(&self, id: &str) -> Option<usize> {
        let tabs = self.runtime.project().pane_tabs.as_ref()?;
        tabs.tabs().iter().position(|tab| tab.info.id == id)
    }

    /// The tab whose label the pointer is on in the divider as drawn.
    fn tab_label_under(&self, ev: MouseEvent) -> Option<usize> {
        let (cols, rows) = self.view.term_size;
        let layout = self.frame_layout(ratatui::layout::Rect::new(0, 0, cols, rows));
        let region = region_at(&layout, ev.column, ev.row);
        self.tab_under_pointer(region, &layout, ev)
    }

    /// Move the held tab to the place of the label under the pointer, when the
    /// pointer is moving towards it.
    pub(super) fn extend_tab_drag(&mut self, ev: MouseEvent) -> Vec<Effect> {
        let to = self.tab_label_under(ev);
        let Some(drag) = self.view.tab_drag.as_mut() else {
            return Vec::new();
        };
        let was = std::mem::replace(&mut drag.col, ev.column);
        let id = drag.id.clone();
        if let (Some(to), Some(at)) = (to, self.held_tab_at(&id)) {
            let towards = (to < at && ev.column < was) || (to > at && ev.column > was);
            if towards {
                self.move_tab(at, to);
            }
        }
        Vec::new()
    }

    /// Let go: the tab stays where the divider shows it, and the message says
    /// where that is, as `:tab-order` does, when it moved.
    pub(super) fn finish_tab_drag(&mut self) -> Vec<Effect> {
        self.view.mouse_selection = None;
        if let Some(drag) = self.view.tab_drag.take()
            && let Some(at) = self.held_tab_at(&drag.id)
            && at != drag.from
        {
            self.say_tab_place(at);
        }
        Vec::new()
    }
}
