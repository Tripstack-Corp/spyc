//! Reads the live viewport into a [`Frame`] in two steps, of which only the
//! first needs the terminal.
//!
//! [`Reader::begin`] has libghostty copy the rows that changed since the last
//! frame into its render state: that is all the pane's lock is held for.
//! [`Reader::frame`] then takes those rows out of the render state, cell by
//! cell, while the worker may be parsing again. What it reads is the screen as
//! it was at `begin`.
//!
//! The terminal keeps one set of changed marks and `begin` clears them, so a
//! terminal has one reader and a new terminal gets a new one. A row whose soft
//! wrap ended isn't always marked, so the wraps are not taken from here:
//! `GhosttyScreen::read_wraps` has them from the terminal, each time.

use super::super::engine::{CellStyle, Wide};
use super::frame::Frame;
use super::{
    CellData, CellsData, RsData, RsRowData, content_tag_bg, default_style, ffi, style_from,
    wide_from_raw,
};

/// `rs`, `it` and `rc` are null if their constructor failed, which every
/// render-state call answers with an error or `false`. They belong to the
/// reader alone, so `&mut self` is all the serialization they need.
pub(super) struct Reader {
    rs: ffi::GhosttyRenderState,
    it: ffi::GhosttyRenderStateRowIterator,
    rc: ffi::GhosttyRenderStateRowCells,
    frame: Frame,
    /// An update was begun, and its rows aren't in `frame` yet.
    begun: bool,
    /// `frame` isn't the render state's last one, so its unchanged rows can't
    /// be kept.
    whole: bool,
    /// How many rows were read from the render state.
    #[cfg(test)]
    pub rows_read: usize,
}

impl Reader {
    pub fn new() -> Self {
        let mut it: ffi::GhosttyRenderStateRowIterator = std::ptr::null_mut();
        let mut rc: ffi::GhosttyRenderStateRowCells = std::ptr::null_mut();
        // SAFETY: null allocators select the default one, and each slot is a
        // writable handle that stays null if its constructor fails.
        unsafe {
            let _ = ffi::ghostty_render_state_row_iterator_new(std::ptr::null(), &raw mut it);
            let _ = ffi::ghostty_render_state_row_cells_new(std::ptr::null(), &raw mut rc);
        }
        Self {
            rs: render_state(),
            it,
            rc,
            frame: Frame::default(),
            begun: false,
            whole: true,
            #[cfg(test)]
            rows_read: 0,
        }
    }

    /// Copy what changed in the live viewport of `t`, `rows` by `cols`, since
    /// the last call. `t` must be live and the caller must hold it, as for any
    /// read of a terminal. `None` when the render state can't: the frame is
    /// then the caller's to fill, through [`Self::fill`].
    pub fn begin(
        &mut self,
        t: ffi::GhosttyTerminal,
        (rows, cols): (u16, u16),
    ) -> Option<&mut Frame> {
        self.finish();
        if self.it.is_null() || self.rc.is_null() {
            return None;
        }
        // SAFETY: the caller holds `t`, which is live, and `rs` is this
        // reader's own.
        if unsafe { ffi::ghostty_render_state_begin_update(self.rs, t) } != spyc_vt_sys::SUCCESS {
            // It may have cleared some of the terminal's marks without copying
            // their rows. A new render state copies every row.
            // SAFETY: `rs` is live or null, and is replaced at once.
            unsafe { ffi::ghostty_render_state_free(self.rs) };
            self.rs = render_state();
            self.whole = true;
            return None;
        }
        self.whole |= self.frame.reshape(rows, cols);
        self.begun = true;
        Some(&mut self.frame)
    }

    /// The frame, for the caller to fill whole by another road.
    pub fn fill(&mut self) -> &mut Frame {
        self.finish();
        self.whole = true;
        &mut self.frame
    }

    /// The frame last begun or filled.
    pub fn frame(&mut self) -> &Frame {
        self.finish();
        &self.frame
    }

    /// Take the rows of an update begun into the frame.
    fn finish(&mut self) {
        if !std::mem::take(&mut self.begun) {
            return;
        }
        let whole = std::mem::replace(&mut self.whole, false);
        // SAFETY: `rs` is this reader's own, and an update of it was begun.
        // `it` is filled from it here and read before its next update. `y` is
        // a writable `u16`.
        unsafe {
            let _ = ffi::ghostty_render_state_end_update(self.rs);
            let mut it = self.it;
            if ffi::ghostty_render_state_get(
                self.rs,
                RsData::GHOSTTY_RENDER_STATE_DATA_ROW_ITERATOR,
                (&raw mut it).cast(),
            ) != spyc_vt_sys::SUCCESS
            {
                self.whole = true;
                return;
            }
            let mut next = 0;
            loop {
                let mut y = next;
                let more = if whole {
                    ffi::ghostty_render_state_row_iterator_next(it)
                } else {
                    ffi::ghostty_render_state_row_iterator_next_dirty(it, &raw mut y)
                };
                if !more {
                    break;
                }
                self.read_row(y);
                next = y.saturating_add(1);
            }
            let _ = ffi::ghostty_render_state_clean(self.rs);
        }
    }

