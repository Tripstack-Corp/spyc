//! Keeping the reader's place in a view laid out again for another width.

use ratatui::text::Line;

use super::PagerView;
use super::layout::partition_lines_static;

/// How many letters and digits `line` has: a page has the same ones at every
/// width, where its line breaks, indents and rules differ.
fn letters(line: &Line<'_>) -> usize {
    let chars = line.spans.iter().flat_map(|s| s.content.chars());
    chars.filter(|c| c.is_alphanumeric()).count()
}

impl PagerView {
    /// Scroll to the place `old` was at, `old` being the same page laid out for
    /// another width: the line that holds what its top line began with. A page
    /// that showed its markdown source goes on showing it.
    pub fn keep_place_of(&mut self, old: &Self) {
        if old.alt_lines.is_some() && !old.markdown_rendered && self.toggle_markdown() {
            // The source has the same lines at every width.
            self.scroll = old.scroll;
            self.saved_alt_scroll = None;
            return;
        }
        let (above, below) = old.lines.split_at(old.scroll.min(old.lines.len()));
        let before: usize = above.iter().map(letters).sum();
        let blank = below.iter().take_while(|l| letters(l) == 0).count();

        let mut seen = 0;
        let holds_it = |line: &Line<'static>| {
            seen += letters(line);
            seen > before
        };
        let line = self.lines.iter().position(holds_it);
        let line = line.unwrap_or(self.lines.len());
        // The blank lines that were above it, as far as they are here too.
        let above = self.lines[..line].iter().rev().take(blank);
        let line = line - above.take_while(|l| letters(l) == 0).count();

        // Each column scrolls through its own part of the lines.
        let parts = partition_lines_static(&self.lines, self.columns.max(1).into());
        let part = parts.iter().rfind(|(start, _)| *start <= line);
        self.scroll = line - part.map_or(0, |(start, _)| *start);
        // Carried on for a second change of size before a frame is drawn.
        let height = old.last_viewport_h.get();
        self.last_viewport_h.set(height);
        if self.columns > 1 && height > 0 {
            self.scroll = self.scroll.min(self.scroll_max(height));
        }
    }
}
