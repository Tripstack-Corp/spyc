//! ratatui widget that draws a terminal screen into a frame.
//!
//! Each cell becomes a single styled character in the buffer. We map
//! the engine's colour model onto ratatui's, preserving bold / italic /
//! underline / reverse.

use ratatui::{
    buffer::{Buffer, CellWidth as _},
    layout::Rect,
    style::{Color, Modifier, Style},
    widgets::Widget,
};

use super::engine::{CellStyle, TerminalScreen};

pub struct PaneWidget<'a, S: TerminalScreen> {
    pub screen: &'a S,
    /// Whether the pane has the keys: only then does it draw its cursor block.
    pub focused: bool,
    /// Whether to fade the whole pane, as for a surface without the keys.
    /// Separate from `focused` so `^a d` can turn the fade off without giving
    /// an unfocused pane a cursor.
    pub dimmed: bool,
    /// A spyc-side text selection over the visible grid, as ordered
    /// `((start_row, start_col), (end_row, end_col))` in SCREEN coordinates.
    ///
    /// Set for spyc-owned drags: a non-mouse child, or an explicit Ctrl+drag.
    /// An ordinary drag in a mouse-aware child belongs to that child.
    pub selection: Option<((u16, u16), (u16, u16))>,
}

impl<S: TerminalScreen> Widget for PaneWidget<'_, S> {
    fn render(self, area: Rect, buf: &mut Buffer) {
        // `set_string` panics on a row outside the buffer, and a frame squeezed
        // to nothing can lay the pane out there (#1874).
        let above = rows_above(self.screen, area.height);
        let area = area.intersection(buf.area);
        let (screen_rows, screen_cols) = self.screen.size();
        let draw_rows = area.height.min(screen_rows);
        let draw_cols = area.width.min(screen_cols);
        if draw_cols == 0 {
            return;
        }

        // When the pane isn't the input target, fade the whole content
        // so the user can tell at a glance which side has focus. SGR 2
        // (Modifier::DIM) is the cheap way: every modern terminal we
        // support renders it as ~50% lightness on the affected cells.
        let dim = if self.dimmed {
            Modifier::DIM
        } else {
            Modifier::empty()
        };

        for row in 0..draw_rows {
            let y = area.y + row;
            let start = buf.index_of(area.x, y);
            let row = above + row;
            self.screen.read_row(row, |col, cs, text| {
                if col >= draw_cols {
                    return;
                }
                let mut style = cell_style(cs).add_modifier(dim);
                if selected(self.selection, row, col) {
                    // Reverse rather than a theme bg: the pane's cells carry the
                    // CHILD's colours, which can be anything, so a fixed background
                    // would vanish against a child that happens to use it. Reverse
                    // is relative to whatever the cell already is: one the child
                    // reversed is turned back.
                    style = if cs.reverse {
                        style.remove_modifier(Modifier::REVERSED)
                    } else {
                        style.add_modifier(Modifier::REVERSED)
                    };
                }
                if fills_one_cell(text) {
                    let symbol = if text.is_empty() { " " } else { text };
                    buf.content[start + usize::from(col)]
                        .set_symbol(symbol)
                        .set_style(style);
                } else {
                    buf.set_string(area.x + col, y, text, style);
                }
            });
        }

        // Overlay a reverse-block cursor at the pty cursor position —
        // but only when spyc has business doing so:
        //
        // 1. Pane is focused. Otherwise the user's eye isn't here and a
        //    block in an unfocused pane is just visual clutter / a
        //    pseudo-second-cursor that competes with the real input
        //    target above (the file list).
        // 2. Child hasn't switched to the alternate screen. Full-screen
        //    TUIs (nvim, vim, less, htop, lazygit, claude in TUI mode)
        //    paint their own cursor in their own shape — beam in nvim
        //    insert mode, e.g. — and our hard-coded block clobbers it
        //    with the wrong shape and colour.
        // 3. Child hasn't explicitly hidden the cursor (DEC ?25l).
        //
        // Net effect: a plain shell / REPL on the main screen still
        // gets the visibility cue (where the next char will land);
        // alt-screen TUIs and unfocused panes show their natural state.
        let want_block_cursor =
            self.focused && !self.screen.alternate_screen() && !self.screen.hide_cursor();
        if want_block_cursor {
            let (cy, cx) = self.screen.cursor_position();
            let cy = cy.checked_sub(above).filter(|cy| *cy < draw_rows);
            if let Some(cy) = cy.filter(|_| cx < draw_cols) {
                let x = area.x + cx;
                let y = area.y + cy;
                if let Some(cell_ref) = buf.cell_mut((x, y)) {
                    let s = cell_ref.style().add_modifier(Modifier::REVERSED);
                    cell_ref.set_style(s);
                }
            }
        }
    }
}

