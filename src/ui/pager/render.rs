//! The pager's pure render pass: the `render` entry, single/multi-column body
//! painting, per-row styling, visual-block overlay, whitespace markers. Verbatim.

use std::borrow::Cow;
use std::ops::Range;

use ratatui::{
    Frame,
    layout::Rect,
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, Paragraph},
};

use crate::ui::theme::Theme;
use crate::ui::{display_width, hidden};

use super::scroll_search::{Shown, cluster_edge};
use super::tabs::{column, once_drawn, whole};
use super::{PagerView, VisualKind, panel, table};

use super::layout::{
    COL_GAP, line_display_width, line_plain_text, noted_title, pager_inner_area,
    partition_lines_static, shown_from, shown_title, wrap_line_capped,
};
use super::tall::text_len;

pub fn render(frame: &mut Frame, area: Rect, view: &PagerView, theme: &Theme) {
    let inner_area = pager_inner_area(area, view);

    frame.render_widget(Clear, inner_area);

    // Borderless when:
    //   - `full_width` (current behaviour — terminal text selection
    //     is clean without the box drawing).
    //   - `Mount::LowerPane` — the pager occupies the bottom-pane
    //     slot, which the pty renders into without a border. Drawing
    //     a border eats two rows of usable content and visually
    //     disrupts the layout the user just had on-screen.
    // The title bar and position indicator only exist on the bordered
    // block, so build them inside that branch.
    // Multi-column partition is viewport-independent, so compute it ONCE here
    // and share it with the position indicator and the body layout below.
    // Previously each of `position_indicator`, `render_multi_column` (and
    // `clamp_scroll` on input) re-ran `partition_lines_static` — up to 3
    // O(lines) scans per keystroke in multi-col mode. This collapses the two
    // render-pass scans into one.
    let ncols = view.columns.max(1) as usize;
    let multi_col_chunks = (ncols > 1).then(|| partition_lines_static(&view.lines, ncols));

    let borderless = view.is_borderless();
    // The position below is measured with `last_body_w`, so it is set to this
    // frame's width first: a gutter `c` or `l` just hid or showed changes it.
    if multi_col_chunks.is_none() {
        let content_w = if borderless {
            inner_area.width
        } else {
            inner_area.width.saturating_sub(2)
        };
        let panel_w = view.panel_width(content_w).unwrap_or(0);
        record_body_width(view, content_w - panel_w);
    }
    // Flash is teal + BOLD against the amber title so help notices
    // (e.g. "truncated at 5000 lines · press p for full file in
    // $PAGER") stand out clearly as a separate piece of info, not as
    // an extension of the filename.
    let flash_style = Style::default().fg(theme.take).add_modifier(Modifier::BOLD);
    // A borderless pager has no title bar to carry its flash, so the bottom
    // row does, over the status: the flash answers the key just pressed, and
    // the next key clears it.
    let footer = match &view.flash {
        Some(msg) if borderless => Some((hidden::title(msg), flash_style)),
        _ => view.status_text().map(|text| {
            let style = Style::default()
                .fg(theme.prompt_prefix)
                .add_modifier(Modifier::BOLD);
            (hidden::title(&text), style)
        }),
    };
    // Reserve the bottom row for the search/status bar. In multi-column
    // views (help) the row is always reserved so the viewport height stays
    // constant when search is activated — otherwise the column layout
    // would reflow. In single-column views it's only shown when active.
    // Decided before the block because the position indicator must be measured
    // against the same viewport the body gets: read off `inner - 2` it ignored
    // this row and could label a view "All" with a line still off-screen.
    let show_search_row = view.has_footer();
    let block = if borderless {
        Block::default()
    } else {
        // The height `content_area` gets below.
        let content_h = view
            .rows_for_lines(area)
            .saturating_sub(u16::from(show_search_row));
        let pos = match (&view.table, &multi_col_chunks) {
            (Some(table), _) => table.position(usize::from(inner_area.width.saturating_sub(6))),
            (_, Some(chunks)) => view.position_indicator_multi(chunks, content_h),
            _ => view.position_indicator(content_h),
        };
        let title_right = format!("  {pos}  ");
        Block::default()
            .borders(Borders::ALL)
            .title(title_line(view, inner_area.width, flash_style, theme))
            .title_bottom(
                Line::from(Span::styled(
                    title_right,
                    Style::default()
                        .fg(theme.status_suffix)
                        .add_modifier(Modifier::BOLD),
                ))
                .right_aligned(),
            )
    };
    let body_area = block.inner(inner_area);
    frame.render_widget(block, inner_area);
    let body_area = view.draw_keys(frame, body_area, theme);

    let (content_area, search_area) = if show_search_row {
        (
            Rect {
                x: body_area.x,
                y: body_area.y,
                width: body_area.width,
                height: body_area.height.saturating_sub(1),
            },
            Some(Rect {
                x: body_area.x,
                y: body_area.y + body_area.height.saturating_sub(1),
                width: body_area.width,
                height: 1,
            }),
        )
    } else {
        (body_area, None)
    };

    let (content_area, panel_area) = view.part_for_the_outline(content_area);
    // Cache the viewport height the renderer is using *now* so the
    // tick-loop streaming-capture path can call scroll_to_bottom_auto
    // with a real number (instead of the v1.20-era hardcoded 40 that
    // caused the auto-tail to under-shoot on tall terminals --
    // showing only the top half of the pager filled with content
    // and the rest with `~` until the user manually scrolled).
    view.last_viewport_h.set(content_area.height);
    view.last_had_footer.set(show_search_row);
    view.last_content_area.set(content_area);

    if let Some(table) = &view.table {
        table::render(frame, content_area, view, table, theme);
    } else if let Some(chunks) = multi_col_chunks {
        render_multi_column(frame, content_area, view, theme, ncols, &chunks);
    } else {
        render_single_column(frame, content_area, view, theme);
    }
    // After the text, whose height and width say whether it is at its end.
    if let Some(area) = panel_area {
        panel::render(frame, area, view, theme);
    }

    if let Some(rect) = search_area
        && let Some((text, style)) = footer
    {
        frame.render_widget(Paragraph::new(Line::from(Span::styled(text, style))), rect);
    }
}