    /// Read the row `it` is on into the frame's row `y`.
    fn read_row(&mut self, y: u16) {
        let cols = self.frame.cols;
        let Some(row) = self.frame.rows.get_mut(usize::from(y)) else {
            return;
        };
        row.clear();
        #[cfg(test)]
        {
            self.rows_read += 1;
        }
        // SAFETY: `it` is on a row of `rs`, which isn't updated before `rc` is
        // filled from it and read. Every out pointer is a local of the type its
        // tag names.
        unsafe {
            let mut rc = self.rc;
            if ffi::ghostty_render_state_row_get(
                self.it,
                RsRowData::GHOSTTY_RENDER_STATE_ROW_DATA_CELLS,
                (&raw mut rc).cast(),
            ) == spyc_vt_sys::SUCCESS
            {
                let mut last = (0, CellStyle::default());
                while ffi::ghostty_render_state_row_cells_next(rc) {
                    let style = read_cell(rc, &mut last, &mut row.text);
                    row.push(style);
                }
            }
        }
        row.pad_to(cols);
    }
}

fn render_state() -> ffi::GhosttyRenderState {
    let mut rs: ffi::GhosttyRenderState = std::ptr::null_mut();
    // SAFETY: a null allocator selects the default one, and `rs` is a writable
    // handle that stays null if the constructor fails.
    let _ = unsafe { ffi::ghostty_render_state_new(std::ptr::null(), &raw mut rs) };
    rs
}

/// Append the text of the cell `rc` is on to `text`. Most fit in a few bytes;
/// a longer cluster, as a long emoji sequence, is read again into as many as
/// it needs (#2794).
fn push_cell_text(rc: ffi::GhosttyRenderStateRowCells, text: &mut String) {
    let mut scratch = [0u8; 64];
    let need = match cell_text_into(rc, &mut scratch) {
        Ok(len) => {
            text.push_str(&String::from_utf8_lossy(&scratch[..len]));
            return;
        }
        Err(Some(need)) => need,
        Err(None) => return,
    };
    let mut long = vec![0u8; need];
    if let Ok(len) = cell_text_into(rc, &mut long) {
        text.push_str(&String::from_utf8_lossy(&long[..len]));
    }
}

/// The text of the cell `rc` is on, written into `buf`: how many bytes, or,
/// where `buf` is too small, `Some` of how many it needs.
fn cell_text_into(
    rc: ffi::GhosttyRenderStateRowCells,
    buf: &mut [u8],
) -> Result<usize, Option<usize>> {
    let mut gb = ffi::GhosttyBuffer {
        ptr: buf.as_mut_ptr(),
        cap: buf.len(),
        len: 0,
    };
    // SAFETY: `rc` is on a cell, and `gb` describes `buf` exactly.
    let ok = unsafe {
        ffi::ghostty_render_state_row_cells_get(
            rc,
            CellsData::GHOSTTY_RENDER_STATE_ROW_CELLS_DATA_GRAPHEMES_UTF8,
            (&raw mut gb).cast(),
        )
    };
    if ok == spyc_vt_sys::SUCCESS && gb.len <= buf.len() {
        Ok(gb.len)
    } else if ok == ffi::GhosttyResult::GHOSTTY_OUT_OF_SPACE && gb.len > buf.len() {
        Err(Some(gb.len))
    } else {
        Err(None)
    }
}

/// The style of the cell `rc` is on, its text appended to `text`. `last` is
/// the row's last style id and what it reads as: a row's cells share one
/// table of styles, where 0 is no style. `rc` must be on a cell of a render
/// state that isn't being updated.
fn read_cell(
    rc: ffi::GhosttyRenderStateRowCells,
    last: &mut (ffi::GhosttyStyleId, CellStyle),
    text: &mut String,
) -> CellStyle {
    let mut raw: ffi::GhosttyCell = 0;
    // SAFETY: `rc` is on a cell, and `RAW` writes a `GhosttyCell`.
    let _ = unsafe {
        ffi::ghostty_render_state_row_cells_get(
            rc,
            CellsData::GHOSTTY_RENDER_STATE_ROW_CELLS_DATA_RAW,
            (&raw mut raw).cast(),
        )
    };
    let wide = wide_from_raw(raw);
    let bg = content_tag_bg(raw);
    // A spacer tail carries no glyph of its own, nor does a cell that is only
    // a background.
    if wide != Wide::Tail && bg.is_none() {
        push_cell_text(rc, text);
    }
    let mut id: ffi::GhosttyStyleId = 0;
    // SAFETY: a `GhosttyCell` is a value, and `STYLE_ID` writes a
    // `GhosttyStyleId`.
    let _ = unsafe {
        ffi::ghostty_cell_get(
            raw,
            CellData::GHOSTTY_CELL_DATA_STYLE_ID,
            (&raw mut id).cast(),
        )
    };
    if id != last.0 {
        let mut st = default_style();
        // SAFETY: `rc` is on a cell, and `STYLE` writes a `GhosttyStyle`.
        let _ = unsafe {
            ffi::ghostty_render_state_row_cells_get(
                rc,
                CellsData::GHOSTTY_RENDER_STATE_ROW_CELLS_DATA_STYLE,
                (&raw mut st).cast(),
            )
        };
        *last = (id, style_from(&st, Wide::Narrow));
    }
    CellStyle {
        wide,
        bg: bg.unwrap_or(last.1.bg),
        ..last.1
    }
}

#[cfg(test)]
impl super::GhosttyScreen {
    /// How many rows its frames have read from the engine.
    pub fn rows_read(&self) -> usize {
        self.lock_reader().rows_read
    }
}

impl Drop for Reader {
    fn drop(&mut self) {
        // SAFETY: `drop` runs once, so each handle is freed once and never
        // used after. Each may be null.
        unsafe {
            ffi::ghostty_render_state_row_cells_free(self.rc);
            ffi::ghostty_render_state_row_iterator_free(self.it);
            ffi::ghostty_render_state_free(self.rs);
        }
    }
}
