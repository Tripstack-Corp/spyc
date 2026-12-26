//! Scrollback adapter: a terminal screen → `Vec<Line<'static>>`.
//!
//! Bridges the pane's terminal emulator (cell grid + bounded
//! scrollback) into the pager's data model (styled lines), so the
//! v1.5 `^a-v` rewrite can use the in-app pager — search, jump,
//! visual-mode range yank, line numbers — over pane history
//! instead of the terminal's flat scroll mode.
//!
//! The adapter is consumed by `App::open_pane_scroll_pager`
//! (src/app/pane_scroll.rs) for the `^a-v` scroll-mode pager.
//!
//! ## Algorithm
//!
//! The seam exposes only the *visible* window per cell; history is
//! not iterable. To capture the whole thing we walk the visible
//! window backwards through scrollback by moving the view offset
//! (clamped by `set_scrollback`), reading one page at a time. The
//! original offset is restored before the function returns, so
//! callers can keep using the screen state they had before
//! invoking the adapter.
//!
//! That is why the readers below take `&mut`. It is the incumbent's
//! constraint, not an inherent one: an engine that addresses
//! history by coordinate would let this collapse to a plain walk.
//!
//! Pages are sized to `rows_len` and chosen so each is a clean
//! contiguous slice with no overlap — the partial last scrollback
//! page (when `scrollback_len % rows_len != 0`) reads only its
//! valid prefix; the final live-screen page (offset = 0) emits
//! all `rows_len` rows. Net output is in chronological order:
//! oldest scrollback first, current live screen last.

use ratatui::{
    style::{Color, Modifier, Style},
    text::{Line, Span},
};

use crate::pane::cell_style;
use crate::pane::engine::{TerminalScreen, Wide};

/// Snapshot the engine's whole buffer (scrollback + live screen) as
/// styled lines, in chronological order (oldest first). The live-
/// screen portion is preserved verbatim — including blank rows
/// below the cursor — so the snapshot mirrors the on-screen
/// geometry the user just had in front of them. Trailing-
/// whitespace runs within a single row are dropped because a grid
/// pads short rows with spaces out to the full column width and
/// that's a fixed-grid artifact, not user content.
///
/// `&mut` is required because the implementation walks the
/// scrollback by moving the view offset; the original offset is
/// restored before returning. Callers can keep their own scroll
/// state across the call.
pub fn lines_from_scrollback<S: TerminalScreen>(screen: &mut S) -> Vec<Line<'static>> {
    tail_lines_from_scrollback(screen, usize::MAX)
}

/// The newest `max` lines of [`lines_from_scrollback`], reading only the
/// scrollback pages that hold them: `gf` and `J` want the last couple of
/// hundred rows of a 10,000-row history, not all of it rendered and dropped.
pub fn tail_lines_from_scrollback<S: TerminalScreen>(
    screen: &mut S,
    max: usize,
) -> Vec<Line<'static>> {
    let saved_offset = screen.scrollback();
    let (rows_u16, cols_u16) = screen.size();
    let rows_len = rows_u16 as usize;
    let cols_len = cols_u16;

    // A zero-row screen has nothing to render — and the paging loop
    // below would spin forever (`chunk = remaining.min(0)` never
    // decrements `remaining`). Reachable on a very short terminal.
    if rows_len == 0 {
        return Vec::new();
    }

    // `set_scrollback` clamps to actual scrollback length; ask for
    // the max and read the resulting offset to discover the cap.
    screen.set_scrollback(usize::MAX);
    let scrollback_len = screen.scrollback();

    let history = max.saturating_sub(rows_len).min(scrollback_len);
    let mut out = Vec::with_capacity(history + rows_len);

    // Walk the newest `history` rows of scrollback in `rows_len`-sized
    // pages from oldest to newest. Each iteration reads exactly `chunk`
    // rows of pure scrollback content, where `chunk` is `rows_len` for
    // full pages and the remainder on the partial last page.
    let mut remaining = history;
    while remaining > 0 {
        let chunk = remaining.min(rows_len);
        screen.set_scrollback(remaining);
        for row in 0..chunk {
            out.push(line_from_visible_row(screen, row as u16, cols_len));
        }
        remaining -= chunk;
    }

    // Live screen (offset = 0): the current rows_len rows.
    screen.set_scrollback(0);
    for row in 0..rows_len {
        out.push(line_from_visible_row(screen, row as u16, cols_len));
    }

    screen.set_scrollback(saved_offset);

    // Deliberately do NOT trim trailing blank lines. The live
    // screen often has the cursor mid-grid with empty rows below
    // (a shell prompt sitting at row 5 of 24, blank rows 6..23).
    // Trimming those would chop the snapshot's bottom up to the
    // cursor row and the pager's "scroll to bottom on entry"
    // would then anchor at the cursor row — visually shifting
    // content up vs. what was just on screen. Reported as "the
    // positioning of text jumps when entering ^a-v". Mirroring
    // the screen geometry verbatim makes ^a-v feel like a frozen
    // copy of the live pty.
    if out.len() > max {
        out.drain(..out.len() - max);
    }
    out
}

