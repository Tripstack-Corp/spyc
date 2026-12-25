//! libghostty-vt behind the [`Engine`] seam.
//!
//! ## How a frame is read
//!
//! The seam offers random access (`cell_style(row, col)`, `cell_text(row, col,
//! out)`), and ghostty addresses cells by coordinate, so the obvious
//! implementation resolves a coordinate per call — two `ghostty_terminal_grid_ref`
//! lookups per cell, since style and text are separate calls. That is what this
//! started as, and it costs 80.0 us per 24x80 frame.
//!
//! Instead a frame is **materialized once** into [`Frame`] and every read
//! answers from it. The live viewport fills through `ghostty_render_state_*`,
//! which walks rows and cells with cursors rather than resolving coordinates:
//! 19.3 us for the same frame, 4.15x cheaper, reading the identical fields
//! (both sides compute `wide`; an earlier measurement that let the render state
//! skip it reported a flattering 7x).
//!
//! History reads — `ui::scrollback` walking back through the buffer — cannot
//! use the render state, which only ever presents the terminal's live
//! viewport. Those fill the same `Frame` through `grid_ref` instead. Two fill
//! paths is a divergence risk, so `both_fills_agree_on_the_live_viewport` pins
//! them against each other: an instrument that shares the subject's model
//! inherits its blind spots, and two fills that disagree would do exactly that.
//!
//! ## Synchronized output (DEC mode 2026)
//!
//! While a child has an update open, reads answer from the frame last
//! materialized, cursor included, which is what Ghostty's renderer does by
//! skipping frames until the mode resets. Programs that redraw several lines in
//! place (brew's download list) rely on it: mid-update a line can be erased
//! before it is rewritten. The pane worker publishes no output while an update is
//! open, and ends one left open past its timeout.
//!
//! ## Threading
//!
//! See the `ghostty-terminal-send` trap anchor below.

use std::cell::{Cell, RefCell};

// SPYC-TRAP(vendored-libc-symbols): linking `spyc_vt_sys` brings no C library
// function into spyc, which depends on the ghostty pin and the vendoring recipe.
use spyc_vt_sys::ffi::{
    GhosttyCellData as CellData, GhosttyPoint, GhosttyPointCoordinate, GhosttyPointTag,
    GhosttyRenderStateData as RsData, GhosttyRenderStateRowCellsData as CellsData,
    GhosttyRenderStateRowData as RsRowData, GhosttyRowData as RowData, GhosttyTerminalData as Data,
    GhosttyTerminalModeConfig, GhosttyTerminalOption as Opt, GhosttyTerminalScreen as ScreenKind,
};
use spyc_vt_sys::{ffi, scrollback};

use super::engine::{CellStyle, Color, Engine, MouseEncoding, MouseMode, TerminalScreen, Wide};
use super::modes::{Modes, SharedModes};

#[cfg(test)]
mod jar_fidelity;
mod jar_snapshot;
mod keys;
pub use jar_snapshot::snapshot_decodes;
mod replies;

/// DEC mode 2027 — grapheme clustering. See `GhosttyEngine::new` for why spyc
/// turns it on, and docs/architecture/panes.md → "Grapheme clustering (DEC mode 2027)".
const MODE_GRAPHEME_CLUSTER: u16 = 2027;

/// DEC mode 2026 — synchronized output.
const MODE_SYNCHRONIZED_OUTPUT: u16 = 2026;

/// One materialized frame: what every read answers from.
///
/// Text is a flat `String` with a span per cell rather than a `String` per
/// cell — 1,920 allocations a frame is the shape this exists to avoid.
#[derive(Default)]
struct Frame {
    rows: u16,
    cols: u16,
    styles: Vec<CellStyle>,
    text: String,
    spans: Vec<(u32, u32)>,
    /// Per row: does it continue into the next one (a soft wrap)?
    wrapped: Vec<bool>,
    /// The cursor when the frame was filled, which a held frame presents.
    cursor: (u16, u16),
    cursor_hidden: bool,
}

impl Frame {
    fn idx(&self, row: u16, col: u16) -> Option<usize> {
        (row < self.rows && col < self.cols)
            .then(|| usize::from(row) * usize::from(self.cols) + usize::from(col))
    }

    fn clear_for(&mut self, rows: u16, cols: u16) {
        self.rows = rows;
        self.cols = cols;
        self.styles.clear();
        self.text.clear();
        self.spans.clear();
        self.wrapped.clear();
    }
}

