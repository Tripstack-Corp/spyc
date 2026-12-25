//! Lines that arrive above the ones a view shows.

use ratatui::text::Line;

use super::{DisplayOnly, PagerView};
use crate::ui::markdown::MermaidBlock;

impl PagerView {
    pub fn prepend(
        &mut self,
        lines: Vec<Line<'static>>,
        _marks: DisplayOnly,
        _diagrams: Vec<MermaidBlock>,
    ) {
        for line in lines.into_iter().rev() {
            self.lines.push_front(line);
        }
    }

    pub fn set_more_above(&mut self, _more: bool) {}
}
