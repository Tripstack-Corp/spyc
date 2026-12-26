//! Pure geometry + text helpers: centred/fit rects and body widths, line
//! wrapping + multi-column partitioning, visual-row counting, word-motion
//! boundaries. Split from `pager` verbatim.

use ratatui::{
    layout::Rect,
    style::Color,
    text::{Line, Span},
};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

use super::{Mount, PagerView};
use crate::ui::hidden;

/// Flatten styled spans back to plain text (for case-insensitive matching).
pub(super) fn line_plain_text(line: &Line) -> String {
    line.spans.iter().map(|s| s.content.as_ref()).collect()
}

/// Terminal columns a rendered row occupies. Summed per grapheme cluster, the
/// same way `wrap_line_capped` budgets, so padding and wrap agree on where a row
/// ends — summing per *char* instead disagrees with the renderer on any cluster
/// whose width isn't its chars' sum (a U+FE0F pair, a ZWJ emoji).
pub(super) fn line_display_width(line: &Line) -> usize {
    line.spans
        .iter()
        .flat_map(|s| s.content.graphemes(true))
        .map(UnicodeWidthStr::width)
        .sum()
}

/// Centred pager occupies this percent of the terminal width.
/// Exposed so callers (help content generation) can compute the same
/// column width the pager will actually render at.
pub(super) const CENTERED_W_PCT: u16 = 90;

/// Gap (in cells) between columns in multi-column mode.
pub(super) const COL_GAP: u16 = 2;

/// Column width a centred pager will use for `ncols` columns at the
/// given terminal width. Mirrors the render-path math: centred rect
/// → minus 2 for block borders → divided evenly across columns.
#[must_use]
pub const fn centered_col_width(term_w: u16, ncols: u16) -> u16 {
    let body_w = centered_body_width(term_w);
    let ncols = if ncols < 1 { 1 } else { ncols };
    let gaps = COL_GAP * ncols.saturating_sub(1);
    body_w.saturating_sub(gaps) / ncols
}

/// Body width inside the centred pager (useful for deciding how many
/// columns actually fit before calling `centered_col_width`).
#[must_use]
pub const fn centered_body_width(term_w: u16) -> u16 {
    // Compute in u32: `term_w * 90` overflows u16 for terminals wider than
    // 728 columns (panic in debug, silent wrap in release). The result is
    // always ≤ 0.9·u16::MAX, so the cast back to u16 never truncates.
    ((term_w as u32 * CENTERED_W_PCT as u32 / 100) as u16).saturating_sub(2)
}

/// Vi `w`-style word class: alphanumeric + `_`. Whitespace and
/// punctuation each form their own class — a transition between
/// any two of {word, punct, whitespace} counts as a word
/// boundary for forward/backward motion.
pub(super) fn word_class(c: char) -> u8 {
    if c.is_whitespace() {
        0
    } else if c.is_alphanumeric() || c == '_' {
        1
    } else {
        2
    }
}

/// Index of the next word-start char strictly after `col` in
/// `chars`. Returns `None` when no such position exists.
/// Mirrors vim's `w` motion within a single line: skip the rest
/// of the current word, then any whitespace, land on the first
/// non-whitespace character.
pub(super) fn next_word_start(chars: &[char], col: usize) -> Option<usize> {
    if col >= chars.len() {
        return None;
    }
    let start_class = word_class(chars[col]);
    let mut i = col + 1;
    // Skip the rest of the current run (same class as the start).
    while i < chars.len() && word_class(chars[i]) == start_class && start_class != 0 {
        i += 1;
    }
    // Skip whitespace.
    while i < chars.len() && word_class(chars[i]) == 0 {
        i += 1;
    }
    if i < chars.len() { Some(i) } else { None }
}