/// The `unsafe` blocks below lean on three facts. `t` is live from `new`,
/// which asserts it, to `Drop`. `rs`, `it` and `rc` are null if their
/// constructor failed, which every render-state call answers with an error or
/// `false`. And the engine is `Send` but not `Sync`, so a `&self` method never
/// reaches the handles from two threads, and none runs during a `&mut self` one.
pub struct GhosttyScreen {
    t: ffi::GhosttyTerminal,
    /// Reused across frames; `begin_update` is the only call needing the
    /// terminal, which is what keeps the pane's lock window to one call.
    rs: ffi::GhosttyRenderState,
    it: ffi::GhosttyRenderStateRowIterator,
    rc: ffi::GhosttyRenderStateRowCells,
    rows: u16,
    cols: u16,
    /// Scrollback view offset in rows. ghostty addresses history by
    /// coordinate, so the offset is ours to keep.
    view: usize,
    /// The row budget the seam was constructed with.
    ///
    /// ghostty retains history in pages and will not go below one — about 271
    /// rows at 80 columns — so a budget under that keeps more rows than asked
    /// for. The seam's contract is rows, so the ceiling is enforced here:
    /// history beyond the budget exists in the library but is not reachable
    /// through this screen. Without it a zero budget still shows history,
    /// which is what `scrollback_capacity_zero_emits_only_live` catches.
    budget: usize,
    frame: RefCell<Frame>,
    frame_valid: Cell<bool>,
    /// The frame shows the live viewport at the current size, so it can be
    /// held through a synchronized update.
    frame_live: Cell<bool>,
    /// The child's DEC 2026 state, read once per `process` rather than per
    /// cell read.
    synchronized: bool,
    /// Replies to the child's queries, written by the terminal's `write_pty`.
    /// A raw heap pointer, so moving the engine never moves what the callback's
    /// userdata points at.
    replies: *mut replies::Sink,
    /// How often a reader has gone through [`Self::with_frame`].
    #[cfg(test)]
    frame_reads: Cell<usize>,
}

pub struct GhosttyEngine {
    inner: GhosttyScreen,
    modes: SharedModes,
}

// SPYC-TRAP(ghostty-terminal-send): the C terminal is not thread-safe, only
// serializable; `Pane` serializes it with a mutex and never shares it.
#[allow(
    clippy::non_send_fields_in_send_ty,
    reason = "the raw handle is the point; soundness argument is the trap anchor"
)]
// SAFETY: libghostty-vt asks for serialized access, not thread affinity, and
// without `Sync` one thread at a time reaches the handles.
unsafe impl Send for GhosttyEngine {}

impl Drop for GhosttyEngine {
    fn drop(&mut self) {
        let s = &mut self.inner;
        // SAFETY: `drop` runs once, so each non-null handle is freed once and
        // never used after; `replies` came from `Box::into_raw` in `new`.
        unsafe {
            if !s.rc.is_null() {
                ffi::ghostty_render_state_row_cells_free(s.rc);
            }
            if !s.it.is_null() {
                ffi::ghostty_render_state_row_iterator_free(s.it);
            }
            if !s.rs.is_null() {
                ffi::ghostty_render_state_free(s.rs);
            }
            if !s.t.is_null() {
                ffi::ghostty_terminal_free(s.t);
            }
            // After the terminal, whose callback points at it.
            if !s.replies.is_null() {
                drop(Box::from_raw(s.replies));
            }
        }
    }
}

const fn point(tag: GhosttyPointTag::Type, col: u16, row: u32) -> GhosttyPoint {
    GhosttyPoint {
        tag,
        value: ffi::GhosttyPointValue {
            coordinate: GhosttyPointCoordinate { x: col, y: row },
        },
    }
}

const fn empty_grid_ref() -> ffi::GhosttyGridRef {
    ffi::GhosttyGridRef {
        node: std::ptr::null_mut(),
        x: 0,
        y: 0,
    }
}

fn default_style() -> ffi::GhosttyStyle {
    // SAFETY: `GhosttyStyle` is integers and unions of integers, all valid as
    // zero bytes.
    let mut st: ffi::GhosttyStyle = unsafe { std::mem::zeroed() };
    // SAFETY: `st` is a writable `GhosttyStyle`, a fixed 16-byte layout with no
    // size header.
    unsafe { ffi::ghostty_style_default(&raw mut st) };
    st
}

const fn colour(c: ffi::GhosttyStyleColor) -> Color {
    match c.tag as ffi::GhosttyStyleColorTag::Type {
        ffi::GhosttyStyleColorTag::GHOSTTY_STYLE_COLOR_PALETTE => {
            // SAFETY: the tag names `palette` as the union's active field.
            Color::Idx(unsafe { c.value.palette })
        }
        ffi::GhosttyStyleColorTag::GHOSTTY_STYLE_COLOR_RGB => {
            // SAFETY: the tag names `rgb` as the union's active field.
            let rgb = unsafe { c.value.rgb };
            Color::Rgb(rgb.r, rgb.g, rgb.b)
        }
        _ => Color::Default,
    }
}

/// Whether any bit of `mask` is set in the style's packed `flags`.
const fn style_flag(st: &ffi::GhosttyStyle, mask: u32) -> bool {
    st.flags as u32 & mask != 0
}

