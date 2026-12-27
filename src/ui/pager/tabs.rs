//! A line's tabs as the pager draws them. A view's lines keep each tab, so a
//! copy gives the text as it was; whatever draws a row, counts its rows or
//! finds a place in one asks here how many cells a tab is.
//!
//! The columns of a cursor, a selection and the pointer count the characters
//! of the line laid out, a tab as each of its cells. [`Tabs::between`] turns
//! them back into the text they stand for.

use std::borrow::Cow;
use std::ops::Range;

use ratatui::style::Style;
use ratatui::text::{Line, Span};

/// A view's tabs that reach to the next stop of so many characters, and don't
/// each take `[pager] tab_width` cells.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TabStops {
    /// Counted from the line's start: a file's.
    Line(usize),
    /// Counted from the end of the line's first span, a `:grep` hit's place.
    /// A tab in that span is of the fixed width.
    AfterPlace(usize),
}

/// How a view lays out its tabs.
#[derive(Debug, Clone, Copy)]
pub(super) struct TabRule {
    pub width: usize,
    pub stops: Option<TabStops>,
}

/// How one line's tabs are laid out.
#[derive(Debug, Clone, Copy)]
pub(super) struct Tabs {
    width: usize,
    /// The distance between stops, and the column they are counted from.
    stops: Option<(usize, usize)>,
}

impl From<usize> for Tabs {
    /// Each tab `width` cells, and at least one.
    fn from(width: usize) -> Self {
        Self {
            width: width.max(1),
            stops: None,
        }
    }
}

impl TabRule {
    pub fn of(self, line: &Line<'_>) -> Tabs {
        let fixed = Tabs::from(self.width);
        let stops = self.stops.map(|stops| match stops {
            TabStops::Line(every) => (every, 0),
            TabStops::AfterPlace(every) => {
                let place = line.spans.first().map_or("", |s| &*s.content);
                (every, fixed.end(place.chars()))
            }
        });
        Tabs { stops, ..fixed }
    }
}

impl Tabs {
    /// The cells of a tab at column `at`.
    pub const fn cells(self, at: usize) -> usize {
        match self.stops {
            Some((every, from)) if at >= from => every - (at - from) % every,
            _ => self.width,
        }
    }

    /// The columns of `c` at column `at`.
    const fn takes(self, c: char, at: usize) -> usize {
        if c == '\t' { self.cells(at) } else { 1 }
    }

    /// The column after `text`, a line's characters from its start.
    pub fn end(self, text: impl Iterator<Item = char>) -> usize {
        text.fold(0, |at, c| at + self.takes(c, at))
    }

    /// `text`, a line's, with its tabs as spaces.
    pub fn laid_out(self, text: &str) -> Cow<'_, str> {
        if !text.contains('\t') {
            return Cow::Borrowed(text);
        }
        let mut out = String::with_capacity(text.len() + self.width);
        let mut at = 0;
        for c in text.chars() {
            let cells = self.takes(c, at);
            if c == '\t' {
                out.extend(std::iter::repeat_n(' ', cells));
            } else {
                out.push(c);
            }
            at += cells;
        }
        Cow::Owned(out)
    }

    /// The part of `text`, a line's, drawn in columns `from` to `to`, both
    /// included: a tab whole and once, whichever of its cells those take in.
    pub fn between(self, text: &str, from: usize, to: usize) -> String {
        let mut at = 0;
        text.chars()
            .filter(|c| {
                let start = at;
                at += self.takes(*c, at);
                at > from && start <= to
            })
            .collect()
    }

    /// `line` as it is drawn, and the columns of each of its tabs: spaces in
    /// the tab's own style, or in `arrow`'s with a `→` first.
    pub fn draw(
        self,
        line: &Line<'static>,
        arrow: Option<Style>,
    ) -> (Line<'static>, Vec<Range<usize>>) {
        #[cfg(test)]
        super::layout::text_read::copied(line);
        let (mut out, mut tabs) = (Vec::new(), Vec::new());
        let mut at = 0;
        for span in &line.spans {
            for piece in span.content.split_inclusive('\t') {
                let text = piece.strip_suffix('\t');
                let before = text.unwrap_or(piece);
                if !before.is_empty() {
                    out.push(Span::styled(before.to_owned(), span.style));
                    at += before.chars().count();
                }
                if text.is_none() {
                    continue;
                }
                let cells = self.cells(at);
                let mut blank = " ".repeat(cells);
                if arrow.is_some() {
                    blank.replace_range(..1, "→");
                }
                out.push(Span::styled(blank, arrow.unwrap_or(span.style)));
                tabs.push(at..at + cells);
                at += cells;
            }
        }
        (Line::from(out), tabs)
    }
}