/// The title row of a bordered pager `width` cells wide: its title, with a
/// flash beside it or, but for a list, how many lines it has. A file of a
/// production host's has that before all of it.
fn title_line(view: &PagerView, width: u16, flash_style: Style, theme: &Theme) -> Line<'static> {
    if !view.far.as_ref().is_some_and(|far| far.production) {
        return title_after_mark(view, width, flash_style, theme);
    }
    let mark = format!(" {} ", crate::ui::theme::PROD);
    let left = width.saturating_sub(u16::try_from(display_width(&mark)).unwrap_or(u16::MAX));
    let mut line = title_after_mark(view, left, flash_style, theme);
    line.spans.insert(0, Span::styled(mark, theme.production()));
    line
}

fn title_after_mark(
    view: &PagerView,
    width: u16,
    flash_style: Style,
    theme: &Theme,
) -> Line<'static> {
    let room = width.saturating_sub(2);
    let so_far = if view.more_below() { " so far" } else { "" };
    let size = format!("   ({}{so_far})  ", view.size());
    let beside = view.flash.as_deref().map(hidden::title);
    let beside = beside.map_or(2 + display_width(&size), |msg| display_width(&msg) + 6);
    let title = noted_title(view, shown_title(view, room), usize::from(room), beside);
    let title_style = Style::default()
        .fg(theme.prompt_prefix)
        .add_modifier(Modifier::BOLD);
    // A flash with no room beside the title takes its place: the next key
    // brings the title back. A file that isn't all UTF-8 keeps its title,
    // which `shown_title` has cut to leave the flash room.
    let fits = |msg: &str| {
        view.not_utf8 || display_width(&title) + display_width(msg) + 6 <= usize::from(room)
    };
    match view.flash.as_deref().map(hidden::title) {
        Some(msg) if fits(&msg) => Line::from(vec![
            Span::styled(format!("  {title}  "), title_style),
            Span::styled(format!(" {msg} "), flash_style),
            Span::styled("  ", title_style),
        ]),
        Some(msg) => Line::from(Span::styled(format!("  {msg}  "), flash_style)),
        // A list's has headings among them, or a row more than what it lists.
        None if view.list_keys.is_some() => {
            Line::from(Span::styled(format!("  {title}  "), title_style))
        }
        None => Line::from(Span::styled(format!("  {title}{size}"), title_style)),
    }
}

/// The text's width in a single-column body `content_w` cells wide, after
/// the gutters, recorded in `last_body_w` for
/// `scroll_max` and `hit_test`. 0 stays "unknown" (e.g. multi-col), so the
/// wrap-aware bounds fall back to the logical-line ones there.
fn record_body_width(view: &PagerView, content_w: u16) -> usize {
    let basis = view.lines.len().max(view.line_count_hint.unwrap_or(0));
    let (time_w, number_w, mark_w) = view.gutter_widths(basis);
    let body_w = usize::from(content_w).saturating_sub(time_w + number_w + mark_w);
    view.last_body_w
        .set(u16::try_from(body_w).unwrap_or(u16::MAX));
    body_w
}

/// Whether lines wrap at `body_w`. Block visual mode forces wrap off — the
/// column-based selection rectangle only makes sense against logical rows; with
/// wrap on, a "row" the user is selecting could be split across multiple visual
/// rows and the rectangle would smear. Vim does the same.
fn wraps(view: &PagerView, body_w: usize) -> bool {
    let block_mode = view.visual.is_some_and(|v| v.kind == VisualKind::Block);
    view.wrap && body_w > 0 && !block_mode
}