const fn style_from(st: &ffi::GhosttyStyle, wide: Wide) -> CellStyle {
    CellStyle {
        fg: colour(st.fg_color),
        bg: colour(st.bg_color),
        bold: style_flag(st, ffi::GHOSTTY_STYLE_FLAG_BOLD),
        dim: style_flag(st, ffi::GHOSTTY_STYLE_FLAG_FAINT),
        italic: style_flag(st, ffi::GHOSTTY_STYLE_FLAG_ITALIC),
        // Any underline style, single through dashed, is an underline here.
        underline: style_flag(st, ffi::GHOSTTY_STYLE_UNDERLINE_MASK),
        reverse: style_flag(st, ffi::GHOSTTY_STYLE_FLAG_INVERSE),
        wide,
    }
}

/// The background of a cell that carries no text and no style.
///
/// A cell erased while a background was set — htop's header bar, any
/// `ESC[K` under SGR — is stored with its colour in the CONTENT TAG, not in a
/// style: `BG_COLOR_PALETTE` / `BG_COLOR_RGB` mean "no text; background colour
/// from palette / as RGB". Reading only the style drops it, and the cell comes
/// back unstyled, so a coloured bar stops at its last glyph instead of
/// spanning the row.
///
/// The palette index is read as an INDEX rather than through the render
/// state's resolved `BG_COLOR`, which flattens palette lookups to RGB — that
/// would paint ghostty's idea of colour 2 instead of the host terminal's.
fn content_tag_bg(raw: ffi::GhosttyCell) -> Option<Color> {
    let mut tag: ffi::GhosttyCellContentTag::Type = 0;
    // SAFETY: a `GhosttyCell` is a value, not a handle, and `CONTENT_TAG`
    // writes a `GhosttyCellContentTag`.
    if unsafe {
        ffi::ghostty_cell_get(
            raw,
            CellData::GHOSTTY_CELL_DATA_CONTENT_TAG,
            (&raw mut tag).cast(),
        )
    } != spyc_vt_sys::SUCCESS
    {
        return None;
    }
    match tag {
        ffi::GhosttyCellContentTag::GHOSTTY_CELL_CONTENT_BG_COLOR_PALETTE => {
            let mut idx: ffi::GhosttyColorPaletteIndex = 0;
            // SAFETY: `COLOR_PALETTE` writes a `GhosttyColorPaletteIndex`.
            (unsafe {
                ffi::ghostty_cell_get(
                    raw,
                    CellData::GHOSTTY_CELL_DATA_COLOR_PALETTE,
                    (&raw mut idx).cast(),
                )
            } == spyc_vt_sys::SUCCESS)
                .then_some(Color::Idx(idx))
        }
        ffi::GhosttyCellContentTag::GHOSTTY_CELL_CONTENT_BG_COLOR_RGB => {
            let mut rgb = ffi::GhosttyColorRgb { r: 0, g: 0, b: 0 };
            // SAFETY: `COLOR_RGB` writes a `GhosttyColorRgb`.
            (unsafe {
                ffi::ghostty_cell_get(
                    raw,
                    CellData::GHOSTTY_CELL_DATA_COLOR_RGB,
                    (&raw mut rgb).cast(),
                )
            } == spyc_vt_sys::SUCCESS)
                .then_some(Color::Rgb(rgb.r, rgb.g, rgb.b))
        }
        _ => None,
    }
}

fn wide_from_raw(raw: ffi::GhosttyCell) -> Wide {
    let mut w: ffi::GhosttyCellWide::Type = 0;
    // SAFETY: `WIDE` writes a `GhosttyCellWide`.
    if unsafe { ffi::ghostty_cell_get(raw, CellData::GHOSTTY_CELL_DATA_WIDE, (&raw mut w).cast()) }
        != spyc_vt_sys::SUCCESS
    {
        return Wide::Narrow;
    }
    match w {
        ffi::GhosttyCellWide::GHOSTTY_CELL_WIDE_WIDE => Wide::Head,
        ffi::GhosttyCellWide::GHOSTTY_CELL_WIDE_SPACER_TAIL => Wide::Tail,
        _ => Wide::Narrow,
    }
}

impl GhosttyScreen {
    /// `tag` must be one whose output type is `uint16_t`.
    fn get_u16(&self, tag: Data::Type) -> Option<u16> {
        let mut v: u16 = 0;
        // SAFETY: `t` is live, and every caller passes a `uint16_t` tag.
        let ok = unsafe { ffi::ghostty_terminal_get(self.t, tag, (&raw mut v).cast()) };
        (ok == spyc_vt_sys::SUCCESS).then_some(v)
    }

    /// `tag` must be one whose output type is `size_t`.
    fn get_usize(&self, tag: Data::Type) -> Option<usize> {
        let mut v: usize = 0;
        // SAFETY: `t` is live, and every caller passes a `size_t` tag.
        let ok = unsafe { ffi::ghostty_terminal_get(self.t, tag, (&raw mut v).cast()) };
        (ok == spyc_vt_sys::SUCCESS).then_some(v)
    }

