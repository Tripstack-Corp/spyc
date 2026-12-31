//! The outline beside a page: its headings, each as deep as it is, the one
//! being read marked, or a diff's files and their hunks, the file read marked
//! too. The page's text gets the rest of the pager, and all of it
//! where that would be too narrow.
//!
//! The panel takes a list of entries in the order of their places. One too long
//! for its width goes on in the rows after, so the list is laid out in rows
//! ([`Rows`]), once for a width: a frame of a page with thousands costs what one
//! screen of them does.

use std::cell::{Cell, Ref};

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use super::PagerView;
use crate::ui::diff_outline::Entries;
use crate::ui::theme::Theme;
use crate::ui::wrap::word_wrap_ranges;
use crate::ui::{display_pad_right, hidden};

/// What the panel lists: a depth, a text and the line it is at.
pub use crate::ui::markdown::Heading as Entry;

/// The narrowest the outline gets, its edge included.
pub const NARROWEST: u16 = 24;

/// The columns the text beside it keeps, its line numbers included: the outline
/// shows from a pager of 100 columns up.
pub const TEXT_KEEPS: u16 = 74;

/// How wide the outline is where nothing says otherwise, in percent of the
/// pager.
pub const PERCENT: u16 = 30;

/// Whether the outline shows and how wide: by the config, until the user says
/// otherwise.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Look {
    pub open: bool,
    /// Of the pager's width inside its borders.
    pub percent: u16,
    /// The columns the user gave it.
    pub by_hand: Option<u16>,
}

impl Default for Look {
    /// Closed: a view shows no outline until its owner says so.
    fn default() -> Self {
        Self {
            open: false,
            percent: PERCENT,
            by_hand: None,
        }
    }
}

impl Look {
    /// The columns the outline takes of a pager `room` wide inside its borders,
    /// or `None` when it is closed or the text beside it would be too narrow.
    pub fn width(self, room: u16) -> Option<u16> {
        let most = room.checked_sub(TEXT_KEEPS).filter(|w| *w >= NARROWEST)?;
        let share = u32::from(room) * u32::from(self.percent) / 100;
        let share = u16::try_from(share).unwrap_or(u16::MAX);
        let width = self.by_hand.unwrap_or(share);
        self.open.then(|| width.clamp(NARROWEST, most))
    }
}

/// The entries laid out for one width, in rows. They are kept with the entries
/// ([`super::outline::MarkdownFold`], [`super::diff::DiffPage`]), so another page
/// never has them.
pub(super) struct Rows {
    width: usize,
    texts: Vec<String>,
    /// The first row of each entry, and the end.
    starts: Vec<usize>,
}

impl Rows {
    pub(super) fn new(entries: &[Entry], width: usize) -> Self {
        let mut texts = Vec::with_capacity(entries.len());
        let mut starts = Vec::with_capacity(entries.len() + 1);
        for entry in entries {
            starts.push(texts.len());
            lay_out(entry, width, &mut texts);
        }
        starts.push(texts.len());
        Self {
            width,
            texts,
            starts,
        }
    }

    /// A diff's entries, each of one row.
    pub(super) fn of_diff(entries: &Entries, width: usize) -> Self {
        let row = |entry| {
            #[cfg(test)]
            crate::ui::markdown::outline::looked_at::add(1);
            entries.row(entry, width)
        };
        Self {
            width,
            texts: (0..entries.len()).map(row).collect(),
            starts: (0..=entries.len()).collect(),
        }
    }

    pub(super) const fn is_for(&self, width: usize) -> bool {
        self.width == width
    }

    /// The rows of `entry`.
    fn of(&self, entry: usize) -> std::ops::Range<usize> {
        let end = self.texts.len();
        let start = |entry: usize| self.starts.get(entry).copied().unwrap_or(end);
        start(entry)..start(entry + 1)
    }

    /// The entry `row` belongs to, if there is such a row.
    fn entry_at(&self, row: usize) -> Option<usize> {
        let after = self.starts.partition_point(|start| *start <= row);
        (row < self.texts.len()).then(|| after - 1)
    }

    /// The row at `place`: an entry, and how far into it. An entry that has
    /// fewer rows by now gives its last.
    fn row_at(&self, (entry, into): (usize, usize)) -> usize {
        let rows = self.of(entry);
        (rows.start + into).min(rows.end.saturating_sub(1))
    }

    /// The entry of `row`, and how far into it that is.
    fn place_of(&self, row: usize) -> (usize, usize) {
        let entry = self.entry_at(row).unwrap_or(0);
        (entry, row - self.of(entry).start)
    }
}

