//! What a pager shows beside or between a view's lines but a copy of its text
//! leaves out: a transcript's times and date lines (#2287). A time is drawn in
//! a gutter left of its line, as a line number is, so the line's text is the
//! text the user and agent wrote. A date line is a line of the view that every
//! copy (the visual and whole-view yanks, `s`) passes over.

use std::collections::{BTreeMap, BTreeSet};

use ratatui::text::Line;

use super::layout::line_plain_text;

/// Columns the time gutter takes: `HH:MM` and a space.
pub const TIME_GUTTER_COLS: usize = 6;

/// The lines of a view shown for display only, and the time beside each line
/// that shows one. A mark is kept under its line's index less `added`, which
/// lines added above don't change.
#[derive(Debug, Default, Clone)]
pub struct DisplayOnly {
    /// Lines shown for display only.
    lines: BTreeSet<isize>,
    /// The time shown in the gutter beside a line, as `HH:MM`.
    times: BTreeMap<isize, String>,
    /// How many lines were added above, less those dropped from there.
    added: isize,
}

impl DisplayOnly {
    /// What line `i`'s marks are kept under.
    const fn key(&self, i: usize) -> isize {
        i as isize - self.added
    }

    /// Line `i` is shown for display only.
    pub fn add_line(&mut self, i: usize) {
        self.lines.insert(self.key(i));
    }

    /// Line `i` shows `time` in the gutter beside it.
    pub fn set_time(&mut self, i: usize, time: String) {
        self.times.insert(self.key(i), time);
    }

    /// The time shown beside line `i`, if it shows one.
    pub fn time(&self, i: usize) -> Option<&str> {
        self.times.get(&self.key(i)).map(String::as_str)
    }

    /// Whether any line shows a time, and so the view has a time gutter.
    pub fn has_times(&self) -> bool {
        !self.times.is_empty()
    }

    /// `n` lines were inserted before line `at`: the marks at or below it
    /// move down with their lines. Inserts land near the end of a view as it
    /// is built, so only the marks below `at` are touched.
    pub fn insert(&mut self, at: usize, n: usize) {
        let (at, n) = (self.key(at), n as isize);
        let moved = self.lines.split_off(&at);
        self.lines.extend(moved.into_iter().map(|i| i + n));
        let moved = self.times.split_off(&at);
        self.times
            .extend(moved.into_iter().map(|(i, time)| (i + n, time)));
    }

    /// `n` lines were added above the first, with their own `marks`. Only
    /// those are touched.
    pub fn prepend(&mut self, n: usize, marks: Self) {
        self.added += n as isize;
        let moved = marks.added - self.added;
        self.lines
            .extend(marks.lines.into_iter().map(|i| i + moved));
        let times = marks.times.into_iter();
        self.times.extend(times.map(|(i, time)| (i + moved, time)));
    }

    /// The oldest `n` lines were dropped: their marks go, and the rest move up.
    pub fn drop_oldest(&mut self, n: usize) {
        let first = self.key(n);
        self.lines = self.lines.split_off(&first);
        self.times = self.times.split_off(&first);
        self.added -= n as isize;
    }

    /// Take out the marks of line `at` and those below it, numbered from it.
    pub fn split_off(&mut self, at: usize) -> Self {
        let first = self.key(at);
        Self {
            lines: self.lines.split_off(&first),
            times: self.times.split_off(&first),
            added: -first,
        }
    }

    /// The last line, no further down than `i`, that shows a time.
    pub fn last_time_to(&self, i: usize) -> Option<usize> {
        let (last, _) = self.times.range(..=self.key(i)).next_back()?;
        usize::try_from(last + self.added).ok()
    }

    /// The text a copy takes from `line`, the view's line `i`: `None` for a
    /// line shown for display only.
    pub fn text(&self, i: usize, line: &Line<'_>) -> Option<String> {
        (!self.lines.contains(&self.key(i))).then(|| line_plain_text(line))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Marks move with their lines as lines are inserted above them, and as
    /// the oldest are dropped; a dropped line's marks go with it.
    #[test]
    fn marks_follow_their_lines_through_inserts_and_drops() {
        let mut marks = DisplayOnly::default();
        marks.add_line(0);
        marks.set_time(1, "09:00".to_owned());
        marks.add_line(2);
        marks.insert(1, 2);
        let shown = |marks: &DisplayOnly, n: usize| -> Vec<(bool, Option<String>)> {
            (0..n)
                .map(|i| {
                    let line = Line::from("text");
                    (
                        marks.text(i, &line).is_none(),
                        marks.time(i).map(str::to_owned),
                    )
                })
                .collect()
        };
        assert_eq!(
            shown(&marks, 5),
            [
                (true, None),
                (false, None),
                (false, None),
                (false, Some("09:00".to_owned())),
                (true, None)
            ]
        );
        marks.drop_oldest(3);
        assert_eq!(
            shown(&marks, 3),
            [
                (false, Some("09:00".to_owned())),
                (true, None),
                (false, None)
            ]
        );
        marks.drop_oldest(1);
        assert!(!marks.has_times());
    }
}