    /// `tag` must be one whose output type is `bool`.
    fn get_bool(&self, tag: Data::Type) -> Option<bool> {
        let mut v = false;
        // SAFETY: `t` is live, and every caller passes a `bool` tag.
        let ok = unsafe { ffi::ghostty_terminal_get(self.t, tag, (&raw mut v).cast()) };
        (ok == spyc_vt_sys::SUCCESS).then_some(v)
    }

    /// One DEC private mode. `GhosttyMode` packs the number in bits 0-14 with
    /// an ANSI flag in bit 15, so a DEC private mode is its bare number.
    fn mode(&self, dec: u16) -> bool {
        let mut cfg = GhosttyTerminalModeConfig {
            mode: dec,
            value: false,
        };
        // SAFETY: `t` is live, and `MODE` reads and writes a
        // `GhosttyTerminalModeConfig` whose `mode` is set.
        let ok = unsafe {
            ffi::ghostty_terminal_get(
                self.t,
                Data::GHOSTTY_TERMINAL_DATA_MODE,
                (&raw mut cfg).cast(),
            )
        };
        ok == spyc_vt_sys::SUCCESS && cfg.value
    }

    /// History rows the library holds — the coordinate space, unclamped.
    fn history_rows_raw(&self) -> usize {
        self.get_usize(Data::GHOSTTY_TERMINAL_DATA_SCROLLBACK_ROWS)
            .unwrap_or(0)
    }

    /// History rows this screen will let a caller reach.
    fn history_rows(&self) -> usize {
        self.history_rows_raw().min(self.budget)
    }

    fn geometry(&self) -> (u16, u16) {
        (
            self.get_u16(Data::GHOSTTY_TERMINAL_DATA_ROWS)
                .unwrap_or(self.rows),
            self.get_u16(Data::GHOSTTY_TERMINAL_DATA_COLS)
                .unwrap_or(self.cols),
        )
    }

    fn invalidate(&self) {
        self.frame_valid.set(false);
    }

    /// Fill `frame` from the render state — the live viewport only.
    fn fill_from_render_state(&self, frame: &mut Frame) -> bool {
        let (rows, cols) = self.geometry();
        // SAFETY: the handles hold the facts on `GhosttyScreen`. `it` and `rc`
        // are read before `rs` is next updated, every out pointer is a local of
        // the type its tag names, and `gb` describes `scratch` exactly.
        unsafe {
            if ffi::ghostty_render_state_begin_update(self.rs, self.t) != spyc_vt_sys::SUCCESS {
                return false;
            }
            // Everything past here reads only render-state memory, which is
            // why the pane's lock need not be held for it.
            if ffi::ghostty_render_state_end_update(self.rs) != spyc_vt_sys::SUCCESS {
                return false;
            }
            let mut it = self.it;
            if ffi::ghostty_render_state_get(
                self.rs,
                RsData::GHOSTTY_RENDER_STATE_DATA_ROW_ITERATOR,
                (&raw mut it).cast(),
            ) != spyc_vt_sys::SUCCESS
            {
                return false;
            }
            frame.clear_for(rows, cols);
            let mut scratch = [0u8; 64];
            while ffi::ghostty_render_state_row_iterator_next(it) {
                let mut rc = self.rc;
                if ffi::ghostty_render_state_row_get(
                    it,
                    RsRowData::GHOSTTY_RENDER_STATE_ROW_DATA_CELLS,
                    (&raw mut rc).cast(),
                ) != spyc_vt_sys::SUCCESS
                {
                    return false;
                }
                let mut row_raw: ffi::GhosttyRow = 0;
                let mut wrapped = false;
                if ffi::ghostty_render_state_row_get(
                    it,
                    RsRowData::GHOSTTY_RENDER_STATE_ROW_DATA_RAW,
                    (&raw mut row_raw).cast(),
                ) == spyc_vt_sys::SUCCESS
                {
                    let _ = ffi::ghostty_row_get(
                        row_raw,
                        RowData::GHOSTTY_ROW_DATA_WRAP,
                        (&raw mut wrapped).cast(),
                    );
                }
                frame.wrapped.push(wrapped);

                let mut col = 0u16;
                while ffi::ghostty_render_state_row_cells_next(rc) {
                    let mut raw: ffi::GhosttyCell = 0;
                    let wide = if ffi::ghostty_render_state_row_cells_get(
                        rc,
                        CellsData::GHOSTTY_RENDER_STATE_ROW_CELLS_DATA_RAW,
                        (&raw mut raw).cast(),
                    ) == spyc_vt_sys::SUCCESS
                    {
                        wide_from_raw(raw)
                    } else {
                        Wide::Narrow
                    };

                    let start = u32::try_from(frame.text.len()).unwrap_or(u32::MAX);
                    // A spacer tail carries no glyph of its own.
                    if wide != Wide::Tail {
                        let mut gb = ffi::GhosttyBuffer {
                            ptr: scratch.as_mut_ptr(),
                            cap: scratch.len(),
                            len: 0,
                        };
                        if ffi::ghostty_render_state_row_cells_get(
                            rc,
                            CellsData::GHOSTTY_RENDER_STATE_ROW_CELLS_DATA_GRAPHEMES_UTF8,
                            (&raw mut gb).cast(),
                        ) == spyc_vt_sys::SUCCESS
                            && gb.len <= scratch.len()
                        {
                            frame
                                .text
                                .push_str(&String::from_utf8_lossy(&scratch[..gb.len]));
                        }
                    }
                    let end = u32::try_from(frame.text.len()).unwrap_or(u32::MAX);
                    frame.spans.push((start, end));

                    let mut styled = false;
                    let _ = ffi::ghostty_render_state_row_cells_get(
                        rc,
                        CellsData::GHOSTTY_RENDER_STATE_ROW_CELLS_DATA_HAS_STYLING,
                        (&raw mut styled).cast(),
                    );
                    let st = if styled {
                        let mut sty = default_style();
                        let _ = ffi::ghostty_render_state_row_cells_get(
                            rc,
                            CellsData::GHOSTTY_RENDER_STATE_ROW_CELLS_DATA_STYLE,
                            (&raw mut sty).cast(),
                        );
                        sty
                    } else {
                        default_style()
                    };
                    let mut cell = style_from(&st, wide);
                    if let Some(bg) = content_tag_bg(raw) {
                        cell.bg = bg;
                    }
                    frame.styles.push(cell);
                    col += 1;
                }
                // A short row still owes the grid its full width.
                while col < cols {
                    let n = u32::try_from(frame.text.len()).unwrap_or(u32::MAX);
                    frame.spans.push((n, n));
                    frame.styles.push(CellStyle::default());
                    col += 1;
                }
            }
        }
        frame.styles.len() == usize::from(rows) * usize::from(cols)
    }