/// The newest `n` lines with none blank after them: a screen's empty rows below
/// its last text aren't lines of output.
pub fn last_lines_with_text<S: TerminalScreen>(screen: &mut S, n: usize) -> Vec<Line<'static>> {
    let rows = usize::from(screen.size().0);
    let mut lines = tail_lines_from_scrollback(screen, n.saturating_add(rows));
    let blank = |line: &Line| line.spans.iter().all(|s| s.content.trim().is_empty());
    while lines.last().is_some_and(blank) {
        lines.pop();
    }
    lines.drain(..lines.len().saturating_sub(n));
    lines
}

/// The text of `lines`, without their styles.
pub fn plain_text(lines: Vec<Line<'static>>) -> Vec<String> {
    lines
        .into_iter()
        .map(|l| l.spans.iter().map(|sp| sp.content.as_ref()).collect())
        .collect()
}

/// Number of rows in the engine's scrollback buffer (history above the
/// live screen), independent of the current view offset. Zero means
/// the pane has no captured history — either a fresh process that
/// hasn't scrolled, or (the case this exists for) an app like codex
/// that confines its history to a DECSTBM scroll region so lines
/// never scroll off the top into the main buffer.
///
/// `&mut` because the probe moves the view offset; the original
/// offset is restored before returning.
pub fn scrollback_len<S: TerminalScreen>(screen: &mut S) -> usize {
    let saved_offset = screen.scrollback();
    // `set_scrollback` clamps to the real length; ask for the max
    // and read back the clamped offset to discover it.
    screen.set_scrollback(usize::MAX);
    let len = screen.scrollback();
    screen.set_scrollback(saved_offset);
    len
}

/// Build a single styled `Line` from row `row` of the screen's
/// current visible window. Adjacent cells with identical styles
/// are merged into one span; trailing whitespace at the row's
/// right edge is dropped (preserving leading / interior spaces).
fn line_from_visible_row<S: TerminalScreen>(screen: &S, row: u16, cols: u16) -> Line<'static> {
    let mut spans: Vec<Span<'static>> = Vec::new();
    let mut current_text = String::new();
    let mut current_style: Option<Style> = None;

    // Scratch for one cell's text, reused across the row.
    let mut cell_buf = String::new();
    for col in 0..cols {
        let Some(cs) = screen.cell_style(row, col) else {
            break;
        };
        // A wide glyph's continuation cell carries no text of its own. Skip it
        // so the head carries the full glyph and we don't emit a stray empty
        // span, which would split a run of identical style in two.
        if cs.wide == Wide::Tail {
            continue;
        }
        let style = cell_style(cs);
        cell_buf.clear();
        screen.cell_text(row, col, &mut cell_buf);
        let ch: &str = if cell_buf.is_empty() { " " } else { &cell_buf };

        if Some(style) != current_style {
            if !current_text.is_empty() {
                spans.push(Span::styled(
                    std::mem::take(&mut current_text),
                    current_style.unwrap_or_default(),
                ));
            }
            current_style = Some(style);
        }
        current_text.push_str(ch);
    }
    if !current_text.is_empty() {
        spans.push(Span::styled(
            current_text,
            current_style.unwrap_or_default(),
        ));
    }
    trim_trailing_whitespace_run(&mut spans);
    Line::from(spans)
}

