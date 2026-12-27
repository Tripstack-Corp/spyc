//! The outline beside a page: its headings, each as deep as it is, the one
//! being read marked. The page's text gets the rest of the pager, and all of it
//! where that would be too narrow.
//!
//! The panel takes a list of entries in the order of their places and draws
//! only the ones it has rows for, so a page with thousands costs what one
//! screen of them does.

use std::cell::Cell;

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use super::PagerView;
use crate::ui::theme::Theme;
use crate::ui::{display_pad_right, display_truncate, display_width, hidden};

/// What the panel lists: a depth, a text and the line it is at.
pub use crate::ui::markdown::Heading as Entry;

/// The narrowest the outline gets, its edge included.
pub const NARROWEST: u16 = 24;

/// The columns the text beside it keeps, its line numbers included.
pub const TEXT_KEEPS: u16 = 60;

/// How wide the outline is where nothing says otherwise, in percent of the
/// pager.
pub const PERCENT: u16 = 15;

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
    /// The entry on its first row.
    first: Cell<usize>,
    /// The entry marked and the place on the top row in the last frame. The
    /// list stays where the wheel put it until one of them changes.
    followed: Cell<Option<(usize, (usize, usize))>>,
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
    /// is still there, else the last one at or above the top row.
    pub(super) fn section_read(&self) -> Option<usize> {
        let top = self.top_place();
        let went_to = self.outline.went_to.filter(|(_, place)| *place == top);
        went_to
            .map(|(entry, _)| entry)
            .or_else(|| self.section_at_the_top())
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

    fn entries(&self) -> &[Entry] {
        self.md_fold.as_ref().map_or(&[], |fold| &fold.headings)
    }

    /// Move the outline's cursor `by` entries and show the text there at once.
    /// One hidden in a fold shows the fold, which stays closed.
    pub fn move_in_outline(&mut self, by: isize) {
        let Some(last) = self.entries().len().checked_sub(1) else {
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
        let entry = self.outline.first.get() + usize::from(row - area.y);
        Some(if entry < self.entries().len() {
            Spot::Entry(entry)
        } else {
            Spot::Nothing
        })
    }

    /// The width that puts the outline's edge at `column`.
    pub const fn outline_width_to(&self, column: u16) -> u16 {
        self.outline.area.get().right().saturating_sub(column)
    }

    /// Move the outline's list by `delta` rows, not the text.
    pub fn scroll_outline(&self, delta: i32) {
        let rows = usize::from(self.outline.area.get().height);
        let most = self.entries().len().saturating_sub(rows);
        let first = self.outline.first.get();
        let to = first.saturating_add_signed(isize::try_from(delta).unwrap_or(0));
        self.outline.first.set(to.min(most));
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

    /// The first entry to draw in `rows` rows: the one of the last frame, or one
    /// that has `read` in view if the reader moved since.
    fn first_shown(&self, read: Option<usize>, rows: usize) -> usize {
        let most = self.entries().len().saturating_sub(rows);
        let mut first = self.outline.first.get().min(most);
        let now = read.map(|entry| (entry, self.top_place()));
        if let Some(entry) = read
            && self.outline.followed.get() != now
        {
            // The one before it stays in view, and the one after.
            let beside = usize::from(rows > 2);
            let above = entry.saturating_sub(beside);
            let below = (entry + 1 + beside).saturating_sub(rows);
            first = first.min(above).max(below).min(most);
        }
        self.outline.followed.set(now);
        self.outline.first.set(first);
        first
    }
}

/// Draw `view`'s outline in `area`.
pub(super) fn render(frame: &mut Frame, area: Rect, view: &PagerView, theme: &Theme) {
    let rows = usize::from(area.height);
    let read = view.section_read();
    let first = view.first_shown(read, rows);
    let edge = Style::default().fg(theme.status_suffix);
    let width = usize::from(area.width).saturating_sub(1);
    let mut lines: Vec<Line<'static>> = Vec::with_capacity(rows);
    for (i, entry) in view.entries().iter().enumerate().skip(first).take(rows) {
        let mut spans = vec![Span::styled("\u{2502}", edge)];
        let style = Style::default().fg(theme.status_path);
        let style = if read != Some(i) {
            style
        } else if view.outline.focused {
            theme
                .mark(style, theme.cursor_bg)
                .add_modifier(Modifier::BOLD | theme.mono_underline())
        } else {
            theme
                .mark(style, theme.cursor_bg_dim)
                .add_modifier(Modifier::BOLD)
        };
        spans.push(Span::styled(entry_text(entry, width), style));
        lines.push(Line::from(spans));
    }
    lines.resize_with(rows, || Line::styled("\u{2502}", edge));
    frame.render_widget(Paragraph::new(lines), area);
}

/// `entry` as the outline shows it in `width` columns.
fn entry_text(entry: &Entry, width: usize) -> String {
    #[cfg(test)]
    crate::ui::markdown::outline::looked_at::add(1);
    // Half the width at most is indent, so the text of a deep one shows.
    let indent = (usize::from(entry.level.saturating_sub(1)) * 2).min(width / 2);
    let text = format!(" {:indent$}{}", "", hidden::title(&entry.text));
    let text = if display_width(&text) > width {
        format!(
            "{}\u{2026}",
            display_truncate(&text, width.saturating_sub(1))
        )
    } else {
        text
    };
    display_pad_right(&text, width)
}
