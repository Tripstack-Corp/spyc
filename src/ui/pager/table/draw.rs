//! The table on the screen: only the rows and the columns that show are taken
//! from the text and formatted. A frame settles which ones those are, so that
//! the reader's cell is among them whatever the room is now.

use ratatui::{
    Frame,
    layout::Rect,
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::Paragraph,
};
use unicode_segmentation::UnicodeSegmentation;

use super::super::PagerView;
use super::super::layout::wrap_line_capped;
use super::Table;
use super::rows::{WIDEST, cell_width};
use crate::ui::theme::Theme;
use crate::ui::{display_width, hidden};

/// The blank columns between two of the table's.
const GAP: usize = 2;

/// The least a column cut by the screen's edge shows.
const LEAST: usize = 4;

/// The most of a field that is laid out on its side, in bytes.
const LONGEST: usize = 64 * 1024;

pub fn render(frame: &mut Frame, area: Rect, view: &PagerView, table: &Table, theme: &Theme) {
    let height = usize::from(area.height);
    let mut lines = if table.on_its_side {
        view.last_viewport_h.set(area.height);
        table.fields_down(area, theme)
    } else {
        view.last_viewport_h.set(area.height.saturating_sub(1));
        let basis = table.rows().max(view.line_count_hint.unwrap_or(0));
        let (_, gutter, _) = view.gutter_widths(basis);
        table.rows_down(area, gutter, !view.streaming, theme)
    };
    let dim = Style::default()
        .fg(theme.status_suffix)
        .add_modifier(Modifier::DIM);
    if lines.len() < height && !view.streaming && !table.on_its_side {
        let end = table.ends.as_deref().unwrap_or("[EOF]");
        lines.push(Line::styled(end.to_owned(), dim));
    }
    if !view.streaming {
        lines.resize(height.max(lines.len()), Line::styled("~", dim));
    }
    frame.render_widget(Paragraph::new(lines), area);
}

/// A column that shows: which one, and how wide.
type Shown = (usize, usize);

impl Table {
    /// The columns that fit in `room`, the reader's among them.
    fn columns_in(&self, room: usize) -> Vec<Shown> {
        let width = |col: usize| self.columns[col].width.clamp(1, room.max(1));
        if self.columns.is_empty() {
            return Vec::new();
        }
        let (mut first, mut taken) = (self.col, width(self.col));
        while first > 0 && taken + GAP + width(first - 1) <= room {
            taken += GAP + width(first - 1);
            first -= 1;
        }
        let left = self.left.get().clamp(first, self.col);
        self.left.set(left);
        let (mut shown, mut at) = (Vec::new(), 0);
        for col in left..self.columns.len() {
            let fits = width(col).min(room.saturating_sub(at));
            if fits < width(col).min(LEAST) || fits == 0 {
                break;
            }
            shown.push((col, fits));
            at += fits + GAP;
        }
        shown
    }

    /// The header and the rows below it, with a line left after the last one if
    /// the table has `ended`, to say so in.
    fn rows_down(
        &self,
        area: Rect,
        gutter: usize,
        ended: bool,
        theme: &Theme,
    ) -> Vec<Line<'static>> {
        let room = usize::from(area.width).saturating_sub(gutter);
        let height = usize::from(area.height).saturating_sub(1);
        let end = usize::from(ended && height > 1);
        let last_top = (self.rows() + end).saturating_sub(height);
        let below = if self.row + 1 >= self.rows() { end } else { 0 };
        let to_show_it = (self.row + 1 + below).saturating_sub(height.max(1));
        let top = self.top.get().min(last_top).clamp(to_show_it, self.row);
        self.top.set(top);