/// Index of the previous word-start char strictly before `col` in
/// `chars`. Returns `None` when the cursor is already at the
/// first word of the line.
pub(super) fn prev_word_start(chars: &[char], col: usize) -> Option<usize> {
    if col == 0 {
        return None;
    }
    let mut i = col.saturating_sub(1);
    // Skip whitespace backwards.
    while i > 0 && word_class(chars[i]) == 0 {
        i -= 1;
    }
    if word_class(chars[i]) == 0 {
        return None;
    }
    // Walk back to the start of the current run.
    let cur_class = word_class(chars[i]);
    while i > 0 && word_class(chars[i - 1]) == cur_class {
        i -= 1;
    }
    Some(i)
}

/// Count the number of visual rows `line` will occupy when wrapped
/// at `width`. Mirrors `wrap_line`'s greedy hard-break policy
/// **exactly** (cells filled left-to-right; a char that would overflow
/// the current row starts a new one — wasting the leftover cells), but
/// doesn't allocate — used by `scroll_max` on every keystroke.
///
/// A simple `total_width.div_ceil(width)` *underestimates*: it assumes
/// perfect packing, but a wide (CJK / emoji, 2-cell) char that doesn't
/// fit the 1 cell left at a row's end is pushed whole to the next row,
/// so the real row count is higher. That undercount made `scroll_max`
/// clamp short of the true bottom on wide-char content with wrap on.
///
/// A hidden character counts as the columns of its mark (`ui::hidden`), which
/// are cut across rows as text is.
///
/// Empty lines render as one visual row (a blank line); this matches the
/// renderer. `width == 0` yields one row to match `wrap_line`'s
/// short-circuit. A char wider than `width` is forced onto a row by
/// itself (matching `wrap_line`'s "force at least one char" guard), so a
/// row is never left empty.
pub(super) fn visual_rows(line: &Line<'static>, width: usize, tab_width: usize) -> usize {
    if width == 0 {
        return 1;
    }
    let marks = hidden::in_line(line);
    if marks.is_empty() {
        return drawn_rows(line, width, tab_width);
    }
    let marked = hidden::mark_line(line, &marks, Color::Reset);
    drawn_rows(&marked, width, tab_width)
}

/// [`visual_rows`] of a line whose hidden characters are marks already.
fn drawn_rows(line: &Line<'_>, width: usize, tab_width: usize) -> usize {
    let mut rows = 1usize;
    let mut col = 0usize;
    // Per grapheme cluster, matching `wrap_line_capped`'s advance exactly — a
    // char-by-char count here would disagree with the renderer on clusters whose
    // width isn't their chars' sum (a U+FE0F pair, a ZWJ emoji), which is the
    // undercount this function exists to avoid.
    // (A tab is a Control, so it is always its own cluster — GB4/GB5.)
    for g in line.spans.iter().flat_map(|s| s.content.graphemes(true)) {
        // A tab expands to `tab_width` width-1 cells (see `expand_tabs`), and
        // those cells can break across rows like any spaces — count it that way
        // so the scroll-clamp math matches the rendered (expanded) line.
        if g == "\t" {
            for _ in 0..tab_width.max(1) {
                if col > 0 && col + 1 > width {
                    rows += 1;
                    col = 1;
                } else {
                    col += 1;
                }
            }
            continue;
        }
        let w = g.width();
        if w == 0 {
            continue; // zero-width (combining marks, controls): no advance
        }
        // Break only when the current row already holds content — an
        // overflowing char on an *empty* row is forced onto it (you can't
        // split a glyph), exactly as `wrap_line` does.
        if col > 0 && col + w > width {
            rows += 1;
            col = w;
        } else {
            col += w;
        }
    }
    rows
}