    /// Fill `frame` by coordinate. Serves history reads, where the render
    /// state cannot help, and is the reference the render-state fill is
    /// pinned against.
    fn fill_from_grid_ref(&self, frame: &mut Frame) {
        let (rows, cols) = self.geometry();
        frame.clear_for(rows, cols);
        let base = self.history_rows_raw().saturating_sub(self.view);
        for r in 0..rows {
            let y = u32::try_from(base + usize::from(r)).unwrap_or(u32::MAX);
            frame.wrapped.push(self.row_wrapped_at(y));
            for c in 0..cols {
                let mut gr = empty_grid_ref();
                // SAFETY: `t` is live, and `gr` is a writable grid ref.
                let ok = unsafe {
                    ffi::ghostty_terminal_grid_ref(
                        self.t,
                        point(GhosttyPointTag::GHOSTTY_POINT_TAG_SCREEN, c, y),
                        &raw mut gr,
                    )
                } == spyc_vt_sys::SUCCESS;
                let start = u32::try_from(frame.text.len()).unwrap_or(u32::MAX);
                if !ok {
                    frame.spans.push((start, start));
                    frame.styles.push(CellStyle::default());
                    continue;
                }
                let mut raw: ffi::GhosttyCell = 0;
                // SAFETY: `gr` was filled above, and a grid ref stays valid
                // until the terminal changes, which `&self` rules out.
                let wide = if unsafe { ffi::ghostty_grid_ref_cell(&raw const gr, &raw mut raw) }
                    == spyc_vt_sys::SUCCESS
                {
                    wide_from_raw(raw)
                } else {
                    Wide::Narrow
                };
                if wide != Wide::Tail {
                    let mut buf = [0u32; 32];
                    let mut n: usize = 0;
                    // SAFETY: `gr` is valid as above, and `buf` holds
                    // `buf.len()` codepoints; on success `n` is at most that.
                    if unsafe {
                        ffi::ghostty_grid_ref_graphemes(
                            &raw const gr,
                            buf.as_mut_ptr(),
                            buf.len(),
                            &raw mut n,
                        )
                    } == spyc_vt_sys::SUCCESS
                    {
                        frame
                            .text
                            .extend(buf[..n].iter().filter_map(|c| char::from_u32(*c)));
                    }
                }
                let end = u32::try_from(frame.text.len()).unwrap_or(u32::MAX);
                frame.spans.push((start, end));
                let mut st = default_style();
                // SAFETY: `gr` is valid as above, and `st` is a writable `GhosttyStyle`.
                let _ = unsafe { ffi::ghostty_grid_ref_style(&raw const gr, &raw mut st) };
                let mut cell = style_from(&st, wide);
                if let Some(bg) = content_tag_bg(raw) {
                    cell.bg = bg;
                }
                frame.styles.push(cell);
            }
        }
    }

