//! Lines put in the place of a view's own, as a list whose rows moved or a log
//! that lost its oldest has them, under a search.

use std::collections::VecDeque;

use ratatui::text::Line;

use super::layout::line_plain_text;
use super::{PagerView, Search};

impl PagerView {
    /// Show `lines` in place of the view's own, and search them again. The search
    /// stays on its hit where a line of the same text is still there, the one
    /// nearest to where it was if several are, else goes on as
    /// [`Self::find_matches_again`] has it. A picker's cursor is to be on its new
    /// row before.
    pub fn replace_lines(&mut self, lines: VecDeque<Line<'static>>) {
        let on = match &self.search {
            Search::Active {
                matches, cursor, ..
            } => matches.get(*cursor),
            _ => None,
        };
        let on = on.and_then(|hit| Some((hit, line_plain_text(self.lines.get(hit.line)?))));
        self.lines = lines;
        self.find_matches_again();
        let (
            Some((was, text)),
            Search::Active {
                matches, cursor, ..
            },
        ) = (on, &mut self.search)
        else {
            return;
        };
        let lines = &self.lines;
        let same = matches.iter().enumerate().filter(|(_, hit)| {
            let line = lines.get(hit.line).filter(|_| hit.bytes == was.bytes);
            line.is_some_and(|line| line_plain_text(line) == text)
        });
        if let Some((at, _)) = same.min_by_key(|(_, hit)| hit.line.abs_diff(was.line)) {
            *cursor = at;
        }
    }
}