/// The character of `line` drawn at column `col` of its visual row `row`, by
/// index, with rows cut at `width` as [`wrap_line_capped`] cuts them, or never
/// when it is `None`. A tab and a hidden character's mark are each the one
/// character all their columns stand for. Past the end of the row it is the
/// row's last.
pub(super) fn char_at(
    line: &Line<'_>,
    width: Option<usize>,
    tab_width: usize,
    (row, col): (usize, usize),
) -> usize {
    let text = line_plain_text(line);
    let (mut at_row, mut at_col) = (0usize, 0usize);
    let (mut first, mut last) = (0usize, 0usize);
    for cluster in text.graphemes(true) {
        let cells = if cluster == "\t" {
            vec![(0, 1); tab_width.max(1)]
        } else {
            hidden::cells(cluster)
        };
        for (i, w) in cells.into_iter().filter(|(_, w)| *w > 0) {
            if at_col > 0 && width.is_some_and(|width| at_col + w > width) {
                at_row += 1;
                at_col = 0;
            }
            if at_row > row {
                return last;
            }
            last = first + i;
            if at_row == row && col < at_col + w {
                return last;
            }
            at_col += w;
        }
        first += cluster.chars().count();
    }
    first.saturating_sub(1)
}

/// Split a styled line into 1+ visual rows, each at most `width`
/// columns wide. Hard-break at width if no whitespace boundary is
/// nearby (paths, long single tokens). Preserves per-span styling
/// across the break by splitting the span at the chosen byte
/// offset. Width is in unicode display columns, so wide CJK
/// characters and emoji count as 2 — same units ratatui uses for
/// layout.
#[cfg(test)]
pub(super) fn wrap_line(line: &Line<'static>, width: usize) -> Vec<Line<'static>> {
    wrap_line_capped(line, width, usize::MAX)
}

/// Like [`wrap_line`] but stops after producing `max_rows` visual rows.
/// The renderer only paints `viewport_h` rows, yet a single very long
/// logical line was wrapped into its *entire* expansion (possibly
/// hundreds of pieces) every frame — allocation churn proportional to the
/// longest line, not the viewport. Capping the work to the rows that will
/// actually be shown bounds it to the viewport. `max_rows == usize::MAX`
/// reproduces [`wrap_line`] byte-for-byte (the guards never fire).
pub(super) fn wrap_line_capped(
    line: &Line<'static>,
    width: usize,
    max_rows: usize,
) -> Vec<Line<'static>> {
    if width == 0 {
        return vec![line.clone()];
    }
    let mut pieces: Vec<Vec<Span<'static>>> = vec![Vec::new()];
    let mut current_w = 0usize;
    'outer: for span in &line.spans {
        let mut rest: &str = span.content.as_ref();
        while !rest.is_empty() {
            let remaining = width.saturating_sub(current_w);
            if remaining == 0 {
                // About to start another visual row — stop if we already
                // have all the rows the caller asked for.
                if pieces.len() >= max_rows {
                    break 'outer;
                }
                pieces.push(Vec::new());
                current_w = 0;
                continue;
            }
            let mut consumed_bytes = 0usize;
            let mut visual = 0usize;
            for (idx, g) in rest.grapheme_indices(true) {
                let w = g.width();
                if visual + w > remaining {
                    break;
                }
                consumed_bytes = idx + g.len();
                visual += w;
            }
            // Force one cluster onto an empty row even if it's wider than
            // the row (tiny pager boxes shouldn't infinite loop on a 2-col
            // emoji in a 1-col viewport). On a row with something in it, it
            // starts the next one, as `drawn_rows` counts it.
            if consumed_bytes == 0
                && current_w == 0
                && let Some(first) = rest.graphemes(true).next()
            {
                consumed_bytes = first.len();
                visual = first.width().max(1);
            }
            let chunk = rest[..consumed_bytes].to_string();
            rest = &rest[consumed_bytes..];
            if !chunk.is_empty() {
                pieces
                    .last_mut()
                    .expect("pieces seeded with one element, never emptied")
                    .push(Span::styled(chunk, span.style));
                current_w += visual;
            }
            if !rest.is_empty() {
                if pieces.len() >= max_rows {
                    break 'outer;
                }
                pieces.push(Vec::new());
                current_w = 0;
            }
        }
    }
    // Drop trailing empty piece (from a span that exactly hit width
    // and started a new row that never got content).
    if pieces.last().is_some_and(Vec::is_empty) && pieces.len() > 1 {
        pieces.pop();
    }
    pieces.into_iter().map(Line::from).collect()
}