/// Source line `abs_idx`, or the part of it that shows, as it is drawn: styled,
/// its tabs and whitespace markers in place, split into up to `budget` rows if
/// the view wraps.
pub(super) fn line_rows(
    line: &Line<'static>,
    view: &PagerView,
    abs_idx: usize,
    body_w: usize,
    budget: usize,
    theme: &Theme,
) -> Vec<Line<'static>> {
    // Tabs are laid out first, so that a selection and a cursor are painted on
    // the cells they count. With `w` on a tab shows a `→`; with it off it's
    // plain spaces. `visual_rows_capped` (scroll math) counts the same cells,
    // so wrap and scroll agree.
    let (from, before) = view.starts_at(abs_idx);
    let mut hits = view.hits_drawn(abs_idx, from..from + text_len(line));
    let mut line = Cow::Borrowed(line);
    let mut tabs = Vec::new();
    if line.spans.iter().any(|s| s.content.contains('\t')) {
        let arrow = Style::default().fg(theme.pick).add_modifier(Modifier::DIM);
        let arrow = view.show_whitespace.then_some(arrow);
        let whole = view.lines.get(abs_idx).unwrap_or(&line);
        let (drawn, places) = view.tabs(whole).after(before).draw(&line, arrow);
        hits = hits.map(|hits| once_drawn(hits, &line, &places, view.show_whitespace));
        (line, tabs) = (Cow::Owned(drawn), places);
    }
    // Apply per-source-line styling: match highlight, picker
    // cursor highlight, optional whitespace markers. The `$`
    // end-of-line marker naturally ends up on the last wrapped
    // piece because we apply markers *before* wrap.
    let mut styled = apply_row_styling(&line, &tabs, hits.as_deref(), view, abs_idx, theme);
    styled = mark_hidden(&line, styled, theme);
    if view.show_whitespace {
        styled = apply_whitespace_markers(&styled, theme);
    }
    if wraps(view, body_w) {
        wrap_line_capped(&styled, body_w, budget)
    } else {
        vec![view.with_its_end_shown(styled, abs_idx, body_w)]
    }
}

fn render_single_column(frame: &mut Frame, content_area: Rect, view: &PagerView, theme: &Theme) {
    let viewport_h = content_area.height as usize;
    let start = view.scroll;
    let content_end = view.lines.len();

    let total_lines = view.lines.len();
    // Streaming views can grow during render; clamp to the caller's
    // expected upper bound so the gutter doesn't widen mid-scan.
    let gutter_basis = total_lines.max(view.line_count_hint.unwrap_or(0));
    // A transcript's time gutter comes first, so turning line numbers on
    // or off moves the text but never the times.
    let (time_w, number_w, mark_w) = view.gutter_widths(gutter_basis);
    let gutter_w = time_w + number_w + mark_w;
    // Line-number gutter: muted but readable. Previously DIM-on-top
    // of status_suffix which left it almost invisible against dark
    // backgrounds; dropped the DIM modifier so the digits actually
    // register.
    let ln_style = Style::default().fg(theme.status_suffix);

    // Width available for content (after the time and line-number gutters).
    // Used by wrap to decide where to break visual rows. We render
    // body + gutter into the same Paragraph so the visual budget
    // matches the actual area ratatui will draw into.
    let body_w = record_body_width(view, content_area.width);

    let mut display_lines: Vec<Line<'static>> = Vec::with_capacity(viewport_h);
    let mut src_idx = start;
    while src_idx < content_end && display_lines.len() < viewport_h {
        let line = &view.lines[src_idx];
        let abs_idx = src_idx;
        // Only as many rows as still fit the viewport; one, cut at the right
        // edge, for a line that isn't wrapped.
        let wraps = wraps(view, body_w);
        let budget = if wraps {
            viewport_h - display_lines.len()
        } else {
            1
        };
        // The top row can start inside its line. The number stays on it: it
        // says which line fills the screen.
        let (from, before) = view.starts_at(src_idx);
        let tabs = view.tabs(line).after(before);
        let line = shown_from(line, from, body_w, budget, tabs, view.show_whitespace);
        let pieces = line_rows(&line, view, abs_idx, body_w, budget, theme);
        // Padded per piece (after tab expansion and wrap) so the pad width is
        // measured against what actually reaches the screen; the gutter is
        // prepended below and stays outside the highlight, as vim's is.
        let fill = line_fill(view, abs_idx, theme);
        for (piece_idx, piece) in pieces.into_iter().enumerate() {
            if display_lines.len() >= viewport_h {
                break;
            }
            let piece = match fill {
                Some((bg, line)) => {
                    let style = Style::default().bg(bg).add_modifier(line);
                    pad_row_to_width(piece, body_w, style)
                }
                None => piece,
            };
            if gutter_w > 0 {
                let time = match view.display_only.time(abs_idx) {
                    Some(time) if time_w > 0 && piece_idx == 0 => format!("{time:<time_w$}"),
                    _ => " ".repeat(time_w),
                };
                // No number while lines are still to come above: they count
                // from the first.
                let number = if number_w > 0 && piece_idx == 0 && !view.more_above {
                    format!("{:>width$} ", abs_idx + 1, width = number_w - 1)
                } else {
                    // Continuation row too: blank gutter so wrap pieces
                    // visually align with the source line's indent.
                    " ".repeat(number_w)
                };
                // The top row can be inside its line.
                let later = piece_idx > 0 || from > 0;
                let mark = view.wrap_mark.filter(|_| later).unwrap_or_default();
                let gutter_text = format!("{time}{number}{mark:<mark_w$}");
                let mut spans = vec![Span::styled(gutter_text, ln_style)];
                spans.extend(piece.spans);
                display_lines.push(Line::from(spans));
            } else {
                display_lines.push(piece);
            }
        }
        src_idx += 1;
    }
    let reached_end = src_idx >= content_end;

    let eof_style = Style::default()
        .fg(theme.status_suffix)
        .add_modifier(Modifier::DIM);
    if reached_end && display_lines.len() < viewport_h && !view.streaming {
        if !view.eof_in_content {
            display_lines.push(Line::from(Span::styled("[EOF]", eof_style)));
        }
        while display_lines.len() < viewport_h {
            display_lines.push(Line::from(Span::styled("~", eof_style)));
        }
    }

    // Wrap is handled by `wrap_line` above; ratatui's Paragraph::wrap
    // is *not* used because it hard-breaks unbreakable "words" mid-
    // character and continuation rows wouldn't carry the gutter.
    // Yank / save / search operate on `view.lines` so they always
    // see the untruncated source regardless of wrap state.
    let paragraph = Paragraph::new(display_lines);
    frame.render_widget(paragraph, content_area);
}