/// The outline of one view.
#[derive(Default)]
pub struct Panel {
    pub look: Look,
    /// It has the keys, while it is shown.
    focused: bool,
    /// The entry last gone to, and the place it put on the top row. It is the
    /// one being read until the view moves: the last ones can't get to the top.
    went_to: Option<(usize, (usize, usize))>,
    /// The width inside the pager's borders in the last frame.
    room: Cell<u16>,
    /// Where it was drawn, its edge the first column. Empty when it wasn't.
    area: Cell<Rect>,
    /// What is on its first row: an entry, and which of its rows.
    first: Cell<(usize, usize)>,
    /// The entry marked and the place on the text's top row as the wheel moved
    /// the list. The mark can be out of view until one of them changes.
    wheeled: Cell<Option<(usize, (usize, usize))>>,
}

/// What is under the pointer in the outline.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Spot {
    /// The line between the text and the list.
    Edge,
    Entry(usize),
    /// Below the last entry.
    Nothing,
}

impl PagerView {
    /// The columns the outline takes of a pager `room` wide inside its borders.
    pub(super) fn panel_width(&self, room: u16) -> Option<u16> {
        let shows = self.has_outline() && self.columns <= 1 && self.picker.is_none();
        if self.diff_kept {
            let is_beside = self.diff_beside > 0 && room >= self.diff_beside + TEXT_KEEPS;
            return (shows && is_beside).then_some(self.diff_beside);
        }
        self.outline.look.width(room).filter(|_| shows)
    }

    /// Whether the outline shows, at the size of the last frame.
    pub fn outline_shows(&self) -> bool {
        self.panel_width(self.outline.room.get()).is_some()
    }

    /// Whether the outline has the keys.
    pub fn outline_has_the_keys(&self) -> bool {
        self.outline.focused && self.outline_shows()
    }

    pub const fn give_outline_the_keys(&mut self, give: bool) {
        self.outline.focused = give;
    }

    /// The width inside the borders in the last frame.
    pub const fn room(&self) -> u16 {
        self.outline.room.get()
    }

    /// Whether the outline would show if it was open.
    pub const fn has_room_for_the_outline(&self) -> bool {
        self.outline.room.get() >= TEXT_KEEPS + NARROWEST
    }

    /// The width the outline has now, and the one it would have with `columns`.
    pub fn outline_widths(&self, columns: u16) -> Option<(u16, u16)> {
        let room = self.outline.room.get();
        let by_hand = Look {
            by_hand: Some(columns),
            ..self.outline.look
        };
        Some((self.panel_width(room)?, by_hand.width(room)?))
    }

    /// The entry of the section being read: the one last gone to while the view
    /// is still there, else the last one at or above the top row. The last ones
    /// can't get to the top, so at the end of the page the outline marks the
    /// last of all.
    pub(super) fn section_read(&self) -> Option<usize> {
        self.section_gone_to().or_else(|| {
            if self.outline_shows() && self.is_at_its_end() {
                self.section_of(self.lines.len().saturating_sub(1))
            } else {
                self.section_at_the_top()
            }
        })
    }

    /// The entry last gone to, while the view is still there.
    pub(super) fn section_gone_to(&self) -> Option<usize> {
        let top = self.top_place();
        let went_to = self.outline.went_to.filter(|(_, place)| *place == top);
        went_to
            .map(|(entry, _)| entry)
            .filter(|entry| self.starts_on_the_screen(*entry))
    }

    /// Whether `entry` starts above the bottom of the screen. One gone to near
    /// the end is below the top row, and a lower window can put it below the
    /// screen (#2812).
    fn starts_on_the_screen(&self, entry: usize) -> bool {
        let Some(line) = self.line_of_section(entry) else {
            return false;
        };
        let row = self.row_showing(line);
        // Only one below the top row costs a screen's walk.
        row <= self.scroll || row < self.first_below(self.height_or_a_guess())
    }

    /// `entry` is the one being read, for as long as the view stays where it is.
    /// `None` leaves that to the top row.
    pub(super) fn now_reading(&mut self, entry: Option<usize>) {
        self.outline.went_to = entry.map(|entry| (entry, self.top_place()));
    }

    /// Take over what `old`, the same file as it was, had: who has the keys, and
    /// the entry last gone to if the file still has it on that line.
    pub(super) fn take_the_outline_of(&mut self, old: &Self) {
        self.outline.look = old.outline.look;
        self.outline.focused = old.outline.focused;
        self.outline.room.set(old.outline.room.get());
        self.outline.first.set(old.outline.first.get());
        if let Some((entry, place)) = old.outline.went_to
            && place == old.top_place()
            && let (Some(is), Some(was)) = (self.entries().get(entry), old.entries().get(entry))
            && (is.line, &is.text) == (was.line, &was.text)
        {
            self.now_reading(Some(entry));
        }
    }