    fn row_wrapped_at(&self, y: u32) -> bool {
        let mut gr = empty_grid_ref();
        // SAFETY: `t` is live, and `gr` is a writable grid ref.
        if unsafe {
            ffi::ghostty_terminal_grid_ref(
                self.t,
                point(GhosttyPointTag::GHOSTTY_POINT_TAG_SCREEN, 0, y),
                &raw mut gr,
            )
        } != spyc_vt_sys::SUCCESS
        {
            return false;
        }
        let mut row: ffi::GhosttyRow = 0;
        // SAFETY: `gr` was just filled, and `&self` keeps the terminal unchanged.
        if unsafe { ffi::ghostty_grid_ref_row(&raw const gr, &raw mut row) } != spyc_vt_sys::SUCCESS
        {
            return false;
        }
        let mut w = false;
        // SAFETY: a `GhosttyRow` is a value, and `WRAP` writes a `bool`.
        let ok = unsafe {
            ffi::ghostty_row_get(row, RowData::GHOSTTY_ROW_DATA_WRAP, (&raw mut w).cast())
        };
        ok == spyc_vt_sys::SUCCESS && w
    }

    /// Materialize the frame if a `process` / resize / scroll invalidated it.
    fn ensure_frame(&self) {
        if self.frame_valid.get() || self.holding() {
            return;
        }
        let mut frame = self.frame.borrow_mut();
        // The render state presents the live viewport only, so a scrolled-back
        // view has to go the long way.
        if self.view != 0 || !self.fill_from_render_state(&mut frame) {
            self.fill_from_grid_ref(&mut frame);
        }
        frame.cursor = self.live_cursor_position();
        frame.cursor_hidden = self.live_hide_cursor();
        self.frame_live.set(self.view == 0);
        self.frame_valid.set(true);
    }

    /// The child is partway through a synchronized update: keep presenting the
    /// last frame, as a terminal pauses rendering until the update closes. A
    /// scrolled-back view is not held, since the user moved it.
    const fn holding(&self) -> bool {
        self.synchronized && self.view == 0 && self.frame_live.get()
    }

    fn live_cursor_position(&self) -> (u16, u16) {
        (
            self.get_u16(Data::GHOSTTY_TERMINAL_DATA_CURSOR_Y)
                .unwrap_or(0),
            self.get_u16(Data::GHOSTTY_TERMINAL_DATA_CURSOR_X)
                .unwrap_or(0),
        )
    }

    fn live_hide_cursor(&self) -> bool {
        !self
            .get_bool(Data::GHOSTTY_TERMINAL_DATA_CURSOR_VISIBLE)
            .unwrap_or(true)
    }

    fn with_frame<R>(&self, f: impl FnOnce(&Frame) -> R) -> R {
        #[cfg(test)]
        self.frame_reads.set(self.frame_reads.get() + 1);
        self.ensure_frame();
        f(&self.frame.borrow())
    }
}

impl TerminalScreen for GhosttyScreen {
    fn size(&self) -> (u16, u16) {
        self.geometry()
    }

    fn cursor_position(&self) -> (u16, u16) {
        if self.holding() {
            return self.frame.borrow().cursor;
        }
        self.live_cursor_position()
    }

    fn hide_cursor(&self) -> bool {
        if self.holding() {
            return self.frame.borrow().cursor_hidden;
        }
        self.live_hide_cursor()
    }

    fn alternate_screen(&self) -> bool {
        let mut active: ScreenKind::Type = 0;
        // SAFETY: `t` is live, and `ACTIVE_SCREEN` writes a `GhosttyTerminalScreen`.
        let ok = unsafe {
            ffi::ghostty_terminal_get(
                self.t,
                Data::GHOSTTY_TERMINAL_DATA_ACTIVE_SCREEN,
                (&raw mut active).cast(),
            )
        };
        ok == spyc_vt_sys::SUCCESS && active == ScreenKind::GHOSTTY_TERMINAL_SCREEN_ALTERNATE
    }

    fn bracketed_paste(&self) -> bool {
        self.mode(2004)
    }

    fn application_cursor(&self) -> bool {
        self.mode(1)
    }

    fn mouse_protocol(&self) -> (MouseMode, MouseEncoding) {
        let mode = if self.mode(1003) {
            MouseMode::AnyMotion
        } else if self.mode(1002) {
            MouseMode::ButtonMotion
        } else if self.mode(1000) {
            MouseMode::PressRelease
        } else if self.mode(9) {
            MouseMode::Press
        } else {
            MouseMode::None
        };
        let enc = if self.mode(1006) {
            MouseEncoding::Sgr
        } else if self.mode(1005) {
            MouseEncoding::Utf8
        } else {
            MouseEncoding::Default
        };
        (mode, enc)
    }

    fn cell_style(&self, row: u16, col: u16) -> Option<CellStyle> {
        self.with_frame(|f| f.idx(row, col).and_then(|i| f.styles.get(i).copied()))
    }

    fn cell_text(&self, row: u16, col: u16, out: &mut String) -> bool {
        self.with_frame(|f| {
            let Some(i) = f.idx(row, col) else {
                return false;
            };
            let Some(&(s, e)) = f.spans.get(i) else {
                return false;
            };
            out.push_str(&f.text[s as usize..e as usize]);
            true
        })
    }