fn render_multi_column(
    frame: &mut Frame,
    content_area: Rect,
    view: &PagerView,
    theme: &Theme,
    ncols: usize,
    chunks: &[(usize, usize)],
) {
    let viewport_h = content_area.height as usize;
    let scroll = view.scroll;
    let content_end = view.lines.len();
    // Divide available width evenly (minus gaps between columns).
    let total_gap = COL_GAP * (ncols as u16).saturating_sub(1);
    let col_w = content_area.width.saturating_sub(total_gap) / ncols as u16;

    let eof_style = Style::default()
        .fg(theme.status_suffix)
        .add_modifier(Modifier::DIM);

    // Static partition: content-to-column mapping is fixed (doesn't shift
    // as the user scrolls). Each column then applies the scroll offset
    // independently within its own chunk. The partition is computed once in
    // `render` and shared with the position indicator (passed in as `chunks`).
    for (col, &(chunk_start, chunk_end)) in chunks.iter().enumerate() {
        let chunk_len = chunk_end - chunk_start;
        let local_scroll = scroll.min(chunk_len);
        let col_start = chunk_start + local_scroll;
        let col_end = (col_start + viewport_h).min(chunk_end);
        let x = content_area.x + (col as u16) * (col_w + COL_GAP);
        let col_rect = Rect {
            x,
            y: content_area.y,
            width: col_w,
            height: content_area.height,
        };

        let mut display_lines: Vec<Line<'static>> = if col_start < chunk_end {
            view.lines
                .range(col_start..col_end)
                .enumerate()
                .map(|(i, line)| {
                    let abs_idx = col_start + i;
                    let hits = view.hits_drawn(abs_idx, 0..text_len(line));
                    let hits = hits.as_deref();
                    let styled = styled_line_for_render(line, hits, view, abs_idx, theme);
                    mark_hidden(line, styled, theme)
                })
                .collect()
        } else {
            Vec::new()
        };

        // Pad with tilde markers when this column has fewer lines than the
        // viewport. Only mark [EOF] on the last column — per-column EOFs
        // would wrongly imply the overall document ended early.
        if display_lines.len() < viewport_h && !view.streaming {
            let is_last_col = col + 1 == ncols;
            if is_last_col && col_start < content_end && !view.eof_in_content {
                display_lines.push(Line::from(Span::styled("[EOF]", eof_style)));
            }
            while display_lines.len() < viewport_h {
                display_lines.push(Line::from(Span::styled("~", eof_style)));
            }
        }

        let paragraph = Paragraph::new(display_lines);
        frame.render_widget(paragraph, col_rect);

        // Draw a thin separator between columns.
        if col + 1 < ncols {
            let sep_x = x + col_w;
            let sep_style = Style::default()
                .fg(theme.status_suffix)
                .add_modifier(Modifier::DIM);
            // `cell_mut`, not `set_string`: a rule past the buffer's edge is
            // skipped, where `set_string` panics (#1874).
            let buf = frame.buffer_mut();
            for y in content_area.top()..content_area.bottom() {
                if let Some(cell) = buf.cell_mut((sep_x, y)) {
                    cell.set_symbol("│").set_style(sep_style);
                }
            }
        }
    }
}

/// A line selection's two tones: brighter on the cursor row, dim on the rest.
/// Mono underlines the cursor row.
const fn line_sel_mark(cursor: usize, abs_idx: usize, theme: &Theme) -> (Color, Modifier) {
    if abs_idx == cursor {
        (theme.cursor_bg, theme.mono_underline())
    } else {
        (theme.cursor_bg_dim, Modifier::empty())
    }
}