    /// The entry marked, and the place on the text's top row.
    fn marked(&self) -> Option<(usize, (usize, usize))> {
        self.section_read().map(|entry| (entry, self.top_place()))
    }

    /// The outline's rows as last drawn, `None` before.
    fn rows_drawn(&self) -> Option<Ref<'_, Rows>> {
        let rows = match &self.diff {
            Some(page) => page.rows_drawn(),
            None => &self.md_fold.as_ref()?.rows,
        };
        Ref::filter_map(rows.borrow(), Option::as_ref).ok()
    }

    /// The outline's rows for `width` columns.
    fn rows_for(&self, width: usize) -> Option<Ref<'_, Rows>> {
        match &self.diff {
            Some(page) => Some(page.rows_for(width)),
            None => Some(self.md_fold.as_ref()?.rows_for(width)),
        }
    }

    /// How many entries the outline has.
    fn entry_count(&self) -> usize {
        match &self.diff {
            Some(page) => page.entries(),
            None => self.entries().len(),
        }
    }

    /// The headings of a Markdown page.
    fn entries(&self) -> &[Entry] {
        self.md_fold.as_ref().map_or(&[], |fold| &fold.headings)
    }

    /// Move the outline's cursor `by` entries and show the text there at once.
    /// One hidden in a fold shows the fold, which stays closed.
    pub fn move_in_outline(&mut self, by: isize) {
        let Some(last) = self.entry_count().checked_sub(1) else {
            return;
        };
        let to = match self.section_read() {
            Some(entry) => entry.saturating_add_signed(by).min(last),
            // Above the first heading.
            None if by > 0 => by.unsigned_abs().saturating_sub(1).min(last),
            None if by == isize::MIN => 0,
            None => return,
        };
        self.show_section(to);
    }

    /// Go to the entry the outline's cursor is on, to read there.
    pub fn read_in_outline(&mut self) {
        if let Some(entry) = self.section_read() {
            self.go_to_section(entry);
        }
    }

    /// Whether `(column, row)` is on the outline, and what is there.
    pub fn outline_spot(&self, column: u16, row: u16) -> Option<Spot> {
        let area = self.outline.area.get();
        if !area.contains((column, row).into()) {
            return None;
        }
        if column == area.x {
            return Some(Spot::Edge);
        }
        let entry = self.rows_drawn().and_then(|rows| {
            let first = rows.row_at(self.outline.first.get());
            rows.entry_at(first + usize::from(row - area.y))
        });
        Some(entry.map_or(Spot::Nothing, Spot::Entry))
    }

    /// The width that puts the outline's edge at `column`.
    pub const fn outline_width_to(&self, column: u16) -> u16 {
        self.outline.area.get().right().saturating_sub(column)
    }

    /// Move the outline's list by `delta` rows, not the text.
    pub fn scroll_outline(&self, delta: i32) {
        let Some(rows) = self.rows_drawn() else {
            return;
        };
        let height = usize::from(self.outline.area.get().height);
        let most = rows.texts.len().saturating_sub(height);
        let first = rows.row_at(self.outline.first.get());
        let to = first.saturating_add_signed(isize::try_from(delta).unwrap_or(0));
        let to = to.min(most);
        if to != first {
            self.outline.first.set(rows.place_of(to));
            self.outline.wheeled.set(self.marked());
        }
    }

    /// Part the pager's `body` between the text and the outline, and keep where
    /// each is: `None` for an outline that doesn't show.
    pub(super) fn part_for_the_outline(&self, body: Rect) -> (Rect, Option<Rect>) {
        self.outline.room.set(body.width);
        let Some(width) = self.panel_width(body.width) else {
            self.outline.area.set(Rect::ZERO);
            return (body, None);
        };
        let text = Rect {
            width: body.width - width,
            ..body
        };
        let panel = Rect {
            x: text.right(),
            width,
            ..body
        };
        self.outline.area.set(panel);
        (text, Some(panel))
    }

    /// The first of `rows` to draw in `height`: the one of the last frame, or
    /// one that has the whole entry `marked` in view.
    fn first_shown(
        &self,
        rows: &Rows,
        marked: Option<(usize, (usize, usize))>,
        height: usize,
    ) -> usize {
        let most = rows.texts.len().saturating_sub(height);
        let mut first = rows.row_at(self.outline.first.get()).min(most);
        if let Some((entry, _)) = marked
            && self.outline.wheeled.get() != marked
        {
            self.outline.wheeled.set(None);
            let of_it = rows.of(entry);
            // The row before it is in view too, and the one after.
            let beside = usize::from(of_it.len() + 2 <= height);
            let below = (of_it.end + beside).saturating_sub(height);
            // One taller than the panel shows from its first row.
            let above = of_it.start.saturating_sub(beside);
            first = first.max(below).min(above).min(most);
        }
        self.outline.first.set(rows.place_of(first));
        first
    }
}

