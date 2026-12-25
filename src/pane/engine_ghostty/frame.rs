//! One materialized frame: what every read of the screen answers from.

use super::super::engine::{CellStyle, Wide};

/// Text is a flat `String` with a span per cell rather than a `String` per
/// cell — 1,920 allocations a frame is the shape this exists to avoid.
#[derive(Default)]
pub(super) struct Frame {
    pub rows: u16,
    pub cols: u16,
    pub styles: Vec<CellStyle>,
    pub text: String,
    pub spans: Vec<(u32, u32)>,
    /// Per row: does it continue into the next one (a soft wrap)?
    pub wrapped: Vec<bool>,
    /// The cursor when the frame was filled, which a held frame presents.
    pub cursor: (u16, u16),
    pub cursor_hidden: bool,
}

impl Frame {
    pub fn idx(&self, row: u16, col: u16) -> Option<usize> {
        (row < self.rows && col < self.cols)
            .then(|| usize::from(row) * usize::from(self.cols) + usize::from(col))
    }

    pub fn clear_for(&mut self, rows: u16, cols: u16) {
        self.rows = rows;
        self.cols = cols;
        self.styles.clear();
        self.text.clear();
        self.spans.clear();
        self.wrapped.clear();
    }

    pub fn read_row(&self, row: u16, mut cell: impl FnMut(u16, CellStyle, &str)) {
        let Some(first) = self.idx(row, 0) else {
            return;
        };
        for col in 0..self.cols {
            let i = first + usize::from(col);
            let (start, end) = self.spans[i];
            cell(
                col,
                self.styles[i],
                &self.text[start as usize..end as usize],
            );
        }
    }

    pub fn row_string(&self, row: u16) -> String {
        let mut out = String::with_capacity(usize::from(self.cols));
        self.read_row(row, |_, style, text| {
            if !text.is_empty() {
                out.push_str(text);
            } else if style.wide != Wide::Tail {
                out.push(' ');
            }
        });
        out.trim_end().to_string()
    }
}