/// How many of `screen`'s first rows aren't drawn in a pane of `height` rows: none, unless
/// the screen is taller, as while a smaller size is held back (`Pane::fit`). They are those
/// the engine lets go as the screen gets that size: the blank rows below the cursor go
/// first, then rows from the top. So the rows drawn don't move as the program is told.
pub fn rows_above<S: TerminalScreen>(screen: &S, height: u16) -> u16 {
    let (rows, _) = screen.size();
    if rows <= height {
        return 0;
    }
    let (cursor, _) = screen.cursor_position();
    let written = |row: &u16| {
        let mut any = false;
        screen.read_row(*row, |_, _, text| any |= !text.is_empty());
        any
    };
    let last = (cursor + 1..rows).rev().find(written).unwrap_or(cursor);
    (last + 1).saturating_sub(height)
}

/// Whether a cell's text is known to be drawn in that cell and no other, so
/// that it can be written there: a blank, or one character one column wide,
/// as nearly all are. A wide glyph also clears the cell after it, and a
/// cluster is measured whole: both are `Buffer::set_string`'s to do.
fn fills_one_cell(text: &str) -> bool {
    let mut chars = text.chars();
    let Some(c) = chars.next() else {
        return true;
    };
    chars.next().is_none()
        && (matches!(c, ' '..='~') || (!c.is_control() && text.cell_width() == 1))
}

/// Map the seam's cell style onto ratatui's.
pub fn cell_style(cell: CellStyle) -> Style {
    let mut style = Style::default();
    style = style.fg(convert_color(cell.fg));
    style = style.bg(convert_color(cell.bg));
    if cell.bold {
        style = style.add_modifier(Modifier::BOLD);
    }
    // SGR 2. The adapter once dropped it (#452), so a child's dim text
    // rendered at full weight.
    // Note the channel is shared: the unfocused-pane fade in `PaneWidget`
    // also spends `Modifier::DIM`, so on an unfocused pane content-dim and
    // focus-dim are indistinguishable. That is accepted — SGR 2 is what a
    // terminal has for "dimmer", and there is no second one to move either
    // use onto.
    if cell.dim {
        style = style.add_modifier(Modifier::DIM);
    }
    if cell.italic {
        style = style.add_modifier(Modifier::ITALIC);
    }
    if cell.underline {
        style = style.add_modifier(Modifier::UNDERLINED);
    }
    if cell.reverse {
        style = style.add_modifier(Modifier::REVERSED);
    }
    style
}

pub const fn convert_color(c: super::engine::Color) -> Color {
    use super::engine::Color as E;
    match c {
        E::Default => Color::Reset,
        E::Idx(i) => Color::Indexed(i),
        E::Rgb(r, g, b) => Color::Rgb(r, g, b),
    }
}

/// Whether `(row, col)` falls inside a charwise selection.
///
/// Charwise, not rectangular: the first row runs from its start column to the end
/// of the line, interior rows are whole, and the last row stops at its end column.
/// A rectangle would be wrong for prose — selecting three lines of a paragraph
/// would clip them all to the same columns.
const fn selected(sel: Option<((u16, u16), (u16, u16))>, row: u16, col: u16) -> bool {
    let Some(((sr, sc), (er, ec))) = sel else {
        return false;
    };
    if row < sr || row > er {
        return false;
    }
    let after_start = row > sr || col >= sc;
    let before_end = row < er || col <= ec;
    after_start && before_end
}