        let shown = self.columns_in(room);
        let numbers = Style::default().fg(theme.status_suffix);
        let names = Style::default()
            .fg(theme.status_user)
            .add_modifier(Modifier::BOLD | Modifier::UNDERLINED);
        let mut spans = vec![Span::styled(" ".repeat(gutter), numbers)];
        for (i, &(col, width)) in shown.iter().enumerate() {
            let name = self.header.get(col).map_or("", String::as_str);
            spans.push(Span::styled(
                " ".repeat(if i > 0 { GAP } else { 0 }),
                numbers,
            ));
            spans.extend(self.cell_spans(name, (col, width), names, theme));
        }
        let mut lines = vec![Line::from(spans)];
        for row in top..self.rows().min(top + height) {
            let number = if gutter > 0 {
                format!("{:>width$} ", row + 1, width = gutter - 1)
            } else {
                String::new()
            };
            let mut spans = vec![Span::styled(number, numbers)];
            spans.extend(self.row_spans(row, room, &shown, theme));
            lines.push(Line::from(spans));
        }
        lines
    }

    fn row_spans(
        &self,
        row: usize,
        room: usize,
        shown: &[Shown],
        theme: &Theme,
    ) -> Vec<Span<'static>> {
        let fields = self.fields(row + 1);
        let is_readers = row == self.row;
        let plain = if is_readers {
            theme.mark(Style::default(), theme.cursor_bg_dim)
        } else {
            Style::default()
        };
        let (mut spans, mut at) = (Vec::new(), 0);
        for (i, &(col, width)) in shown.iter().enumerate() {
            if i > 0 {
                spans.push(Span::styled(" ".repeat(GAP), plain));
                at += GAP;
            }
            let field = fields.get(col).unwrap_or_default();
            let mut style = plain;
            if self.find.as_ref().is_some_and(|find| find.is_in(field)) {
                style = theme.mark(style, theme.other);
            }
            if is_readers && col == self.col {
                style = theme
                    .mark(style, theme.cursor_bg)
                    .add_modifier(Modifier::BOLD | theme.mono_underline());
            }
            spans.extend(self.cell_spans(field, (col, width), style, theme));
            at += width;
        }
        spans.push(Span::styled(" ".repeat(room.saturating_sub(at)), plain));
        spans
    }

    /// `field` in the `width` columns of the table's column `col`: cut with a
    /// `…`, or filled out, at the left for a number.
    fn cell_spans(
        &self,
        field: &str,
        (col, width): Shown,
        style: Style,
        theme: &Theme,
    ) -> Vec<Span<'static>> {
        #[cfg(test)]
        super::tests::work::cell();
        let (mut spans, taken) = cut_to(field, width, style, theme);
        let blank = Span::styled(" ".repeat(width.saturating_sub(taken)), style);
        if self.columns[col].is_numeric() {
            spans.insert(0, blank);
        } else {
            spans.push(blank);
        }
        spans
    }

    /// The reader's record on its side: each field beside its column's name, on
    /// as many lines as it needs.
    fn fields_down(&self, area: Rect, theme: &Theme) -> Vec<Line<'static>> {
        let (width, height) = (usize::from(area.width), usize::from(area.height));
        let names = self.header.iter().take(4096).map(|name| cell_width(name));
        let name_w = names.max().unwrap_or(0).min(WIDEST).min(width / 3).max(1);
        let room = width.saturating_sub(name_w + GAP).max(1);
        let fields = self.fields(self.row + 1);
        let laid_out = |col: usize, most: usize| -> Vec<Line<'static>> {
            field_lines(fields.get(col).unwrap_or_default(), room, most, theme)
        };

        let own = laid_out(self.col, LONGEST);
        self.lines_in_field.set(own.len());
        let inside = self.inside.get().min(own.len().saturating_sub(height));
        self.inside.set(inside);
        // As many fields above it as leave room for the whole of it.
        let (mut first, mut taken) = (self.col, own.len() - inside);
        while inside == 0 && first > 0 {
            taken += laid_out(first - 1, height + 1).len();
            if taken > height {
                break;
            }
            first -= 1;
        }
        let first = self.first_field.get().clamp(first, self.col);
        self.first_field.set(first);

        let mut lines = Vec::new();
        for col in first..self.columns.len() {
            if lines.len() >= height {
                break;
            }
            let (field, skipped) = if col == self.col {
                (own.clone(), inside)
            } else {
                (laid_out(col, height - lines.len()), 0)
            };
            let name = self.header.get(col).map_or("", String::as_str);
            let field = field.into_iter().enumerate().skip(skipped);
            for (i, line) in field.take(height - lines.len()) {
                let named = if i == 0 { name } else { "" };
                lines.push(self.named(named, name_w, line, col, theme));
            }
        }
        lines
    }

    /// One line of a field beside its column's name.
    fn named(
        &self,
        name: &str,
        name_w: usize,
        line: Line<'static>,
        col: usize,
        theme: &Theme,
    ) -> Line<'static> {
        #[cfg(test)]
        super::tests::work::cell();
        let mut style = Style::default()
            .fg(theme.status_user)
            .add_modifier(Modifier::BOLD);
        if col == self.col {
            style = theme
                .mark(style, theme.cursor_bg)
                .add_modifier(theme.mono_underline());
        }
        let (mut spans, taken) = cut_to(name, name_w, style, theme);
        spans.push(Span::styled(" ".repeat(name_w - taken), style));
        spans.push(Span::raw(" ".repeat(GAP)));
        let found = |text: &str| self.find.as_ref().is_some_and(|find| find.is_in(text));
        let found = found(&line.to_string());
        spans.extend(line.spans.into_iter().map(|mut span| {
            if found {
                span.style = theme.mark(span.style, theme.other);
            }
            span
        }));
        Line::from(spans)
    }
}

