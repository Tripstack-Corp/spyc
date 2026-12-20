//! What a pager shows but a copy of its text leaves out: a transcript's times
//! and date lines (#2287), shown for display only, as line numbers are. The
//! view keeps them in its lines, and every copy of those lines (the visual and
//! whole-view yanks, `s`) takes the text the user and agent wrote.

use std::collections::BTreeSet;

use ratatui::text::Line;

/// The lines, and the line ends, of a view that are shown for display only.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct DisplayOnly {
    /// Lines shown for display only.
    lines: BTreeSet<usize>,
    /// Lines whose last span is shown for display only.
    last_spans: BTreeSet<usize>,
}

impl DisplayOnly {
    /// Line `i` is shown for display only.
    pub fn add_line(&mut self, i: usize) {
        self.lines.insert(i);
    }

    /// Line `i`'s last span is shown for display only.
    pub fn add_last_span(&mut self, i: usize) {
        self.last_spans.insert(i);
    }

    /// `n` lines were inserted before line `at`: the marks at or below it
    /// move down with their lines. Inserts land near the end of a view as it
    /// is built, so only the marks below `at` are touched.
    pub fn insert(&mut self, at: usize, n: usize) {
        for marks in [&mut self.lines, &mut self.last_spans] {
            let moved = marks.split_off(&at);
            marks.extend(moved.into_iter().map(|i| i + n));
        }
    }

    /// The oldest `n` lines were dropped: their marks go, and the rest move up.
    pub fn drop_oldest(&mut self, n: usize) {
        for marks in [&mut self.lines, &mut self.last_spans] {
            *marks = marks.split_off(&n).into_iter().map(|i| i - n).collect();
        }
    }

    /// The text a copy takes from `line`, the view's line `i`: `None` for a
    /// line shown for display only.
    pub fn text(&self, i: usize, line: &Line<'_>) -> Option<String> {
        if self.lines.contains(&i) {
            return None;
        }
        let kept = if self.last_spans.contains(&i) {
            line.spans.len().saturating_sub(1)
        } else {
            line.spans.len()
        };
        Some(
            line.spans[..kept]
                .iter()
                .map(|s| s.content.as_ref())
                .collect(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What a copy takes from each of `lines`, as the view's lines 0 on.
    fn copied(marks: &DisplayOnly, lines: &[Line<'static>]) -> Vec<Option<String>> {
        lines
            .iter()
            .enumerate()
            .map(|(i, l)| marks.text(i, l))
            .collect()
    }

    /// Marks move with their lines as lines are inserted above them, and as
    /// the oldest are dropped; a dropped line's mark goes with it.
    #[test]
    fn marks_follow_their_lines_through_inserts_and_drops() {
        let timed = || Line::from(vec!["text".into(), "  09:00".into()]);
        let mut marks = DisplayOnly::default();
        marks.add_line(0);
        marks.add_last_span(1);
        marks.add_line(2);
        marks.insert(1, 2);
        let lines = [
            Line::from("date"),
            Line::from("new"),
            Line::from("new"),
            timed(),
            Line::from("date"),
        ];
        assert_eq!(
            copied(&marks, &lines),
            [
                None,
                Some("new".to_owned()),
                Some("new".to_owned()),
                Some("text".to_owned()),
                None
            ]
        );
        marks.drop_oldest(3);
        assert_eq!(
            copied(&marks, &[timed(), Line::from("date"), Line::from("after")]),
            [Some("text".to_owned()), None, Some("after".to_owned())]
        );
    }
}