/// Drop trailing space-only spans from the right edge of a line,
/// and trim trailing spaces from the last non-blank span. Leaves
/// interior whitespace alone — only the right-edge run goes.
///
/// This is what makes the result read like a vi buffer: a grid
/// pads short rows with spaces out to the right edge, and we
/// don't want every line to be exactly `cols` characters wide
/// in the pager.
///
/// Crucially, only *visually blank* spaces are trimmed. A run of
/// spaces carrying a background colour or reverse/underline video is
/// a TUI colour bar (status lines, progress bars, selection
/// highlights) — visible content, not grid padding. Trimming those
/// would chop the bar's right edge in the `^a-v` pager, so a styled
/// space run is preserved verbatim.
fn trim_trailing_whitespace_run(spans: &mut Vec<Span<'static>>) {
    while spans
        .last()
        .is_some_and(|s| s.content.chars().all(|c| c == ' ') && is_blank_padding(&s.style))
    {
        spans.pop();
    }
    if let Some(last) = spans.last_mut()
        && is_blank_padding(&last.style)
    {
        let trimmed = last.content.trim_end_matches(' ').to_string();
        if trimmed.len() != last.content.len() {
            last.content = trimmed.into();
        }
    }
}

/// True when a run of space characters in this style is grid padding
/// rather than visible content. A space has no ink, so only the
/// background colour and the reverse/underline attributes can make it
/// visible: `cell_style` always sets `bg` to [`Color::Reset`] for a
/// default cell, so blank padding is `bg` ∈ {`Reset`} with no
/// reverse/underline. Foreground colour and bold/italic are invisible
/// on a space and don't count.
fn is_blank_padding(style: &Style) -> bool {
    let bg_blank = matches!(style.bg, None | Some(Color::Reset));
    let visible_mods = Modifier::REVERSED | Modifier::UNDERLINED;
    bg_blank && !style.add_modifier.intersects(visible_mods)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[allow(unused_imports)]
    use crate::pane::PaneEngine;
    #[allow(unused_imports)]
    use crate::pane::engine::{Engine as EngineT, TerminalScreen as _};

    fn parser_with(rows: u16, cols: u16, scrollback: usize, bytes: &[u8]) -> PaneEngine {
        let mut p = <PaneEngine as EngineT>::new(rows, cols, scrollback);
        p.process(bytes);
        p
    }

    fn plain_lines(lines: &[Line<'static>]) -> Vec<String> {
        lines
            .iter()
            .map(|l| l.spans.iter().map(|s| s.content.as_ref()).collect())
            .collect()
    }

    #[test]
    fn empty_buffer_yields_blank_live_rows() {
        // 4-row screen, no input → 4 blank live rows. We
        // deliberately preserve them so the pager mirrors the
        // on-screen geometry: an empty live screen renders as
        // empty rows in the pager, not as nothing.
        let mut p = parser_with(4, 20, 100, b"");
        let lines = lines_from_scrollback(p.screen_mut());
        let plain = plain_lines(&lines);
        assert_eq!(plain, vec!["", "", "", ""]);
    }

    #[test]
    fn live_screen_lines_appear_in_order_with_blank_tail() {
        // 4-row screen with 3 lines of content; cursor lands on
        // row 3 (blank). The blank row is preserved so the
        // snapshot reflects what the user just saw.
        let mut p = parser_with(4, 20, 100, b"alpha\r\nbeta\r\ngamma\r\n");
        let lines = lines_from_scrollback(p.screen_mut());
        let plain = plain_lines(&lines);
        assert_eq!(plain, vec!["alpha", "beta", "gamma", ""]);
    }

    #[test]
    fn scrollback_len_zero_when_no_history() {
        // 4-row screen, 3 lines — nothing spilled to scrollback.
        let mut p = parser_with(4, 20, 100, b"alpha\r\nbeta\r\ngamma\r\n");
        assert_eq!(scrollback_len(p.screen_mut()), 0);
    }

    #[test]
    fn single_row_screen_paginates_without_hanging() {
        // Minimum non-degenerate height: a 1-row screen with several
        // lines spills history to scrollback. The paging loop must
        // terminate (chunk == 1 each pass) rather than spin — the
        // regression guarded against in the 0-row early-return.
        let mut p = parser_with(1, 20, 100, b"a\r\nb\r\nc\r\nd\r\n");
        let plain = plain_lines(&lines_from_scrollback(p.screen_mut()));
        assert!(plain.iter().any(|l| l == "a"), "oldest line preserved");
        assert!(plain.iter().any(|l| l == "d"), "newest line preserved");
    }

    #[test]
    fn scrollback_len_counts_spilled_rows() {
        // 2-row screen, 6 lines pushed → 4 spill into scrollback,
        // 2 stay live. (The trailing CRLF's blank live row doesn't
        // add to scrollback.)
        let mut p = parser_with(
            2,
            20,
            100,
            b"one\r\ntwo\r\nthree\r\nfour\r\nfive\r\nsix\r\n",
        );
        assert_eq!(scrollback_len(p.screen_mut()), 5);
    }

    #[test]
    fn scrollback_len_restores_offset() {
        let mut p = parser_with(2, 20, 100, b"a\r\nb\r\nc\r\nd\r\ne\r\nf\r\n");
        p.screen_mut().set_scrollback(2);
        let _ = scrollback_len(p.screen_mut());
        assert_eq!(p.screen().scrollback(), 2);
    }

    #[test]
    fn scrollback_lines_appear_before_live_lines() {
        // 2-row screen with 100-line scrollback. Push 6 lines so
        // 4 spill into scrollback and 2 remain live. The trailing
        // CRLF leaves the cursor on a blank live row, which we
        // preserve verbatim — that's the on-screen geometry.
        let mut p = parser_with(
            2,
            20,
            100,
            b"one\r\ntwo\r\nthree\r\nfour\r\nfive\r\nsix\r\n",
        );
        let lines = lines_from_scrollback(p.screen_mut());
        let plain = plain_lines(&lines);
        assert_eq!(
            plain,
            vec!["one", "two", "three", "four", "five", "six", ""]
        );
    }

    #[test]
    fn trailing_padding_trimmed_within_line() {
        // Cell-grid emulator pads to cols=20. We emit "hi" (2
        // chars), not "hi" + 18 spaces. The trailing CRLF leaves
        // the second row blank, which we preserve.
        let mut p = parser_with(2, 20, 0, b"hi\r\n");
        let lines = lines_from_scrollback(p.screen_mut());
        let plain = plain_lines(&lines);
        assert_eq!(plain, vec!["hi", ""]);
    }

    #[test]
    fn scrollback_offset_is_restored_after_call() {
        // Caller has scroll_offset = 3; adapter must put it back.
        let mut p = parser_with(2, 20, 100, b"a\r\nb\r\nc\r\nd\r\ne\r\nf\r\n");
        p.screen_mut().set_scrollback(3);
        assert_eq!(p.screen().scrollback(), 3);
        let _ = lines_from_scrollback(p.screen_mut());
        assert_eq!(
            p.screen().scrollback(),
            3,
            "adapter must restore caller's scrollback offset",
        );
    }

    #[test]
    fn paged_walk_is_chunked_correctly() {
        // 3-row screen, lots of content. Tests that the page-walk
        // doesn't double-read or skip rows when scrollback_len is
        // not a multiple of rows_len. Trailing CRLF leaves a blank
        // live row at the end, preserved verbatim.
        let payload: String = (1..=20).fold(String::new(), |mut acc, i| {
            use std::fmt::Write as _;
            let _ = write!(acc, "line{i:02}\r\n");
            acc
        });
        let mut p = parser_with(3, 20, 100, payload.as_bytes());
        let lines = lines_from_scrollback(p.screen_mut());
        let plain = plain_lines(&lines);
        let mut expected: Vec<String> = (1..=20).map(|i| format!("line{i:02}")).collect();
        expected.push(String::new());
        assert_eq!(plain, expected);
    }

    /// Every tail length, including ones that end mid-page and ones shorter
    /// than the live screen, is exactly the end of the full walk.
    #[test]
    fn tail_walk_is_the_end_of_the_full_walk() {
        let payload: String = (1..=20).fold(String::new(), |mut acc, i| {
            use std::fmt::Write as _;
            let _ = write!(acc, "line{i:02}\r\n");
            acc
        });
        let mut p = parser_with(3, 20, 100, payload.as_bytes());
        p.screen_mut().set_scrollback(4);
        let full = plain_lines(&lines_from_scrollback(p.screen_mut()));
        for max in 0..=full.len() + 2 {
            let tail = plain_lines(&tail_lines_from_scrollback(p.screen_mut(), max));
            assert_eq!(tail, full[full.len().saturating_sub(max)..], "max = {max}");
            assert_eq!(p.screen().scrollback(), 4, "offset restored, max = {max}");
        }
    }

    /// Blank rows below the last text aren't lines, one between two lines is,
    /// and the reader's place in the scrollback is kept.
    #[test]
    fn the_last_lines_end_at_the_last_text() {
        let mut p = parser_with(6, 20, 100, b"a\r\nb\r\n\r\nc\r\n   \r\n");
        for (n, want) in [
            (0, vec![]),
            (1, vec!["c"]),
            (3, vec!["b", "", "c"]),
            (usize::MAX, vec!["a", "b", "", "c"]),
        ] {
            let got = plain_text(last_lines_with_text(p.screen_mut(), n));
            assert_eq!(got, want, "n = {n}");
        }
        let mut p = parser_with(2, 20, 100, b"a\r\nb\r\nc\r\nd\r\n");
        p.screen_mut().set_scrollback(2);
        let got = plain_text(last_lines_with_text(p.screen_mut(), 3));
        assert_eq!(got, ["b", "c", "d"], "from where the pane is scrolled to");
        assert_eq!(p.screen().scrollback(), 2, "offset restored");
        let mut p = parser_with(3, 9, 9, b"");
        assert_eq!(plain_text(last_lines_with_text(p.screen_mut(), 5)), [""; 0]);
    }

    #[test]
    fn styled_text_preserves_colors() {
        // Red "hi" — verify the result has a red span. No trailing
        // CRLF here so the cursor stays on the content row and the
        // first emitted line is the styled one (the second row is
        // a blank live row, still preserved).
        use ratatui::style::Color;
        let mut p = parser_with(2, 20, 100, b"\x1b[31mhi\x1b[0m");
        let lines = lines_from_scrollback(p.screen_mut());
        assert!(!lines.is_empty(), "expected at least one line");
        let red_span = lines[0]
            .spans
            .iter()
            .find(|s| s.style.fg == Some(Color::Indexed(1)))
            .expect("expected a red span in styled line");
        assert_eq!(red_span.content.as_ref(), "hi");
    }

    #[test]
    fn adjacent_same_style_cells_merge_into_one_span() {
        // No styling means every cell shares Style::default(); they
        // should land in a single span, not 5 single-char spans.
        // Drop the trailing CRLF so the cursor stays on the content
        // row — keeps the test focused on the merge behaviour.
        let mut p = parser_with(2, 20, 100, b"hello");
        let lines = lines_from_scrollback(p.screen_mut());
        assert_ne!(lines, [] as [ratatui::prelude::Line<'_>; 0]);
        assert_eq!(
            lines[0].spans.len(),
            1,
            "expected one merged span; got {} ({:?})",
            lines[0].spans.len(),
            lines[0].spans,
        );
    }

    #[test]
    fn scrollback_smaller_than_one_page_works() {
        // 5-row screen; only 2 lines of input → no scrollback
        // overflow. The page-walk's `while remaining > 0` should
        // skip cleanly and we still get the live rows. Trailing
        // CRLF leaves the next 3 live rows blank, preserved
        // verbatim.
        let mut p = parser_with(5, 20, 100, b"a\r\nb\r\n");
        let lines = lines_from_scrollback(p.screen_mut());
        let plain = plain_lines(&lines);
        assert_eq!(plain, vec!["a", "b", "", "", ""]);
    }

    #[test]
    fn scrollback_capacity_zero_emits_only_live() {
        // 0-row scrollback: lines that scroll off are lost; only
        // the live rows survive. No trailing CRLF after `d` so
        // the cursor ends on row 1 with `d`, not on a fresh blank
        // row that would have scrolled `c` off.
        let mut p = parser_with(2, 20, 0, b"a\r\nb\r\nc\r\nd");
        let lines = lines_from_scrollback(p.screen_mut());
        let plain = plain_lines(&lines);
        assert_eq!(plain, vec!["c", "d"]);
    }

    #[test]
    fn styled_background_space_run_survives_trim() {
        // A TUI colour bar: spaces carrying a background colour out to
        // the right edge (status lines, progress bars). These are
        // visible content, not grid padding — the trim must keep them
        // or the bar's right edge gets chopped in the ^a-v pager.
        // Blue background (`\x1b[44m`) across a full 8-col row.
        let mut p = parser_with(1, 8, 0, b"\x1b[44m        ");
        let lines = lines_from_scrollback(p.screen_mut());
        assert_eq!(lines.len(), 1);
        let total: String = lines[0].spans.iter().map(|s| s.content.as_ref()).collect();
        assert_eq!(
            total, "        ",
            "blue background bar truncated by trim: {:?}",
            lines[0].spans
        );
        assert!(
            lines[0]
                .spans
                .iter()
                .any(|s| matches!(s.style.bg, Some(c) if c != Color::Reset)),
            "expected a styled-background span to survive; got {:?}",
            lines[0].spans
        );
    }

    #[test]
    fn reverse_video_space_run_survives_trim() {
        // Reverse-video (`\x1b[7m`) spaces render as a solid block of
        // the foreground colour even with a default background — also a
        // visible bar that must survive the right-edge trim.
        let mut p = parser_with(1, 6, 0, b"\x1b[7m      ");
        let lines = lines_from_scrollback(p.screen_mut());
        assert_eq!(lines.len(), 1);
        let total: String = lines[0].spans.iter().map(|s| s.content.as_ref()).collect();
        assert_eq!(
            total, "      ",
            "reverse-video bar truncated by trim: {:?}",
            lines[0].spans
        );
        assert!(
            lines[0]
                .spans
                .iter()
                .any(|s| s.style.add_modifier.contains(Modifier::REVERSED)),
            "expected a reversed span to survive; got {:?}",
            lines[0].spans
        );
    }

    #[test]
    fn styled_bar_kept_but_default_padding_after_it_dropped() {
        // A short coloured bar followed by default grid padding: the
        // bar survives, the unstyled padding to the right edge is
        // still dropped (so the line doesn't read as full-width).
        // 3 blue cells, reset, then default padding out to col 12.
        let mut p = parser_with(1, 12, 0, b"\x1b[44m   \x1b[0m");
        let lines = lines_from_scrollback(p.screen_mut());
        assert_eq!(lines.len(), 1);
        let total: String = lines[0].spans.iter().map(|s| s.content.as_ref()).collect();
        assert_eq!(
            total, "   ",
            "expected the blue bar kept and trailing default pad dropped: {:?}",
            lines[0].spans
        );
    }
}

/// The live pane and the scrollback pager are two different walks over the
/// same grid — `PaneWidget` writes cell by cell, `line_from_visible_row` skips
/// continuations and concatenates heads into a `Line`. They must land the same
/// glyphs in the same columns, or `^a v` shows something the pane never did.
#[cfg(test)]
mod live_and_scrollback_agree {
    use crate::pane::PaneEngine;
    use crate::pane::PaneWidget;
    use crate::pane::engine::Engine as EngineT;
    use ratatui::{buffer::Buffer, layout::Rect, widgets::Widget as _};

    /// Every cluster shape on one row: flag, ZWJ family, skin tone, two VS16
    /// sequences, a bare-wide emoji and CJK.
    const ROW: &str = "\u{1F1E8}\u{1F1E6}\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}\u{1F44D}\u{1F3FD}\u{2764}\u{FE0F}\u{1F336}\u{FE0F}\u{2705}\u{3042}";

    fn row_text(buf: &Buffer, y: u16, cols: u16) -> String {
        (0..cols)
            .filter_map(|x| buf.cell((x, y)).map(|c| c.symbol().to_string()))
            .collect::<String>()
            .trim_end()
            .to_string()
    }

    /// Both sides are normalized through the same `row_text` — an instrument
    /// that shares the subject's model inherits its blind spots, so the
    /// comparison is over rendered buffers, not over either walk's own idea of
    /// what it produced.
    #[test]
    fn a_cluster_row_renders_identically_in_both_walks() {
        let cols = 40u16;
        let mut e = <PaneEngine as EngineT>::new(3, cols, 1000);
        e.process(format!("{ROW}\r\n{ROW}\r\n").as_bytes());

        let area = Rect::new(0, 0, cols, 3);
        let mut live = Buffer::empty(area);
        PaneWidget {
            screen: e.screen(),
            focused: true,
            dimmed: false,
            selection: None,
        }
        .render(area, &mut live);

        let lines = super::lines_from_scrollback(e.screen_mut());
        let mut back = Buffer::empty(area);
        for (i, l) in lines.iter().take(3).enumerate() {
            #[allow(clippy::cast_possible_truncation)]
            back.set_line(0, i as u16, l, cols);
        }

        for y in 0..2u16 {
            assert_eq!(
                row_text(&live, y, cols),
                row_text(&back, y, cols),
                "row {y}: the pane and its scrollback drew different glyphs"
            );
        }
    }
}