    fn contents(&self) -> String {
        self.with_frame(|f| {
            (0..f.rows)
                .map(|r| row_string(f, r))
                .collect::<Vec<_>>()
                .join("\n")
        })
    }

    fn contents_between(&self, sr: u16, sc: u16, er: u16, ec: u16) -> String {
        self.with_frame(|f| {
            let mut out = String::new();
            for r in sr..=er.min(f.rows.saturating_sub(1)) {
                let first = if r == sr { sc } else { 0 };
                let last = if r == er { ec } else { f.cols };
                for c in first..last.min(f.cols) {
                    let Some(i) = f.idx(r, c) else { break };
                    let (s, e) = f.spans[i];
                    if s == e {
                        if f.styles[i].wide != Wide::Tail {
                            out.push(' ');
                        }
                    } else {
                        out.push_str(&f.text[s as usize..e as usize]);
                    }
                }
                // A soft wrap continues the line; only a hard end breaks it.
                if r != er && !f.wrapped.get(usize::from(r)).copied().unwrap_or(false) {
                    out.push('\n');
                }
            }
            out
        })
    }

    fn row_wrapped(&self, row: u16) -> bool {
        self.with_frame(|f| f.wrapped.get(usize::from(row)).copied().unwrap_or(false))
    }

    fn scrollback(&self) -> usize {
        self.view
    }

    fn set_scrollback(&mut self, rows: usize) {
        let clamped = rows.min(self.history_rows());
        if clamped != self.view {
            self.view = clamped;
            self.invalidate();
        }
    }
}

fn row_string(frame: &Frame, row: u16) -> String {
    let mut out = String::with_capacity(usize::from(frame.cols));
    for col in 0..frame.cols {
        let Some(i) = frame.idx(row, col) else { break };
        let (start, end) = frame.spans[i];
        if start == end {
            if frame.styles[i].wide != Wide::Tail {
                out.push(' ');
            }
        } else {
            out.push_str(&frame.text[start as usize..end as usize]);
        }
    }
    out.trim_end().to_string()
}

/// spyc's settings on a terminal, new or restored from a snapshot: grapheme
/// clustering, the scrollback limits for `scrollback_rows`, and replies into
/// `replies`.
fn configure(t: ffi::GhosttyTerminal, scrollback_rows: usize, replies: *mut replies::Sink) {
    // Grapheme clustering (DEC mode 2027), which libghostty leaves off by
    // default. spyc's host-facing half already models it enabled —
    // `ui::display_width` and ratatui both measure a cluster as one unit —
    // so an engine laying `\u{1f1e8}\u{1f1e6}` across four columns
    // disagrees with every other component and with the producers filling
    // the pane. `OPT_MODE_DEFAULT` rather than `OPT_MODE`: it sets the
    // current value AND the one RIS restores, so a child running `reset`
    // doesn't silently drop back to per-codepoint layout.
    let cluster = GhosttyTerminalModeConfig {
        mode: MODE_GRAPHEME_CLUSTER,
        value: true,
    };
    // SAFETY: `t` is live, and `MODE_DEFAULT` reads a
    // `GhosttyTerminalModeConfig` during the call.
    unsafe {
        ffi::ghostty_terminal_set(
            t,
            Opt::GHOSTTY_TERMINAL_OPT_MODE_DEFAULT,
            (&raw const cluster).cast(),
        );
    }
    // Both limits, always: rows are the UX contract, bytes the safety
    // valve, and leaving either at its default truncates history.
    let limits = scrollback::limits_for_row_budget(scrollback_rows.max(1));
    let (bytes, lines) = (limits.max_bytes, limits.max_lines);
    // SAFETY: `t` is live, and both limits read a `size_t` during the call.
    unsafe {
        ffi::ghostty_terminal_set(
            t,
            Opt::GHOSTTY_TERMINAL_OPT_SCROLLBACK_MAX_BYTES,
            (&raw const bytes).cast(),
        );
        ffi::ghostty_terminal_set(
            t,
            Opt::GHOSTTY_TERMINAL_OPT_SCROLLBACK_MAX_LINES,
            (&raw const lines).cast(),
        );
    }
    replies::install(t, replies);
}

impl Engine for GhosttyEngine {
    type Screen = GhosttyScreen;