/// `text`, of several lines, with spaces for its tabs, for what lays out text
/// of its own from it.
pub fn tabs_as_spaces(text: &str, stops: TabStops) -> String {
    let rule = TabRule {
        width: 1,
        stops: Some(stops),
    };
    let tabs = rule.of(&Line::default());
    let lines = text.split_inclusive('\n');
    lines.map(|line| tabs.laid_out(line)).collect()
}

/// Columns `from` to `to`, both included, taken out to the ends of the `tabs`
/// they start and end in: what [`Tabs::between`] copies.
pub(super) fn whole(tabs: &[Range<usize>], from: usize, to: usize) -> (usize, usize) {
    let tab = |at: usize| tabs.iter().find(|tab| tab.contains(&at));
    (
        tab(from).map_or(from, |tab| tab.start),
        tab(to).map_or(to, |tab| tab.end - 1),
    )
}

/// The column of a line's character `index`, its tabs at `tabs`.
pub(super) fn column(tabs: &[Range<usize>], index: usize) -> usize {
    tabs.iter().fold(index, |at, tab| {
        if tab.start < at {
            at + tab.len() - 1
        } else {
            at
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stops(every: usize) -> Tabs {
        Tabs {
            width: 4,
            stops: Some((every, 0)),
        }
    }

    /// Laid out for the draw and for the arithmetic, a line is the same.
    #[test]
    fn a_tab_reaches_its_stop_or_takes_its_width() {
        for (tabs, text, want) in [
            (Tabs::from(4), "a\tb\t\tc", "a    b        c"),
            (Tabs::from(0), "a\tb", "a b"),
            (stops(8), "a\tb\t\tc", "a       b               c"),
            (stops(8), "12345678\tx", "12345678        x"),
            (stops(4), "日本\tx", "日本  x"),
        ] {
            assert_eq!(tabs.laid_out(text), want, "{text:?}");
            let half = text.len() / 2;
            let half = text.ceil_char_boundary(half);
            let spans = vec![
                Span::raw(text[..half].to_owned()),
                Span::raw(text[half..].to_owned()),
            ];
            let (line, places) = tabs.draw(&Line::from(spans), None);
            assert_eq!(line.to_string(), want, "{text:?}, drawn");
            assert_eq!(places.len(), text.matches('\t').count());
            let (line, _) = tabs.draw(&Line::from(text.to_owned()), Some(Style::default()));
            let arrows = line.to_string();
            assert_eq!(arrows.replace('→', " "), want, "{text:?}, with arrows");
            assert_eq!(arrows.matches('→').count(), places.len());
        }
    }

    /// A `:grep` hit's stops start after its place, whose own tab is fixed.
    #[test]
    fn a_hits_stops_are_counted_from_its_text() {
        let rule = TabRule {
            width: 4,
            stops: Some(TabStops::AfterPlace(4)),
        };
        let line = Line::from(vec![Span::raw("a\tb:1:1: "), Span::raw("x\ty")]);
        let (drawn, _) = rule.of(&line).draw(&line, None);
        assert_eq!(drawn.to_string(), "a    b:1:1: x   y");
    }

    /// What is painted for a range of columns is what is copied for it.
    #[test]
    fn a_range_takes_each_tab_it_touches_whole() {
        let (tabs, text) = (stops(8), "a\tbc\t\td");
        let line = Line::from(text.to_owned());
        let (_, places) = tabs.draw(&line, None);
        let end = tabs.end(text.chars());
        for from in 0..end {
            for to in from..end + 2 {
                let (first, last) = whole(&places, from, to);
                assert_eq!(
                    tabs.between(text, from, to),
                    tabs.between(text, first, last),
                    "{from} to {to}"
                );
            }
        }
        assert_eq!(tabs.between(text, 3, 9), "\tbc");
        for (index, c) in text.char_indices() {
            let at = column(&places, index);
            assert!(tabs.between(text, at, at).starts_with(c), "{index}");
        }
    }
}