/// Every span of `line` marked with `bg` ([`Theme::mark`]) and `modifier`.
fn mark_row(line: Line<'static>, bg: Color, modifier: Modifier, theme: &Theme) -> Line<'static> {
    Line::from(
        line.spans
            .into_iter()
            .map(|s| Span::styled(s.content, theme.mark(s.style, bg).add_modifier(modifier)))
            .collect::<Vec<_>>(),
    )
}

/// What a *whole-line* selection paints across `abs_idx`, or `None` when
/// the row isn't line-selected. Line visual (`V`) and line placement take whole
/// rows, so the bg has to reach the full width — charwise and block are
/// column-bounded and never fill. Placement is painted after visual, so it wins
/// where both could name the row.
fn line_fill(view: &PagerView, abs_idx: usize, theme: &Theme) -> Option<(Color, Modifier)> {
    if let Some(p) = view.placement
        && p.row == abs_idx
        && p.kind == VisualKind::Line
    {
        return Some((theme.cursor_bg, theme.mono_underline()));
    }
    let sel = view.visual?;
    if sel.kind != VisualKind::Line {
        return None;
    }
    let (lo, hi) = sel.range();
    (lo..=hi)
        .contains(&abs_idx)
        .then(|| line_sel_mark(sel.cursor, abs_idx, theme))
}

/// Extend a row with `style`d blank cells so a whole-line selection spans
/// the content width. Painting only the existing spans left a blank line with
/// no highlight at all and a short line highlighted just to its last glyph, so
/// a `V` range read as a ragged column instead of a block (#120).
fn pad_row_to_width(line: Line<'static>, width: usize, style: Style) -> Line<'static> {
    let pad = width.saturating_sub(line_display_width(&line));
    if pad == 0 {
        return line;
    }
    let mut spans = line.spans;
    spans.push(Span::styled(" ".repeat(pad), style));
    Line::from(spans)
}

/// Visual selection: paint a muted background across the
/// selected region so the user can see what `y` will yank.
/// - Line mode (`V`): whole rows in `[lo..=hi]`. Cursor row
///   gets the brighter cursor_bg, others cursor_bg_dim.
/// - Block mode (`^v`): only the rectangular slice
///   `[lo_col..=hi_col]` of each row in `[lo..=hi]` is
///   highlighted, painted character-by-character. The cursor
///   *cell* (cursor_line, cursor_col) gets the brighter bg.
///
/// A tab that a selection starts or ends in is painted whole, as it is copied.
/// `tabs` are the columns of the line's.
///
/// Applied before the picker-cursor branch so visual mode wins
/// when both would coincide.
fn paint_visual_selection(
    mut styled: Line<'static>,
    tabs: &[Range<usize>],
    sel: super::VisualSelection,
    abs_idx: usize,
    above: usize,
    theme: &Theme,
) -> Line<'static> {
    let (lo, hi) = sel.range();
    if (lo..=hi).contains(&abs_idx) {
        match sel.kind {
            VisualKind::Line => {
                // Only the glyphs the row actually has; `render_single_column`
                // pads the rest of the width to the same bg.
                let (bg, modifier) = line_sel_mark(sel.cursor, abs_idx, theme);
                styled = mark_row(styled, bg, modifier, theme);
            }
            VisualKind::Block => {
                let (lo_col, hi_col) = sel.col_range();
                // All of an emoji an edge is in, as a copy takes.
                let plain = line_plain_text(&styled);
                let (lo_col, hi_col) = (
                    hidden::cell_start(&plain, lo_col),
                    hidden::cell_end(&plain, hi_col),
                );
                let (lo_col, hi_col) = whole(tabs, lo_col, hi_col);
                let cursor = (abs_idx == sel.cursor).then(|| cell_of(&plain, sel.cursor_col));
                styled = paint_block_selection(&styled, lo_col, hi_col, cursor, theme);
            }
            // Charwise: same painter as Block, but the column bounds are
            // per-row rather than a shared rectangle — first row from its
            // start column to end-of-line, interior rows whole, last row up
            // to its end column.
            VisualKind::Char => {
                let ((s_line, s_col), (e_line, e_col)) = sel.char_endpoints();
                // The start of what is drawn where it starts.
                let from = if abs_idx == s_line {
                    hidden::cell_start(&line_plain_text(&styled), s_col.saturating_sub(above))
                } else {
                    0
                };
                // The end of what is drawn there, in the part of the line that is.
                let to = if abs_idx == e_line {
                    let Some(e_col) = e_col.checked_sub(above) else {
                        return styled;
                    };
                    hidden::cell_end(&line_plain_text(&styled), e_col)
                } else {
                    usize::MAX
                };
                let (from, to) = whole(tabs, from, to);
                let cursor = if abs_idx == sel.cursor {
                    let plain = line_plain_text(&styled);
                    (sel.cursor_col.checked_sub(above)).map(|col| cell_of(&plain, col))
                } else {
                    None
                };
                styled = paint_block_selection(&styled, from, to, cursor, theme);
            }
        }
    }
    styled
}

/// Apply match-highlight + picker-cursor styling to a source line.
/// Extracted from `render_single_column` so wrap can re-use it
/// (styling decisions happen before the visual split). `tabs` are the columns
/// of its tabs, which are laid out already, and `hits` what a search found in
/// it ([`PagerView::hits_drawn`]).
fn apply_row_styling(
    line: &Line<'static>,
    tabs: &[Range<usize>],
    hits: Option<&[Shown]>,
    view: &PagerView,
    abs_idx: usize,
    theme: &Theme,
) -> Line<'static> {
    #[cfg(test)]
    super::layout::text_read::copied(line);
    let mut styled = styled_line_for_render(line, hits, view, abs_idx, theme);
    // The columns of the line above the screen, which a selection's count too.
    let above = view.starts_at(abs_idx).1;
    if let Some(sel) = view.visual {
        styled = paint_visual_selection(styled, tabs, sel, abs_idx, above, theme);
    }
    // Placement cursor: where the anchor will land when the user
    // commits with `^v` / `V`. Block placement (`^v`) shows a single
    // reverse-video cell at (row, col) since the column matters; Line
    // placement (the first `V` of the double-tap arm) highlights the
    // whole candidate row so it previews exactly which line the line
    // selection will start on.
    if let Some(p) = view.placement
        && p.row == abs_idx
    {
        match (p.kind, p.col.checked_sub(above)) {
            (VisualKind::Line, _) => {
                styled = mark_row(styled, theme.cursor_bg, theme.mono_underline(), theme);
            }
            // `Char` never reaches placement — it is produced by a mouse drag,
            // which anchors on the press instead of pre-positioning. Grouped with
            // Block so the match stays exhaustive without an unreachable arm.
            (VisualKind::Block | VisualKind::Char, Some(col)) => {
                // Re-style only the cursor cell so the rest of the row keeps
                // its syntax-highlight / search styling while the user
                // positions the placement anchor.
                // Mono marks it over what the row has there, a search hit's
                // mark included.
                let cursor_style = if theme.mono {
                    theme.mark(style_at(&styled, col), theme.cursor_bg)
                } else {
                    Style::default()
                        .bg(theme.cursor_bg)
                        .fg(theme.cursor_fg)
                        .add_modifier(Modifier::REVERSED)
                }
                .add_modifier(Modifier::BOLD);
                styled = restyle_cursor_cell(&styled, col, cursor_style);
            }
            // The cell is above the screen.
            (_, None) => {}
        }
    }

    if view.picker_cursor == Some(abs_idx) {
        if let Some((col, vi_mode)) = view.picker_edit_cursor {
            // History editor: the whole selected row reads as solid cursor
            // colours (like the non-edit picker row below); the edit cell on
            // top gets a reverse/underline cue for normal/insert mode.
            let row_style = Style::default().bg(theme.cursor_bg).fg(theme.cursor_fg);
            let solid = Line::from(
                styled
                    .spans
                    .iter()
                    .map(|s| Span::styled(s.content.clone(), row_style))
                    .collect::<Vec<_>>(),
            );
            let cursor_style = if vi_mode == crate::ui::line_edit::Mode::Normal {
                row_style.add_modifier(Modifier::REVERSED)
            } else {
                row_style.add_modifier(Modifier::UNDERLINED)
            };
            styled = restyle_cursor_cell(&solid, column(tabs, col), cursor_style);
        } else {
            // Mono parts it from the rows a search marked.
            let modifier = if view.is_searched() {
                Modifier::BOLD.union(theme.mono_underline())
            } else {
                Modifier::BOLD
            };
            styled = Line::from(
                styled
                    .spans
                    .into_iter()
                    .map(|s| {
                        Span::styled(
                            s.content,
                            s.style
                                .bg(theme.cursor_bg)
                                .fg(theme.cursor_fg)
                                .add_modifier(modifier),
                        )
                    })
                    .collect::<Vec<_>>(),
            );
        }
    }
    styled
}