/// Partition lines into `ncols` chunks at section boundaries (blank lines),
/// targeting roughly equal chunk sizes. The partition is **static** — it
/// does not depend on the current scroll position. Callers apply the
/// user's scroll offset independently within each chunk so the content-
/// to-column mapping stays fixed as the user scrolls.
pub(super) fn partition_lines_static(lines: &[Line<'static>], ncols: usize) -> Vec<(usize, usize)> {
    let total = lines.len();
    if ncols <= 1 || total == 0 {
        return vec![(0, total)];
    }
    let target = total / ncols;
    let mut chunks = Vec::with_capacity(ncols);
    let mut cursor = 0usize;
    for c in 0..ncols {
        if c + 1 == ncols {
            chunks.push((cursor, total));
            break;
        }
        let ideal = cursor + target;
        // Search within a window ±(target/2) of the ideal break for the
        // closest blank line. Fall back to the ideal cut if no blank
        // exists in the window (rare: implies a single section >target).
        let window_lo = cursor + 1;
        let window_hi = (ideal + target / 2).min(total);
        let mut best = ideal.min(total);
        let mut best_dist = usize::MAX;
        for (i, line_or_end) in (window_lo..=window_hi).map(|idx| (idx, lines.get(idx))) {
            let is_break = line_or_end.is_none_or(is_blank_line);
            if !is_break {
                continue;
            }
            let dist = i.abs_diff(ideal);
            if dist < best_dist {
                best_dist = dist;
                best = i;
            }
        }
        chunks.push((cursor, best));
        cursor = best;
        while cursor < total && is_blank_line(&lines[cursor]) {
            cursor += 1;
        }
    }
    chunks
}

pub(super) fn is_blank_line(line: &Line<'static>) -> bool {
    line.spans.iter().all(|s| s.content.trim().is_empty())
}

/// Where the pager's outer block should draw, given the parent
/// `area` (whatever rect the caller hands to `render`) and the
/// view's `mount` / sizing flags.
///
/// - `Mount::Overlay` keeps the pre-v1.5 dispatch: full-width if
///   the user toggled it, fit-to-content for short summaries,
///   else the centred 90×92 % box.
/// - `Mount::TopPane` / `Mount::LowerPane` use `area` as-is — the
///   caller (App::render) passes the slot's rect directly so the
///   pager fills it without extra centring.
///
/// `full_width` and `fit_to_content` are deliberately ignored for
/// the pane mounts because the slot's rect already defines the
/// pager's footprint there. We could honour them later if a use
/// case demands it.
pub fn pager_inner_area(area: Rect, view: &PagerView) -> Rect {
    match view.mount {
        Mount::Overlay => {
            if view.full_width {
                area
            } else if view.fit_to_content {
                fit_height_rect(area, view)
            } else {
                centered_rect(area, CENTERED_W_PCT, 92)
            }
        }
        Mount::TopPane | Mount::LowerPane | Mount::RightPane => area,
    }
}

const fn centered_rect(area: Rect, percent_w: u16, percent_h: u16) -> Rect {
    // Widen to u32 for the percentage multiply: `area.width * percent_w`
    // overflows u16 past ~728 columns (and height past ~712 rows) — panic
    // in debug, silent wrap in release. Same overflow #359 fixed in
    // `centered_body_width`; this is the sibling it missed.
    let w = (area.width as u32 * percent_w as u32 / 100) as u16;
    let h = (area.height as u32 * percent_h as u32 / 100) as u16;
    let x = area.x + (area.width.saturating_sub(w)) / 2;
    let y = area.y + (area.height.saturating_sub(h)) / 2;
    Rect {
        x,
        y,
        width: w,
        height: h,
    }
}

/// Same x / y / width as the standard centred pager, but shrinks from
/// the bottom: height = the rows the content needs + borders + status row,
/// capped at the standard 92% height. Top edge stays where the user expects
/// (matching the regular pager origin); short summaries don't sit inside a
/// near-full-screen frame.
pub(super) fn fit_height_rect(area: Rect, view: &PagerView) -> Rect {
    const MIN_H: u16 = 5;

    let centered = centered_rect(area, CENTERED_W_PCT, 92);
    let need_h = fit_content_rows(centered.width, centered.height, view).saturating_add(3);
    let height = need_h.clamp(MIN_H.min(centered.height), centered.height);

    Rect {
        x: centered.x,
        y: centered.y,
        width: centered.width,
        height,
    }
}

/// Rows the content occupies at the fit-to-content box's width — VISUAL rows,
/// not logical lines, because one line wider than the body wraps to several and
/// a line-count height then hides the overflow inside an under-sized box (the
/// `L` long listing does this: its rows run past 200 columns).
///
/// `box_w` is the outer width; the body loses the two border columns and the
/// time and line-number gutters. Stops accumulating at `cap` — the caller clamps there
/// anyway, so the walk costs a screenful regardless of how long the content is.
fn fit_content_rows(box_w: u16, cap: u16, view: &PagerView) -> u16 {
    let logical = u16::try_from(view.lines.len()).unwrap_or(u16::MAX);
    if !view.wrap {
        return logical;
    }
    let (time_w, number_w) = view.gutter_widths(view.lines.len());
    let body_w = (box_w as usize)
        .saturating_sub(2)
        .saturating_sub(time_w + number_w);
    if body_w == 0 {
        return logical;
    }
    let cap = cap as usize;
    let mut rows = 0usize;
    for line in &view.lines {
        rows = rows.saturating_add(visual_rows(line, body_w, view.tab_width));
        if rows >= cap {
            break;
        }
    }
    u16::try_from(rows).unwrap_or(u16::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn centered_body_width_does_not_overflow_on_wide_terminals() {
        // `term_w * 90` overflows u16 past ~728 columns; the u32 widening
        // must keep it from panicking (debug) / wrapping (release).
        for term_w in [728u16, 729, 1000, 4096, u16::MAX] {
            let w = centered_body_width(term_w);
            assert!(w <= term_w, "body width {w} exceeds term width {term_w}");
        }
        // 100 * 90 / 100 - 2
        assert_eq!(centered_body_width(100), 88);
    }

    #[test]
    fn centered_col_width_does_not_overflow_on_wide_terminals() {
        // Same multiply, reached via centered_col_width — just must not panic.
        let _ = centered_col_width(u16::MAX, 3);
        assert!(centered_col_width(u16::MAX, 1) > 0);
    }

    #[test]
    fn centered_rect_does_not_overflow_on_large_areas() {
        // `area.width * percent_w` overflows u16 past ~728 cols (and height
        // past ~712 rows). The u32 widening must keep the centred rect
        // within its area on a very large terminal rather than panic/wrap.
        let area = Rect {
            x: 0,
            y: 0,
            width: u16::MAX,
            height: u16::MAX,
        };
        let r = centered_rect(area, CENTERED_W_PCT, 92);
        assert!(r.width <= area.width, "width {} > area", r.width);
        assert!(r.height <= area.height, "height {} > area", r.height);
        // Centred: a non-trivial inset on both axes (not zero, not full).
        assert!(r.x > 0 && r.y > 0, "rect not inset: {r:?}");
        // Sanity on a normal-size area: 100 * 90 / 100 = 90 wide.
        let small = Rect {
            x: 0,
            y: 0,
            width: 100,
            height: 100,
        };
        assert_eq!(centered_rect(small, CENTERED_W_PCT, 92).width, 90);
    }
}
