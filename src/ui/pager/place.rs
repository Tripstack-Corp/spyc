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

/// A place in a markdown page that holds at every width.
#[derive(Clone, Copy)]
pub(super) struct InSection {
    /// The heading it is under, if there is one above it.
    heading: Option<usize>,
    /// The letters between that and it.
    letters: usize,
    /// The blank lines it starts with.
    blank: usize,
}

impl PagerView {
    /// Where the top row is in its section. It reads that section alone.
    pub(super) fn place_in_section(&self) -> InSection {
        let top = self.unfolded_index(self.scroll);
        let heading = self.section_at_the_top();
        let (letters, blank) = self.md_fold.as_ref().map_or((0, 0), |fold| {
            let from = heading.map_or(0, |h| fold.headings[h].line);
            let top = top.min(fold.lines.len());
            let above = fold.lines[from..top].iter().map(letters).sum();
            let below = fold.lines[top..].iter().take(20);
            (above, below.take_while(|l| letters(l) == 0).count())
        });
        InSection {
            heading,
            letters,
            blank,
        }
    }

    /// The unfolded line that `place` is on now.
    pub(super) fn line_at(&self, place: InSection) -> usize {
        let Some(fold) = self.md_fold.as_ref() else {
            return 0;
        };
        let line_of = |h: usize| fold.headings.get(h).map(|h| h.line);
        let from = place.heading.and_then(line_of).unwrap_or(0);
        let next = line_of(place.heading.map_or(0, |h| h + 1));
        let end = next.unwrap_or(fold.lines.len());
        let mut seen = 0;
        let holds_it = |line: &Line<'static>| {
            seen += letters(line);
            seen > place.letters
        };
        let section = &fold.lines[from..end];
        let line = section.iter().position(holds_it);
        let line = line.unwrap_or(section.len());
        // The blank lines that were above it, as far as they are here too.
        let above = section[..line].iter().rev().take(place.blank);
        from + line - above.take_while(|l| letters(l) == 0).count()
    }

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
        let top = old.scroll.min(old.lines.len());
        let before: usize = old.lines.range(..top).map(letters).sum();
        let below = old.lines.range(top..);
        let blank = below.take_while(|l| letters(l) == 0).count();

        let mut seen = 0;
        let holds_it = |line: &Line<'static>| {
            seen += letters(line);
            seen > before
        };
        let line = self.lines.iter().position(holds_it);
        let line = line.unwrap_or(self.lines.len());
        // The blank lines that were above it, as far as they are here too.
        let above = self.lines.range(..line).rev().take(blank);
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