/// The style of the character at char index `col`, or none past the end.
fn style_at(line: &Line<'static>, col: usize) -> Style {
    line.spans
        .iter()
        .flat_map(|s| s.content.chars().map(|_| s.style))
        .nth(col)
        .unwrap_or_default()
}

/// Re-style a single character cell at char index `col` within a styled
/// line, leaving every other cell's styling untouched: the cursor cell gets
/// `cursor_style`, all other cells keep their original span style. If `col`
/// is at or past end-of-line, a synthetic space cell (styled `cursor_style`)
/// is appended — matching how a vi cursor sits past the last char.
///
/// Char-indexed (Unicode scalars), matching the placement / history-editor
/// cursor-column convention. Adjacent same-style chars coalesce into one
/// span so we don't explode the renderer with a span per char. The line's
/// own (line-level) style is preserved.
fn restyle_cursor_cell(line: &Line<'static>, col: usize, cursor_style: Style) -> Line<'static> {
    let mut new_spans: Vec<Span<'static>> = Vec::new();
    let mut current_text = String::new();
    let mut current_style: Option<Style> = None;
    let mut idx = 0usize;
    let mut placed = false;

    let mut push = |text: &mut String, style: &mut Option<Style>, next: Style| {
        if Some(next) != *style {
            if !text.is_empty() {
                new_spans.push(Span::styled(
                    std::mem::take(text),
                    style.unwrap_or_default(),
                ));
            }
            *style = Some(next);
        }
    };

    for span in &line.spans {
        for ch in span.content.chars() {
            let style = if idx == col {
                placed = true;
                cursor_style
            } else {
                span.style
            };
            push(&mut current_text, &mut current_style, style);
            current_text.push(ch);
            idx += 1;
        }
    }
    if !current_text.is_empty() {
        new_spans.push(Span::styled(
            current_text,
            current_style.unwrap_or_default(),
        ));
    }
    // Cursor parked at or past end-of-line: append a single styled space so
    // it's still visible.
    if !placed {
        new_spans.push(Span::styled(" ".to_string(), cursor_style));
    }

    let mut out = Line::from(new_spans);
    out.style = line.style;
    out
}

/// The first and last characters of what is drawn in the cell character `col`
/// of `plain` is in: all of an emoji of several.
fn cell_of(plain: &str, col: usize) -> (usize, usize) {
    (hidden::cell_start(plain, col), hidden::cell_end(plain, col))
}

/// Paint a block-selection rectangle's row contribution onto a
/// styled line: chars in `[lo_col..=hi_col]` get the dim cursor
/// background over their existing style ([`Theme::mark`]); the
/// `cursor` characters, from and to, the cell the cursor is on, get
/// `cursor_bg` over that so it reads like vi's "I'm here" cell, underlined in
/// mono. Char index is character-
/// based (Unicode scalars), not display-width, so wide-glyph
/// (CJK / emoji) counts as 1 — same convention vim uses for
/// block mode.
///
/// Adjacent characters with identical styles merge into a
/// single span so we don't explode the renderer with one span
/// per char.
fn paint_block_selection(
    line: &Line<'static>,
    lo_col: usize,
    hi_col: usize,
    cursor: Option<(usize, usize)>,
    theme: &Theme,
) -> Line<'static> {
    let mut new_spans: Vec<Span<'static>> = Vec::new();
    let mut current_text = String::new();
    let mut current_style: Option<Style> = None;
    let mut col = 0usize;

    for span in &line.spans {
        for ch in span.content.chars() {
            let in_sel = col >= lo_col && col <= hi_col;
            let style = if in_sel {
                let selected = theme.mark(span.style, theme.cursor_bg_dim);
                if cursor.is_some_and(|(from, to)| (from..=to).contains(&col)) {
                    theme
                        .mark(selected, theme.cursor_bg)
                        .add_modifier(theme.mono_underline())
                } else {
                    selected
                }
            } else {
                span.style
            };
            if Some(style) != current_style {
                if !current_text.is_empty() {
                    new_spans.push(Span::styled(
                        std::mem::take(&mut current_text),
                        current_style.unwrap_or_default(),
                    ));
                }
                current_style = Some(style);
            }
            current_text.push(ch);
            col += 1;
        }
    }
    if !current_text.is_empty() {
        new_spans.push(Span::styled(
            current_text,
            current_style.unwrap_or_default(),
        ));
    }
    Line::from(new_spans)
}

