//! The pane of a tab whose program is starting or on its way back: how that
//! goes, in place of the stand-in's screen (`ui::start_steps`, settled by
//! `app::pane_starts::shown`).

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::widgets::{Clear, Paragraph};

use super::super::App;
use crate::ui::start_steps;

/// The least width that leaves a column empty at each side.
const WITH_MARGINS: u16 = 44;

impl App {
    /// Draw how the start in view goes into `rect`; whether there is one to draw.
    pub(super) fn render_start_steps(&self, frame: &mut Frame, rect: Rect) -> bool {
        let tabs = self.runtime.project().pane_tabs.as_ref();
        let starting = tabs.is_some_and(|tabs| tabs.active().starting());
        let Some(start) = self.view.start_steps.as_ref().filter(|_| starting) else {
            return false;
        };
        let margin = u16::from(rect.width >= WITH_MARGINS);
        let inner = Rect {
            x: rect.x + margin,
            width: rect.width - 2 * margin,
            ..rect
        };
        let (width, height) = (usize::from(inner.width), usize::from(inner.height));
        let lines = start_steps::render(start, width, height, &self.view.theme);
        frame.render_widget(Clear, rect);
        frame.render_widget(Paragraph::new(lines), inner);
        if self.view.dim_inactive && !self.state.pane_focused() {
            self.dim_region(frame, rect);
        }
        true
    }
}
