//! One materialized frame: what every read of the screen answers from.

use super::super::engine::{CellStyle, MouseEncoding, MouseMode, TerminalScreen, Wide};
use super::super::modes::Modes;

/// A row's text is one `String` with an end per cell rather than a `String`
/// per cell — 1,920 allocations a frame is the shape this exists to avoid.
#[derive(Default, PartialEq, Debug)]
pub(super) struct Row {
    styles: Vec<CellStyle>,
    pub text: String,
    ends: Vec<usize>,
    /// Does it continue into the next one (a soft wrap)?
    pub wrapped: bool,
}

impl Row {
    pub fn clear(&mut self) {
        self.styles.clear();
        self.text.clear();
        self.ends.clear();
        self.wrapped = false;
    }

    /// The next cell, whose text is what `text` gained since the last.
    pub fn push(&mut self, style: CellStyle) {
        self.styles.push(style);
        self.ends.push(self.text.len());
    }

    /// A short row still owes the grid its full width.
    pub fn pad_to(&mut self, cols: u16) {
        self.styles.resize(usize::from(cols), CellStyle::default());
        self.ends.resize(usize::from(cols), self.text.len());
    }

    fn cells(&self) -> impl Iterator<Item = (CellStyle, &str)> {
        let mut start = 0;
        self.styles.iter().zip(&self.ends).map(move |(style, end)| {
            let text = &self.text[start..*end];
            start = *end;
            (*style, text)
        })
    }

    fn cell(&self, col: u16) -> Option<(CellStyle, &str)> {
        let i = usize::from(col);
        let start = if i == 0 { 0 } else { *self.ends.get(i - 1)? };
        Some((*self.styles.get(i)?, &self.text[start..*self.ends.get(i)?]))
    }
}

/// The screen as it was at one moment: its grid, its cursor and its modes.
#[derive(Default)]
pub struct Frame {
    pub(super) rows: Vec<Row>,
    pub(super) cols: u16,
    pub(super) cursor: (u16, u16),
    pub(super) cursor_hidden: bool,
    pub(super) modes: Modes,
}

impl Frame {
    /// Give the frame `rows` by `cols`. True when it had another shape, and
    /// so holds nothing of use.
    pub(super) fn reshape(&mut self, rows: u16, cols: u16) -> bool {
        if (rows, cols) == self.size() {
            return false;
        }
        self.cols = cols;
        self.rows.resize_with(usize::from(rows), Row::default);
        true
    }
}

impl TerminalScreen for Frame {
    fn size(&self) -> (u16, u16) {
        // Given by `reshape`, from a `u16`.
        (
            u16::try_from(self.rows.len()).unwrap_or(u16::MAX),
            self.cols,
        )
    }

    fn cursor_position(&self) -> (u16, u16) {
        self.cursor
    }

    fn hide_cursor(&self) -> bool {
        self.cursor_hidden
    }

    fn alternate_screen(&self) -> bool {
        self.modes.alternate_screen
    }

    fn bracketed_paste(&self) -> bool {
        self.modes.bracketed_paste
    }

    fn application_cursor(&self) -> bool {
        self.modes.application_cursor
    }

    fn mouse_protocol(&self) -> (MouseMode, MouseEncoding) {
        self.modes.mouse
    }

    fn cell_style(&self, row: u16, col: u16) -> Option<CellStyle> {
        Some(self.rows.get(usize::from(row))?.cell(col)?.0)
    }

    fn cell_text(&self, row: u16, col: u16, out: &mut String) -> bool {
        let cell = self.rows.get(usize::from(row)).and_then(|r| r.cell(col));
        cell.is_some_and(|(_, text)| {
            out.push_str(text);
            true
        })
    }

    fn read_row(&self, row: u16, mut cell: impl FnMut(u16, CellStyle, &str)) {
        if let Some(row) = self.rows.get(usize::from(row)) {
            for (col, (style, text)) in (0..self.cols).zip(row.cells()) {
                cell(col, style, text);
            }
        }
    }

    fn contents(&self) -> String {
        let row = |row: &Row| {
            let mut out = String::with_capacity(usize::from(self.cols));
            for (style, text) in row.cells() {
                push_cell(&mut out, style, text);
            }
            out.trim_end().to_string()
        };
        self.rows.iter().map(row).collect::<Vec<_>>().join("\n")
    }

    fn contents_between(&self, sr: u16, sc: u16, er: u16, ec: u16) -> String {
        let mut out = String::new();
        for r in sr..=er {
            let Some(row) = self.rows.get(usize::from(r)) else {
                break;
            };
            let first = if r == sr { sc } else { 0 };
            let last = if r == er { ec } else { self.cols };
            let cells = row.cells().take(usize::from(last));
            for (style, text) in cells.skip(usize::from(first)) {
                push_cell(&mut out, style, text);
            }
            // A soft wrap continues the line; only a hard end breaks it.
            if r != er && !row.wrapped {
                out.push('\n');
            }
        }
        out
    }

    fn row_wrapped(&self, row: u16) -> bool {
        self.rows.get(usize::from(row)).is_some_and(|r| r.wrapped)
    }

    // A frame is its visible rows only, with no history to move in.
    fn scrollback(&self) -> usize {
        0
    }

    fn set_scrollback(&mut self, _: usize) {}
}

/// A blank cell reads as a space, and a wide glyph's second half as nothing.
fn push_cell(out: &mut String, style: CellStyle, text: &str) {
    if !text.is_empty() {
        out.push_str(text);
    } else if style.wide != Wide::Tail {
        out.push(' ');
    }
}
