//! The hits a search marks in the part of a line the draw pass shows.

use super::scroll_search::{LONG_LINE, Shown};
use super::tall::text_len;
use super::{Hit, PagerView, Search};

impl PagerView {
    /// The places a search found in line `line` that start in its `shown` bytes,
    /// counted from the first of those, and whether each is the current one, which
    /// in a picker none is: its cursor shows that. `None` for a line that is one
    /// hit, or none.
    pub(super) fn hits_shown(
        &self,
        line: usize,
        shown: std::ops::Range<usize>,
    ) -> Option<Vec<Shown>> {
        let Search::Active {
            matches, cursor, ..
        } = &self.search
        else {
            return None;
        };
        let first = matches.first_from((line, shown.start));
        let of_line = |hit: Option<Hit>| hit.is_some_and(|h| h.line == line && h.bytes.1 > 0);
        let before = first.checked_sub(1).and_then(|i| matches.get(i));
        if !of_line(before) && !of_line(matches.get(first)) {
            return None;
        }
        let hits = matches.from(first).enumerate();
        let hits = hits.take_while(|(_, hit)| hit.line == line && hit.bytes.0 < shown.end);
        Some(
            hits.map(|(i, hit)| {
                let (from, to) = hit.bytes;
                let current = first + i == *cursor && self.picker_cursor.is_none();
                ((from - shown.start, to - shown.start), current)
            })
            .collect(),
        )
    }

    /// [`Self::hits_shown`] for the draw pass: in a line of more than
    /// [`LONG_LINE`] bytes the text found is marked, and another line with a
    /// hit is marked whole. The current line, if it has several, is marked
    /// whole as another one is, and the hit `n` is on as the current one.
    pub(super) fn hits_drawn(
        &self,
        line: usize,
        shown: std::ops::Range<usize>,
    ) -> Option<Vec<Shown>> {
        let long = self
            .lines
            .get(line)
            .is_some_and(|l| text_len(l) > LONG_LINE);
        if long {
            return self.hits_shown(line, shown);
        }
        let Search::Active {
            matches, cursor, ..
        } = &self.search
        else {
            return None;
        };
        let on = matches.get(*cursor).filter(|hit| hit.line == line)?;
        let of_line = |i: usize| matches.get(i).is_some_and(|hit| hit.line == line);
        let several = of_line(cursor.wrapping_sub(1)) || of_line(*cursor + 1);
        if !several || self.picker_cursor.is_some() {
            return None;
        }
        let len = shown.end - shown.start;
        let inside = |at: usize| at.saturating_sub(shown.start).min(len);
        let (from, to) = (inside(on.bytes.0), inside(on.bytes.1));
        // A hit out of what shows, past the edge of a line not wrapped: the
        // line is marked current whole, as it is then the only sign.
        if from == to {
            return None;
        }
        Some(vec![
            ((0, from), false),
            ((from, to), true),
            ((to, len), false),
        ])
    }
}
