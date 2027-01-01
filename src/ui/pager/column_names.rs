//! The names of a list's columns, in a dim row between its keys and its rows.
//!
//! They are no line of the list: the highlight can't come on them, a search
//! doesn't find them, a copy leaves them out and they stay as the rows scroll.
//! The list that lays its rows out says where each column starts.

use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};

use crate::ui::display_width;

/// Each column's name and the cell of a row it starts in, from the left.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ColumnNames(Vec<(usize, &'static str)>);

impl ColumnNames {
    /// The names of columns that follow one another, each as wide as it says
    /// with what is before the next one. One of no width, or no name, has none.
    pub fn of(before: usize, columns: impl IntoIterator<Item = (&'static str, usize)>) -> Self {
        let mut at = before;
        let mut names = Vec::new();
        for (name, width) in columns {
            if width > 0 && !name.is_empty() {
                names.push((at, name));
            }
            at += width;
        }
        Self(names)
    }

    /// What `row` has in the column of this name; empty where it has nothing, or
    /// there is no such column.
    #[cfg(test)]
    pub fn cell(&self, row: &str, name: &str) -> String {
        let at = self.0.iter().find(|(_, n)| *n == name);
        let from = at.map_or(usize::MAX, |(at, _)| *at);
        let rest: String = row.chars().skip(from).collect();
        rest.split("  ").next().unwrap_or_default().to_owned()
    }

    /// The row in `room` cells, its first `gutter` left to what the pager has
    /// before each line. A name with no room for all of it is left out, and
    /// those after it.
    pub fn line(&self, gutter: usize, room: usize) -> Line<'static> {
        let mut text = String::new();
        for (at, name) in &self.0 {
            let at = gutter + at;
            if at + display_width(name) > room {
                break;
            }
            let end = display_width(&text);
            text.push_str(&" ".repeat(at.saturating_sub(end)));
            text.push_str(name);
        }
        let dim = Style::default().add_modifier(Modifier::DIM);
        Line::from(Span::styled(text, dim))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each name is over its column, and one that would be cut is left out.
    #[test]
    fn a_name_starts_where_its_column_does() {
        let names = ColumnNames::of(2, [("host", 8), ("", 5), ("gone", 0), ("state", 9)]);
        assert_eq!(names.line(0, 40).to_string(), "  host         state");
        assert_eq!(names.line(3, 40).to_string(), "     host         state");
        assert_eq!(names.line(0, 20).to_string(), "  host         state");
        assert_eq!(names.line(0, 19).to_string(), "  host");
        assert_eq!(names.line(0, 5).to_string(), "");
    }
}