/// The text of a selection from `start` to `end`, for a clipboard copy. Both
/// ends are included, as [`selected`] highlights them; `contents_between` stops
/// before its end column, so the end is widened by one.
///
/// Built on the seam's `contents_between` rather than a cell walk: it reads the
/// rows the widget drew (the pane's current scroll position), and it breaks a
/// line only at a hard line end — a cell walk puts a `\n` in the middle of
/// every soft-wrapped line.
///
/// Trailing whitespace is trimmed per line: the grid is space-padded to its full
/// width, so an untrimmed copy pastes a ragged block of spaces.
pub fn selection_text<S: TerminalScreen>(screen: &S, start: (u16, u16), end: (u16, u16)) -> String {
    screen
        .contents_between(start.0, start.1, end.0, end.1.saturating_add(1))
        .lines()
        .map(str::trim_end)
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod attribute_tests {
    #[allow(unused_imports)]
    use crate::pane::PaneEngine;
    #[allow(unused_imports)]
    use crate::pane::engine::{Engine as EngineT, TerminalScreen as _};
    use ratatui::buffer::Buffer;
    use ratatui::layout::Rect;
    use ratatui::style::Modifier;
    use ratatui::widgets::Widget as _;

    use super::PaneWidget;

    /// Render `bytes` through the real widget and hand back the buffer, so the
    /// assertions below are about the widget's OUTPUT rather than about what
    /// the emulator holds. Only this helper knows which engine produced the
    /// screen; the tests do not, which is what lets them survive an engine
    /// swap unchanged.
    fn rendered(bytes: &[u8], rows: u16, cols: u16, focused: bool) -> Buffer {
        let mut parser = <PaneEngine as EngineT>::new(rows, cols, 0);
        parser.process(bytes);
        let area = Rect::new(0, 0, cols, rows);
        let mut buf = Buffer::empty(area);
        PaneWidget {
            screen: parser.screen(),
            focused,
            dimmed: !focused,
            selection: None,
        }
        .render(area, &mut buf);
        buf
    }

    fn modifiers_at(buf: &Buffer, x: u16, y: u16) -> Modifier {
        buf.cell((x, y)).expect("cell in area").style().add_modifier
    }

    /// A pane handed a rect past the buffer's edge draws only the rows that
    /// fit (#1874): a frame squeezed to 0 rows laid the pane out below it.
    #[test]
    fn a_pane_past_the_buffer_edge_draws_only_what_fits() {
        let mut parser = <PaneEngine as EngineT>::new(5, 10, 0);
        parser.process(b"one\r\ntwo\r\nthree");
        for buffer_h in [0, 1] {
            let mut buf = Buffer::empty(Rect::new(0, 0, 10, buffer_h));
            PaneWidget {
                screen: parser.screen(),
                focused: true,
                dimmed: false,
                selection: None,
            }
            .render(Rect::new(0, 0, 10, 5), &mut buf);
            if buffer_h > 0 {
                assert_eq!(
                    buf.cell((0, 0)).map(ratatui::buffer::Cell::symbol),
                    Some("o")
                );
            }
        }
    }

    /// The block marks the cursor's cell and no other, and only on a focused
    /// pane whose program shows its cursor on the main screen.
    #[test]
    fn the_cursor_block_is_on_the_cursors_cell_only() {
        let reversed = |bytes: &[u8], focused| {
            let buf = rendered(bytes, 3, 8, focused);
            (0..3)
                .flat_map(|y| (0..8).map(move |x| (x, y)))
                .filter(|&(x, y)| modifiers_at(&buf, x, y).contains(Modifier::REVERSED))
                .collect::<Vec<_>>()
        };
        assert_eq!(reversed(b"ab\r\ncd", true), [(2, 1)]);
        assert_eq!(reversed(b"ab\r\ncd", false), []);
        assert_eq!(reversed(b"ab\r\ncd\x1b[?25l", true), []);
        assert_eq!(reversed(b"\x1b[?1049hab", true), []);
    }

    /// SGR 2 reaches the buffer as `Modifier::DIM`.
    ///
    /// The adapter once read the attribute and dropped it (#452), so a child's
    /// dim text rendered at full weight.
    #[test]
    fn sgr_2_reaches_the_buffer_as_dim() {
        let buf = rendered(b"\x1b[2mdim", 1, 8, true);
        assert!(
            modifiers_at(&buf, 0, 0).contains(Modifier::DIM),
            "a cell the child marked SGR 2 must carry DIM; got {:?}",
            modifiers_at(&buf, 0, 0)
        );
    }

    /// …and only that cell. SGR 22 turns dim off, and a focused pane adds no
    /// dimming of its own, so the text after the reset must come through at
    /// full weight. Without this half the test would also pass if the widget
    /// dimmed everything unconditionally.
    #[test]
    fn sgr_22_clears_dim_on_a_focused_pane() {
        let buf = rendered(b"\x1b[2md\x1b[22mN", 1, 8, true);
        assert!(
            modifiers_at(&buf, 0, 0).contains(Modifier::DIM),
            "the dim run"
        );
        assert!(
            !modifiers_at(&buf, 1, 0).contains(Modifier::DIM),
            "after SGR 22 the cell must not be dim; got {:?}",
            modifiers_at(&buf, 1, 0)
        );
    }

    /// An UNFOCUSED pane fades wholesale, and it spends `Modifier::DIM` to do
    /// it — the same channel SGR 2 uses. So content-dim and focus-dim collapse
    /// there and cannot be told apart. Pinned deliberately: it is the reason
    /// the focused-pane assertion above specifies `focused: true`, and it stops
    /// a later reader "fixing" the collapse by moving content-dim to some other
    /// modifier the terminal would render differently.
    #[test]
    fn an_unfocused_pane_dims_everything_including_undimmed_cells() {
        let buf = rendered(b"\x1b[2md\x1b[22mN", 1, 8, false);
        assert!(modifiers_at(&buf, 0, 0).contains(Modifier::DIM));
        assert!(
            modifiers_at(&buf, 1, 0).contains(Modifier::DIM),
            "the focus fade covers the whole pane, dim content or not"
        );
    }
}

/// The widget writes its cells itself. What `Buffer::set_string` makes of
/// each cell's text is the reference, for every width, cluster and edge.
#[cfg(test)]
mod direct_write_tests {
    use proptest::prelude::*;
    use ratatui::buffer::Buffer;
    use ratatui::layout::Rect;
    use ratatui::style::Modifier;
    use ratatui::widgets::Widget as _;

    use super::{PaneWidget, cell_style, selected};
    use crate::pane::PaneEngine;
    use crate::pane::engine::{Engine as EngineT, TerminalScreen};

    type Selection = Option<((u16, u16), (u16, u16))>;

    /// Each cell through `set_string`, and no cursor.
    fn reference(screen: &impl TerminalScreen, area: Rect, buf: &mut Buffer, sel: Selection) {
        let (rows, cols) = screen.size();
        for row in 0..area.height.min(rows) {
            for col in 0..area.width.min(cols) {
                let mut text = String::new();
                screen.cell_text(row, col, &mut text);
                let mut style = cell_style(screen.cell_style(row, col).expect("in the grid"));
                if selected(sel, row, col) {
                    style = style.add_modifier(Modifier::REVERSED);
                }
                let text = if text.is_empty() { " " } else { &text };
                buf.set_string(area.x + col, area.y + row, text, style);
            }
        }
    }

    /// Both drawings of `bytes` into the same part of a screen that already
    /// has other text on it.
    fn drawn(bytes: &[u8], area: Rect, selection: Selection) -> (Buffer, Buffer) {
        let mut e = <PaneEngine as EngineT>::new(6, 20, 0);
        e.process(b"\x1b[?25l");
        e.process(bytes);
        let mut direct = Buffer::empty(Rect::new(0, 0, 24, 8));
        for cell in &mut direct.content {
            cell.set_symbol("#");
        }
        let mut wanted = direct.clone();
        reference(e.screen(), area, &mut wanted, selection);
        PaneWidget {
            screen: e.screen(),
            focused: true,
            dimmed: false,
            selection,
        }
        .render(area, &mut direct);
        (direct, wanted)
    }

    const PIECES: [&str; 22] = [
        "a",
        "Z ",
        "~",
        "\u{e9}",
        "e\u{301}",
        "\u{2500}\u{2588}",
        "\u{3042}",
        "\u{65e5}\u{672c}",
        "\u{1f336}\u{fe0f}",
        "\u{2764}",
        "\u{2764}\u{fe0f}",
        "\u{1f1e8}\u{1f1e6}",
        "\u{1f468}\u{200d}\u{1f469}\u{200d}\u{1f467}",
        "\u{1f44d}\u{1f3fd}",
        "\u{ff76}\u{ff9e}",
        "\u{10eeee}",
        "\u{ad}",
        "\u{17d8}",
        "\r\n",
        "\x1b[1;38;2;9;8;7;44m",
        "\x1b[0m",
        "\x1b]8;;http://a.b\x07link\x1b]8;;\x07",
    ];

    proptest! {
        #[test]
        fn a_cell_written_directly_is_what_set_string_writes(
            pieces in prop::collection::vec(0..PIECES.len(), 0..60),
            x in 0..6_u16,
            width in 1..22_u16,
            sel in prop::option::of(((0..3_u16, 0..20_u16), (3..6_u16, 0..20_u16))),
        ) {
            let text: String = pieces.iter().map(|&i| PIECES[i]).collect();
            let (direct, wanted) = drawn(text.as_bytes(), Rect::new(x, 1, width, 6), sel);
            prop_assert_eq!(direct, wanted);
        }
    }

    /// A wide glyph whose second half falls past the pane's right edge, and
    /// one that doesn't fit the screen at all.
    #[test]
    fn a_wide_glyph_cut_at_the_edge_is_drawn_as_before() {
        for (x, width) in [(0, 2), (5, 2), (21, 3), (22, 2)] {
            let area = Rect::new(x, 0, width, 6);
            let (direct, wanted) = drawn("a\u{3042}b".as_bytes(), area, None);
            assert_eq!(direct, wanted, "at {x}, {width} wide");
        }
    }
}

#[cfg(test)]
mod selection_tests {
    use proptest::prelude::*;

    use super::{selected, selection_text};
    use crate::pane::PaneEngine;
    use crate::pane::engine::{Engine as EngineT, TerminalScreen, Wide};

    const ROWS: u16 = 5;
    const COLS: u16 = 40;
    /// Prose ending in punctuation, a blank line and a wide glyph, none of
    /// which wraps.
    const LINES: [&str; 4] = [
        "  The issue lays out the removal check:",
        "",
        "a \u{3042} b",
        "tail",
    ];

    fn screen() -> PaneEngine {
        let mut e = <PaneEngine as EngineT>::new(ROWS, COLS, 0);
        e.process(LINES.join("\r\n").as_bytes());
        e
    }

    /// What the highlight shows: the text of every cell `selected` paints,
    /// read cell by cell, one line per row, trimmed as a copy is.
    fn highlighted<S: TerminalScreen>(screen: &S, sel: ((u16, u16), (u16, u16))) -> String {
        let ((sr, _), (er, _)) = sel;
        let mut text = String::new();
        (sr..=er)
            .map(|row| {
                let mut line = String::new();
                for col in 0..COLS {
                    let tail = screen
                        .cell_style(row, col)
                        .is_some_and(|s| s.wide == Wide::Tail);
                    if tail || !selected(Some(sel), row, col) {
                        continue;
                    }
                    text.clear();
                    screen.cell_text(row, col, &mut text);
                    line.push_str(if text.is_empty() { " " } else { &text });
                }
                line.trim_end().to_owned()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// The report: a drag across a line to its closing colon highlighted the
    /// colon and copied everything before it.
    #[test]
    fn a_copy_includes_the_cell_the_drag_ended_on() {
        let e = screen();
        assert_eq!(
            selection_text(e.screen(), (0, 2), (0, 38)),
            "The issue lays out the removal check:"
        );
    }

    proptest! {
        /// A copy is exactly what the highlight covers, for any selection,
        /// ordered as `finish_pane_selection` orders one.
        #[test]
        fn a_copy_is_what_the_highlight_shows(
            a in (0..ROWS, 0..COLS),
            b in (0..ROWS, 0..COLS),
        ) {
            let (start, end) = if a <= b { (a, b) } else { (b, a) };
            let e = screen();
            prop_assert_eq!(
                selection_text(e.screen(), start, end),
                highlighted(e.screen(), (start, end))
            );
        }
    }

    /// A multi-row selection takes the tail of the first row, all of the middle, and
    /// the head of the last — not a rectangle.
    #[test]
    fn charwise_spans_rows_without_clipping_to_a_column_box() {
        let sel = Some(((1, 5), (3, 2)));
        assert!(
            !selected(sel, 1, 4),
            "before the start column on the first row"
        );
        assert!(selected(sel, 1, 5), "the start cell");
        assert!(selected(sel, 1, 99), "to end of the first row");
        assert!(selected(sel, 2, 0), "a whole interior row");
        assert!(selected(sel, 2, 99), "…including its tail");
        assert!(selected(sel, 3, 2), "up to the end column");
        assert!(!selected(sel, 3, 3), "past the end column on the last row");
        assert!(!selected(sel, 0, 5), "above the selection");
        assert!(!selected(sel, 4, 0), "below the selection");
    }

    /// A single-row selection is bounded at BOTH ends.
    #[test]
    fn charwise_within_one_row_is_bounded_both_ends() {
        let sel = Some(((2, 3), (2, 6)));
        assert!(!selected(sel, 2, 2));
        assert!(selected(sel, 2, 3));
        assert!(selected(sel, 2, 6));
        assert!(!selected(sel, 2, 7));
    }

    #[test]
    fn no_selection_selects_nothing() {
        assert!(!selected(None, 0, 0));
    }
}

/// The observed symptom of #484, at the level it was seen: a pane drawn
/// through this widget.
///
/// The engine-side contract lives in `engine_ghostty::grapheme_cluster_width`.
/// These cover what that contract is *for* — that a producer budgeting columns
/// the way `ui::display_width` counts them gets the pane it drew.
#[cfg(test)]
mod cluster_alignment_tests {
    #[allow(unused_imports)]
    use crate::pane::PaneEngine;
    #[allow(unused_imports)]
    use crate::pane::engine::{Engine as EngineT, TerminalScreen as _};
    use ratatui::buffer::Buffer;
    use ratatui::layout::Rect;
    use ratatui::widgets::Widget as _;

    use super::PaneWidget;

    fn rendered(bytes: &[u8], rows: u16, cols: u16) -> Buffer {
        let mut parser = <PaneEngine as EngineT>::new(rows, cols, 0);
        parser.process(bytes);
        let area = Rect::new(0, 0, cols, rows);
        let mut buf = Buffer::empty(area);
        PaneWidget {
            screen: parser.screen(),
            focused: true,
            dimmed: false,
            selection: None,
        }
        .render(area, &mut buf);
        buf
    }

    fn columns_of(buf: &Buffer, row: u16, cols: u16, symbol: &str) -> Vec<u16> {
        (0..cols)
            .filter(|&x| buf.cell((x, row)).is_some_and(|c| c.symbol() == symbol))
            .collect()
    }

    /// Two table rows the producer budgeted identically — one whose cell holds
    /// a regional-indicator flag, one holding two ASCII characters — must land
    /// their borders in the same columns.
    ///
    /// This is the reported symptom: rendering a markdown table, the only row
    /// containing a real emoji cluster was the only row whose borders were off.
    #[test]
    fn a_cluster_does_not_shift_what_follows_it_on_the_line() {
        let buf = rendered("|\u{1f1e8}\u{1f1e6}|\r\n|ab|".as_bytes(), 2, 12);
        let emoji_row = columns_of(&buf, 0, 12, "|");
        let ascii_row = columns_of(&buf, 1, 12, "|");
        assert_eq!(
            emoji_row, ascii_row,
            "the flag row's borders drifted from the ASCII row's"
        );
        assert_eq!(
            emoji_row,
            vec![0, 3],
            "and both sit where 2 columns puts them"
        );
    }

    /// A producer that redraws a line in place — carriage return, same budgeted
    /// width, no erase — must fully cover what it drew before. When the engine
    /// spent more columns on the cluster than the producer budgeted, the
    /// overspill survived the redraw as stray characters stranded to the right.
    #[test]
    fn redrawing_a_line_over_a_cluster_leaves_no_orphaned_cells() {
        // Four columns by the producer's count: the flag, then `XY`.
        let buf = rendered("\u{1f1e8}\u{1f1e6}XY\rabcd".as_bytes(), 1, 12);
        let row: String = (0..12)
            .filter_map(|x| buf.cell((x, 0)).map(|c| c.symbol().to_string()))
            .collect();
        assert_eq!(
            row.trim_end(),
            "abcd",
            "the redraw must cover the whole first write; got {row:?}"
        );
    }
}