    fn new(rows: u16, cols: u16, scrollback_rows: usize) -> Self {
        let mut t: ffi::GhosttyTerminal = std::ptr::null_mut();
        assert_eq!(
            // SAFETY: a null allocator selects the default one, and `t` is a
            // writable handle slot.
            unsafe { ffi::ghostty_terminal_new(std::ptr::null(), &raw mut t, cols, rows) },
            spyc_vt_sys::SUCCESS,
            "ghostty_terminal_new"
        );
        let replies = Box::into_raw(Box::default());
        configure(t, scrollback_rows, replies);
        let mut rs: ffi::GhosttyRenderState = std::ptr::null_mut();
        let mut it: ffi::GhosttyRenderStateRowIterator = std::ptr::null_mut();
        let mut rc: ffi::GhosttyRenderStateRowCells = std::ptr::null_mut();
        // SAFETY: null allocators select the default one, and each slot is a
        // writable handle that stays null if its constructor fails.
        unsafe {
            let _ = ffi::ghostty_render_state_new(std::ptr::null(), &raw mut rs);
            let _ = ffi::ghostty_render_state_row_iterator_new(std::ptr::null(), &raw mut it);
            let _ = ffi::ghostty_render_state_row_cells_new(std::ptr::null(), &raw mut rc);
        }
        Self {
            inner: GhosttyScreen {
                t,
                rs,
                it,
                rc,
                rows,
                cols,
                view: 0,
                budget: scrollback_rows,
                frame: RefCell::new(Frame::default()),
                frame_valid: Cell::new(false),
                frame_live: Cell::new(false),
                synchronized: false,
                replies,
                #[cfg(test)]
                frame_reads: Cell::new(0),
            },
            modes: SharedModes::default(),
        }
    }

    fn process(&mut self, bytes: &[u8]) {
        // SAFETY: `t` is live and `bytes` is readable for its length. The reply
        // callback runs inside this call, and `&mut self` excludes `take_replies`.
        unsafe { ffi::ghostty_terminal_vt_write(self.inner.t, bytes.as_ptr(), bytes.len()) };
        self.inner.synchronized = self.inner.mode(MODE_SYNCHRONIZED_OUTPUT);
        self.inner.invalidate();
        self.publish_modes();
    }

    fn synchronized_update(&self) -> bool {
        self.inner.synchronized
    }

    fn end_synchronized_update(&mut self) {
        let off = GhosttyTerminalModeConfig {
            mode: MODE_SYNCHRONIZED_OUTPUT,
            value: false,
        };
        // SAFETY: `t` is live, and `MODE` reads a `GhosttyTerminalModeConfig`
        // during the call.
        unsafe {
            ffi::ghostty_terminal_set(
                self.inner.t,
                Opt::GHOSTTY_TERMINAL_OPT_MODE,
                (&raw const off).cast(),
            );
        }
        self.inner.synchronized = false;
        self.inner.invalidate();
    }

    fn kitty_keyboard_flags(&self) -> u8 {
        keys::flags(self.inner.t)
    }

    fn encode_kitty_key(&self, key: crossterm::event::KeyEvent) -> Option<Vec<u8>> {
        keys::key(key).map(|k| keys::encode(self.inner.t, &k))
    }

    fn end_kitty_keyboard(&mut self) {
        // The program's own pop, as many times as the stack can hold.
        self.process(b"\x1b[<255u");
    }

    fn take_replies(&mut self) -> Vec<u8> {
        // SAFETY: the sink lives as long as the engine, and the terminal writes
        // to it only inside `process`, which `&mut self` excludes.
        unsafe { (*self.inner.replies).take() }
    }

    fn take_program_events(&mut self) -> Vec<crate::pane::engine::ProgramEvent> {
        // SAFETY: as in `take_replies`.
        let events = unsafe { (*self.inner.replies).take_events() };
        self.publish_modes();
        events
    }

    fn modes(&self) -> &SharedModes {
        &self.modes
    }

    fn publish_in(&mut self, modes: SharedModes) {
        self.modes = modes;
        self.publish_modes();
    }

    fn screen(&self) -> &Self::Screen {
        &self.inner
    }

    fn screen_mut(&mut self) -> &mut Self::Screen {
        &mut self.inner
    }
}

impl GhosttyEngine {
    /// Publish the modes: the last step of whatever may have changed one.
    fn publish_modes(&self) {
        let s = &self.inner;
        // SAFETY: as in `take_replies`.
        let program_events = unsafe { (*s.replies).has_events() };
        self.modes.publish(Modes {
            kitty_flags: keys::flags(s.t),
            application_cursor: s.application_cursor(),
            bracketed_paste: s.bracketed_paste(),
            alternate_screen: s.alternate_screen(),
            mouse: s.mouse_protocol(),
            program_events,
        });
    }
}

impl GhosttyScreen {
    /// Resize to `rows` x `cols`, viewing the live screen again.
    pub fn set_size(&mut self, rows: u16, cols: u16) {
        // SAFETY: `t` is live.
        let _ = unsafe { ffi::ghostty_terminal_resize(self.t, cols, rows, 8, 16) };
        self.rows = rows;
        self.cols = cols;
        self.view = 0;
        // ghostty ends an open update on resize, and the old frame is the
        // wrong shape to hold through the next one.
        self.synchronized = self.mode(MODE_SYNCHRONIZED_OUTPUT);
        self.frame_live.set(false);
        self.invalidate();
    }
}

#[cfg(test)]
mod tests;