/// Apply match highlighting to a line when a search is active. The
/// current match gets the cursor-bg colour for max pop; other matches get
/// a softer bg tint. In a picker the cursor's row is the one in the cursor's
/// colour, so every match there takes the softer tint.
fn styled_line_for_render(
    line: &Line<'static>,
    hits: Option<&[Shown]>,
    view: &PagerView,
    idx: usize,
    theme: &Theme,
) -> Line<'static> {
    let (is_match, is_current) = view.match_state(idx);
    let is_current = is_current && view.picker_cursor.is_none();
    if !is_match {
        return line.clone();
    }
    let marked = |style: Style, is_current: bool| {
        if is_current {
            let modifier = Modifier::BOLD | theme.mono_underline();
            theme.mark(style, theme.cursor_bg).add_modifier(modifier)
        } else {
            theme.mark(style, theme.other)
        }
    };
    // In a long line, which can fill the screen, the text found is marked.
    if let Some(hits) = hits {
        return mark_hits(line, hits, marked);
    }
    // Another line with a hit is marked across every span, keeping their
    // colours, so the whole row reads as "a hit".
    let spans = line
        .spans
        .iter()
        .map(|s| Span::styled(s.content.clone(), marked(s.style, is_current)))
        .collect::<Vec<_>>();
    Line::from(spans)
}

/// `line` with the text at each of `hits` in the style `marked` makes of its
/// own.
fn mark_hits(
    line: &Line<'static>,
    hits: &[Shown],
    marked: impl Fn(Style, bool) -> Style,
) -> Line<'static> {
    let mut spans = Vec::new();
    let mut start = 0;
    let mut hits = hits.iter().peekable();
    for span in &line.spans {
        let end = start + span.content.len();
        let mut at = start;
        while at < end {
            while hits.next_if(|((_, to), _)| *to <= at).is_some() {}
            let (to, style) = match hits.peek() {
                Some(((hit, to), current)) if *hit <= at => (*to, marked(span.style, *current)),
                Some(((hit, _), _)) => (*hit, span.style),
                None => (end, span.style),
            };
            // The hits can be of an earlier text of this line, as a loading
            // screen's are at its next frame, and end inside a cluster, which in
            // two parts loses its accent.
            let to = span.content.ceil_char_boundary(to.min(end) - start);
            let to = start + cluster_edge(&span.content, to, true);
            let text = span.content[at - start..to - start].to_string();
            spans.push(Span::styled(text, style));
            at = to;
        }
        start = end;
    }
    Line::from(spans)
}