/// `text` with its hidden characters marked, a tab and a line's end too.
fn marked(text: &str, style: Style, theme: &Theme) -> Line<'static> {
    let line = Line::from(Span::styled(text.to_owned(), style));
    let marks = hidden::in_cell(text);
    if marks.is_empty() {
        return line;
    }
    hidden::mark_line(&line, &marks, theme.pick)
}

/// The start of `field`, of `width` columns at most, and how many it takes.
fn cut_to(field: &str, width: usize, style: Style, theme: &Theme) -> (Vec<Span<'static>>, usize) {
    // Few characters take no column of their own.
    let most = 4 * width + 16;
    let end = field
        .char_indices()
        .nth(most)
        .map_or(field.len(), |(at, _)| at);
    let line = marked(&field[..end], style, theme);
    let whole: usize = line.spans.iter().map(|s| display_width(&s.content)).sum();
    if whole <= width && end == field.len() {
        return (line.spans, whole);
    }
    let (mut spans, mut taken) = (Vec::new(), 0);
    let room = width.saturating_sub(1);
    'cut: for span in line.spans {
        let mut kept = String::new();
        for cluster in span.content.graphemes(true) {
            let w = display_width(cluster);
            if taken + w > room {
                spans.push(Span::styled(kept, span.style));
                break 'cut;
            }
            taken += w;
            kept.push_str(cluster);
        }
        spans.push(Span::styled(kept, span.style));
    }
    if width > 0 {
        spans.push(Span::styled("…", style));
        taken += 1;
    }
    (spans, taken)
}

/// `field` on lines of `width` columns, broken where it has line ends, no more
/// than `most`. One at least.
fn field_lines(field: &str, width: usize, most: usize, theme: &Theme) -> Vec<Line<'static>> {
    let end = field.floor_char_boundary(LONGEST.min(field.len()));
    let mut lines = Vec::new();
    for line in field[..end].split('\n') {
        if lines.len() >= most {
            break;
        }
        let line = line.strip_suffix('\r').unwrap_or(line);
        let line = marked(line, Style::default(), theme);
        lines.extend(wrap_line_capped(&line, width, most - lines.len()));
    }
    if end < field.len() {
        let size = crate::ui::format_size(field.len() as u64);
        lines.push(Line::styled(
            format!("… {size} in all: y copies it"),
            Style::default().fg(theme.pick),
        ));
    }
    lines
}