/// Draw `view`'s outline in `area`.
pub(super) fn render(frame: &mut Frame, area: Rect, view: &PagerView, theme: &Theme) {
    let height = usize::from(area.height);
    let edge = Style::default().fg(theme.status_suffix);
    let width = usize::from(area.width).saturating_sub(1);
    let mut lines: Vec<Line<'static>> = Vec::with_capacity(height);
    if let Some(rows) = view.rows_for(width) {
        let marked = view.marked();
        let first = view.first_shown(&rows, marked, height);
        let entry = marked.map(|(entry, _)| entry);
        // A hunk's file is marked beside it.
        let file = entry.and_then(|entry| Some(view.diff.as_ref()?.file_entry(entry)));
        let file = file.map_or(0..0, |file| rows.of(file));
        let marked = entry.map_or(0..0, |entry| rows.of(entry));
        for (i, text) in rows.texts.iter().enumerate().skip(first).take(height) {
            #[cfg(test)]
            crate::ui::markdown::outline::looked_at::add(1);
            let style = Style::default().fg(theme.status_path);
            let style = if !marked.contains(&i) && !file.contains(&i) {
                style
            } else if view.outline.focused && marked.contains(&i) {
                theme
                    .mark(style, theme.cursor_bg)
                    .add_modifier(Modifier::BOLD | theme.mono_underline())
            } else {
                theme
                    .mark(style, theme.cursor_bg_dim)
                    .add_modifier(Modifier::BOLD)
            };
            lines.push(Line::from(vec![
                Span::styled("\u{2502}", edge),
                Span::styled(display_pad_right(text, width), style),
            ]));
        }
    }
    lines.resize_with(height, || Line::styled("\u{2502}", edge));
    frame.render_widget(Paragraph::new(lines), area);
}

/// Put `entry` in `rows` as the outline shows it in `width` columns: as many
/// rows as it needs, those after the first a little further in, or past its
/// number.
fn lay_out(entry: &Entry, width: usize, rows: &mut Vec<String>) {
    #[cfg(test)]
    crate::ui::markdown::outline::looked_at::add(1);
    // Half the width at most is indent, so the text of a deep one shows.
    let indent = (usize::from(entry.level.saturating_sub(1)) * 2).min(width / 2);
    let blank = 1 + indent;
    let room = width.saturating_sub(blank);
    let title = hidden::title(&entry.text);
    // A long number would leave too little beside it.
    let number = number_of(&title).filter(|number| number.len() <= room / 3);
    if let Some(number) = number {
        let text = &title[number.len()..];
        let further = blank + number.len();
        for (i, (from, to)) in word_wrap_ranges(text, width - further).iter().enumerate() {
            let before = if i == 0 { number } else { "" };
            let text = &text[*from..*to];
            rows.push(format!("{before:>further$}{text}"));
        }
        return;
    }
    let ranges = word_wrap_ranges(&title, room);
    let (from, to) = ranges[0];
    rows.push(format!("{:blank$}{}", "", &title[from..to]));
    if let Some((next, _)) = ranges.get(1) {
        let rest = &title[*next..];
        let further = blank + FURTHER_IN;
        for (from, to) in word_wrap_ranges(rest, width.saturating_sub(further)) {
            rows.push(format!("{:further$}{}", "", &rest[from..to]));
        }
    }
}

/// How much further in the rows of an entry after its first are.
const FURTHER_IN: usize = 2;

/// The number `title` starts with, as in `11. ` or `3.1 `, its space included.
fn number_of(title: &str) -> Option<&str> {
    let end = title.find(' ')?;
    let number = &title[..end];
    let digits = number.starts_with(|c: char| c.is_ascii_digit());
    let rest = |c: char| c.is_ascii_digit() || matches!(c, '.' | ')');
    let is_one = digits && number.contains(['.', ')']) && number.chars().all(rest);
    is_one.then(|| &title[..=end])
}