/// `styled`, a row of the view's `line` with its selection and hits painted,
/// with the characters no one would see marked ([`hidden`]). They are looked
/// for in `line`, since painting can part an emoji from its joiner.
fn mark_hidden(line: &Line<'static>, styled: Line<'static>, theme: &Theme) -> Line<'static> {
    let marks = hidden::in_line(line);
    if marks.is_empty() {
        return styled;
    }
    hidden::mark_line(&styled, &marks, theme.pick)
}

/// Vim-style whitespace substitution. Applied per span to keep existing
/// colours. Tabs are laid out before this runs, so only the remaining cues are
/// handled here. Visual cues:
///   `·`  trailing space
///   `^M` carriage return at the line's end; one inside it is marked already
///   `$`  end-of-line (non-empty lines only — blank lines are obviously blank)
fn apply_whitespace_markers(line: &Line<'static>, theme: &Theme) -> Line<'static> {
    // Warm amber-ish so markers are visible against dark backgrounds
    // without fighting the content. Uses the pick colour (amber) dimmed.
    let ws_style = Style::default().fg(theme.pick).add_modifier(Modifier::DIM);

    // Check if the whole line is empty / whitespace-only.
    let plain = line_plain_text(line);
    if plain.trim().is_empty() {
        // Don't clutter blank lines with `$`.
        return line.clone();
    }

    let mut out: Vec<Span<'static>> = Vec::new();
    for span in &line.spans {
        let text: &str = &span.content;
        let mut segment = String::new();
        for ch in text.chars() {
            match ch {
                '\r' => {
                    if !segment.is_empty() {
                        out.push(Span::styled(std::mem::take(&mut segment), span.style));
                    }
                    out.push(Span::styled("^M", ws_style));
                }
                _ => segment.push(ch),
            }
        }
        if !segment.is_empty() {
            out.push(Span::styled(segment, span.style));
        }
    }

    // Replace trailing spaces with `·` for visibility.
    if let Some(last) = out.last_mut() {
        let content: &str = &last.content;
        if content.ends_with(' ') {
            let trimmed = content.trim_end();
            // Trailing spaces are always ASCII, so byte len == display width.
            let trailing_count = content.len() - trimmed.len();
            let style = last.style;
            *last = Span::styled(trimmed.to_string(), style);
            let dots: String = "·".repeat(trailing_count);
            out.push(Span::styled(dots, ws_style));
        }
    }

    out.push(Span::styled("$", ws_style));
    Line::from(out)
}

#[cfg(test)]
mod tests {
    use super::restyle_cursor_cell;
    use ratatui::style::{Color, Style};
    use ratatui::text::{Line, Span};

    /// Flatten a styled line into `(text, fg)` runs for assertion.
    fn runs(line: &Line<'static>) -> Vec<(String, Option<Color>)> {
        line.spans
            .iter()
            .map(|s| (s.content.to_string(), s.style.fg))
            .collect()
    }

    fn two_color_line() -> Line<'static> {
        // "ab" red, "cd" blue.
        Line::from(vec![
            Span::styled("ab", Style::default().fg(Color::Red)),
            Span::styled("cd", Style::default().fg(Color::Blue)),
        ])
    }

    #[test]
    fn restyle_cursor_cell_preserves_other_cells_styling() {
        let line = two_color_line();
        let cursor = Style::default().fg(Color::Yellow);
        // Cursor on 'c' (col 2): 'a','b' stay red, 'c' becomes the cursor
        // style, 'd' stays blue — syntax highlight is NOT flattened.
        let out = restyle_cursor_cell(&line, 2, cursor);
        assert_eq!(
            runs(&out),
            vec![
                ("ab".into(), Some(Color::Red)),
                ("c".into(), Some(Color::Yellow)),
                ("d".into(), Some(Color::Blue)),
            ]
        );
    }

    #[test]
    fn restyle_cursor_cell_at_start_splits_first_span() {
        let line = two_color_line();
        let cursor = Style::default().fg(Color::Yellow);
        let out = restyle_cursor_cell(&line, 0, cursor);
        assert_eq!(
            runs(&out),
            vec![
                ("a".into(), Some(Color::Yellow)),
                ("b".into(), Some(Color::Red)),
                ("cd".into(), Some(Color::Blue)),
            ]
        );
    }

    #[test]
    fn restyle_cursor_cell_past_end_appends_styled_space() {
        let line = two_color_line();
        let cursor = Style::default().fg(Color::Yellow);
        // col == len: original runs intact, plus a trailing cursor space.
        let out = restyle_cursor_cell(&line, 4, cursor);
        assert_eq!(
            runs(&out),
            vec![
                ("ab".into(), Some(Color::Red)),
                ("cd".into(), Some(Color::Blue)),
                (" ".into(), Some(Color::Yellow)),
            ]
        );
    }
}
