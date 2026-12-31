//! Pure geometry + text helpers: centred/fit rects and body widths, line
//! wrapping + multi-column partitioning, visual-row counting, word-motion
//! boundaries. Split from `pager` verbatim.

use std::borrow::Cow;
use std::collections::VecDeque;

use ratatui::{
    layout::Rect,
    style::{Color, Style},
    text::{Line, Span},
};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

use super::tabs::Tabs;
use super::tall::clusters;
use super::{HIDDEN, Mount, NOT_UTF8, PagerView};
use crate::ui::{display_width, hidden, status::truncate_middle};

/// How much text the pager has read, for the tests that hold a scroll step to
/// one screen of it: a grapheme cluster measured counts one, a line copied
/// counts its bytes.
#[cfg(test)]
pub(super) mod text_read {
    use std::cell::Cell;

    use ratatui::text::Line;

    thread_local! {
        static READ: Cell<usize> = const { Cell::new(0) };
    }

    pub fn add(n: usize) {
        READ.with(|r| r.set(r.get() + n));
    }

    pub fn copied(line: &Line<'_>) {
        add(line.spans.iter().map(|s| s.content.len()).sum());
    }

    /// What `f` reads.
    pub fn during(f: impl FnOnce()) -> usize {
        READ.with(|r| r.set(0));
        f();
        READ.with(Cell::get)
    }
}

/// Flatten styled spans back to plain text (for case-insensitive matching).
pub(super) fn line_plain_text(line: &Line) -> String {
    #[cfg(test)]
    text_read::copied(line);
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
/// doesn't allocate — used by `scroll_max` on every keystroke. It stops at
/// `cap` rows, so a line of a megabyte costs the screen it is measured for: the
/// answer is exact below `cap`, and `cap` or more says only "at least `cap`".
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
pub(super) fn visual_rows_capped(
    line: &Line<'static>,
    width: usize,
    tabs: Tabs,
    cap: usize,
) -> usize {
    rows_from(line, 0, width, tabs, cap)
}

/// [`visual_rows_capped`] of the part of `line` from byte `from` on, a row
/// starting there, whose tabs are `tabs`.
pub(super) fn rows_from(
    line: &Line<'static>,
    from: usize,
    width: usize,
    tabs: Tabs,
    cap: usize,
) -> usize {
    if width == 0 {
        return 1;
    }
    let (rows, stopped) = drawn_rows(line, from, width, tabs, cap, hidden::suspect);
    if !stopped {
        return rows;
    }
    // Few lines come here, and of one that does only what `cap` rows can show
    // is copied: a mark makes a line longer, never shorter.
    let part = shown_from(line, from, width, cap, tabs, false);
    let (part, _) = tabs.draw(&part, None);
    let marks = hidden::in_line(&part);
    let marked = hidden::mark_line(&part, &marks, Color::Reset);
    drawn_rows(&marked, 0, width, tabs, cap, |_| false).0
}

/// The rows of a line whose clusters are drawn as they are, from byte `from` up
/// to `cap`, and whether it stopped short of that at the first one that is a
/// `suspect`.
fn drawn_rows(
    line: &Line<'_>,
    from: usize,
    width: usize,
    tabs: Tabs,
    cap: usize,
    suspect: fn(&str) -> bool,
) -> (usize, bool) {
    let mut rows = 1usize;
    let mut col = 0usize;
    // The column a tab's stops are counted in, which no row starts again.
    let mut at = 0usize;
    // Per grapheme cluster, matching `wrap_line_capped`'s advance exactly — a
    // char-by-char count here would disagree with the renderer on clusters whose
    // width isn't their chars' sum (a U+FE0F pair, a ZWJ emoji), which is the
    // undercount this function exists to avoid.
    // (A tab is a Control, so it is always its own cluster — GB4/GB5.)
    for (_, g) in clusters(line, from) {
        if rows >= cap {
            break;
        }
        #[cfg(test)]
        text_read::add(1);
        if suspect(g) {
            return (rows, true);
        }
        // A tab is drawn as width-1 cells (`Tabs::draw`), which can break
        // across rows like any spaces — count it that way so the scroll-clamp
        // math matches the rendered line.
        if g == "\t" {
            let cells = tabs.cells(at);
            at += cells;
            for _ in 0..cells {
                if col > 0 && col + 1 > width {
                    rows += 1;
                    col = 1;
                } else {
                    col += 1;
                }
            }
            continue;
        }
        at += g.chars().count();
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
    (rows, false)
}

/// [`visual_rows_capped`] of the whole line.
#[cfg(test)]
pub(super) fn visual_rows(line: &Line<'static>, width: usize, tab_width: usize) -> usize {
    visual_rows_capped(line, width, tab_width.into(), usize::MAX)
}

/// The character of `line`, its tabs laid out ([`super::tabs`]), drawn at
/// column `col` of its visual row `row`, by index, with rows cut at `width` as
/// [`wrap_line_capped`] cuts them, or never when it is `None`. A hidden
/// character's mark is the one character all its columns stand for. Past the
/// end of the row it is the row's last. Rows and characters are counted from
/// byte `from`, and `tabs` are of the part from there on. It reads the line
/// from there to the character, and little more.
pub(super) fn char_at(
    line: &Line<'_>,
    from: usize,
    width: Option<usize>,
    tabs: Tabs,
    (row, col): (usize, usize),
) -> usize {
    // Bytes to look at first: a character of one for each cell on the way, and
    // a few after, which could belong to the last.
    let cells = width.unwrap_or(0).saturating_mul(row).saturating_add(col);
    let mut look = cells.saturating_add(8).max(64);
    loop {
        let (text, whole) = joined(line, from, look);
        #[cfg(test)]
        text_read::add(text.len());
        if let Some(at) = char_in(&text, whole, width, tabs, (row, col)) {
            return at;
        }
        look = look.saturating_mul(4);
    }
}

/// [`char_at`] in `text`, the start of its line or the `whole` of it: `None`
/// where more of the line could change the answer.
fn char_in(
    text: &str,
    whole: bool,
    width: Option<usize>,
    tabs: Tabs,
    (row, col): (usize, usize),
) -> Option<usize> {
    let (mut at_row, mut at_col) = (0usize, 0usize);
    let (mut first, mut last) = (0usize, 0usize);
    for (at, cluster) in text.grapheme_indices(true) {
        // What follows may belong to the last cluster.
        if !whole && at + cluster.len() == text.len() {
            return None;
        }
        let cells = if cluster == "\t" {
            (0..tabs.cells(first)).map(|cell| (cell, 1)).collect()
        } else {
            hidden::cells(cluster)
        };
        let chars = if cluster == "\t" {
            cells.len()
        } else {
            cluster.chars().count()
        };
        for (i, w) in cells.into_iter().filter(|(_, w)| *w > 0) {
            if at_col > 0 && width.is_some_and(|width| at_col + w > width) {
                at_row += 1;
                at_col = 0;
            }
            if at_row > row {
                return Some(last);
            }
            last = first + i;
            if at_row == row && col < at_col + w {
                return Some(last);
            }
            at_col += w;
        }
        first += chars;
    }
    whole.then_some(first.saturating_sub(1))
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

/// [`shown_from`] the start of `line`.
#[cfg(test)]
pub(super) fn shown_part<'a>(
    line: &'a Line<'static>,
    width: usize,
    rows: usize,
    tabs: Tabs,
    ends_in_text: bool,
) -> Cow<'a, Line<'static>> {
    shown_from(line, 0, width, rows, tabs, ends_in_text)
}

/// The part of `line` from byte `from` on, a row starting there and its tabs
/// `tabs`, that `rows` rows of `width` cells can show, or all of it: what the draw pass copies,
/// styles and wraps, so that a line of a megabyte costs the screen and not the
/// line.
///
/// It is drawn exactly as all of the line from there on would be, which holds
/// because
/// - it may be longer than what shows, never shorter ([`cells_at_least`]), and
///   is measured over its spans' text as one, since restyling joins spans of
///   one style and so the clusters that straddled them;
/// - whatever a line's end adds (the cell of a cursor past it, the `$` marker)
///   falls after `width * rows` cells, out of sight;
/// - `ends_in_text`, for the whitespace markers, takes it on to a cluster that
///   isn't whitespace, so spaces are marked as trailing only if they are.
pub(super) fn shown_from<'a>(
    line: &'a Line<'static>,
    from: usize,
    width: usize,
    rows: usize,
    tabs: Tabs,
    ends_in_text: bool,
) -> Cow<'a, Line<'static>> {
    let to_the_end = |len: usize| match from {
        0 => Cow::Borrowed(line),
        _ => Cow::Owned(line_part(line, from, from + len)),
    };
    let cells = width.saturating_mul(rows);
    // Bytes to look at first: enough for text of any script, in one go.
    let mut look = cells.saturating_mul(4).max(64);
    loop {
        let (text, whole) = joined(line, from, look);
        #[cfg(test)]
        text_read::add(text.len());
        // A line that is short in bytes is cheap as it is.
        if whole && text.len() <= cells {
            return to_the_end(text.len());
        }
        // Plain ASCII is a cell a byte, but for the last of it, which what
        // follows may combine with.
        let ascii = text.bytes().take_while(|b| (b' '..=b'~').contains(b));
        let ascii = ascii.count().saturating_sub(1).min(cells);
        let mut filled = ascii;
        let mut col = ascii;
        let mut in_text = !text[..ascii].ends_with(' ') && ascii > 0;
        for (at, g) in text[ascii..].grapheme_indices(true) {
            let tab = (g == "\t").then(|| tabs.cells(col));
            let takes = tab.unwrap_or_else(|| cells_at_least(g, width));
            if takes > 0 && filled >= cells && (in_text || !ends_in_text) {
                return Cow::Owned(line_part(line, from, from + ascii + at));
            }
            filled += takes;
            col += tab.unwrap_or_else(|| g.chars().count());
            in_text = !g.ends_with(char::is_whitespace);
        }
        if whole {
            return to_the_end(text.len());
        }
        look = look.saturating_mul(4);
    }
}

/// The text of `line`'s spans as one from byte `from` on, up to about `max`
/// bytes, and whether that is all of it.
fn joined(line: &Line<'_>, from: usize, max: usize) -> (String, bool) {
    let mut text = String::new();
    let mut skip = from;
    for span in &line.spans {
        let part = &span.content[skip.min(span.content.len())..];
        skip = skip.saturating_sub(span.content.len());
        let room = max - text.len();
        if part.len() > room {
            text.push_str(&part[..part.floor_char_boundary(room)]);
            return (text, false);
        }
        text.push_str(part);
    }
    (text, true)
}

/// The fewest cells cluster `g` takes on a row of `width`, however restyling
/// splits it: a wide one or a sequence of several characters counts one, and
/// one that ratatui may leave out counts none. That is a control character,
/// and a part of `g` wider than the row; a character is at most three cells. A
/// tab has a count of its own.
fn cells_at_least(g: &str, width: usize) -> usize {
    let left_out = g.contains(char::is_control) || (g.len() > 1 && 3 * g.chars().count() > width);
    usize::from(!left_out && g.width() > 0)
}

fn has_tab(text: &str) -> bool {
    #[cfg(test)]
    text_read::add(text.len());
    text.contains('\t')
}

/// The part of `line` between bytes `from` and `end` of its text.
fn line_part(line: &Line<'static>, from: usize, end: usize) -> Line<'static> {
    let mut spans = Vec::new();
    let mut rest = line.spans.iter();
    let mut left = end;
    let mut skip = from;
    // Drawing a tab anywhere in a line drops the line's own style, so only a
    // line with one is read to its end.
    let plain = line.style == Style::default() && line.alignment.is_none();
    let mut tab_after = false;
    for span in rest.by_ref() {
        let kept = left.min(span.content.len());
        let start = skip.min(kept);
        if kept > start {
            let part = span.content[start..kept].to_string();
            spans.push(Span::styled(part, span.style));
        }
        left -= kept;
        skip -= start;
        if left == 0 {
            tab_after = !plain && has_tab(&span.content[kept..]);
            break;
        }
    }
    if plain || tab_after || rest.any(|s| has_tab(&s.content)) {
        return Line::from(spans);
    }
    Line {
        style: line.style,
        alignment: line.alignment,
        spans,
    }
}

/// Partition lines into `ncols` chunks at section boundaries (blank lines),
/// targeting roughly equal chunk sizes. The partition is **static** — it
/// does not depend on the current scroll position. Callers apply the
/// user's scroll offset independently within each chunk so the content-
/// to-column mapping stays fixed as the user scrolls.
pub(super) fn partition_lines_static(
    lines: &VecDeque<Line<'static>>,
    ncols: usize,
) -> Vec<(usize, usize)> {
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

/// The title of a pager `width` columns wide inside its borders, its hidden
/// characters marked. A file that isn't all UTF-8 is said to be one however
/// long its name is: the middle of the name gives way to that, and to a flash
/// beside it, which gets half the row if it needs it.
pub(super) fn shown_title(view: &PagerView, width: u16) -> String {
    let title = hidden::title(&view.title);
    let name = title.strip_suffix(NOT_UTF8);
    let Some(name) = name.filter(|_| view.not_utf8) else {
        return title;
    };
    // The title has two spaces before it. A flash has three before it, and
    // needs no space after.
    let width = usize::from(width).saturating_sub(2);
    let flash = view.flash.as_deref().map(hidden::title);
    let room = flash.map_or(width, |flash| {
        width
            .saturating_sub(3 + display_width(&flash))
            .max(width / 2)
    });
    let name = truncate_middle(name, room.saturating_sub(display_width(NOT_UTF8)));
    format!("{name}{NOT_UTF8}")
}

/// `title`, as [`shown_title`] gives it, with [`HIDDEN`] after it where the text
/// holds hidden characters and a row of `room` columns has room for it beside
/// the `beside` columns the rest of the row takes. The note is the first thing
/// to go from a narrow title, and goes whole; a name already cut has no room.
pub(super) fn noted_title(view: &PagerView, title: String, room: usize, beside: usize) -> String {
    let whole = !view.not_utf8 || title == hidden::title(&view.title);
    let fits = display_width(&title) + display_width(HIDDEN) + beside <= room;
    if view.holds_hidden && whole && fits {
        title + HIDDEN
    } else {
        title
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
/// gutters. Stops accumulating at `cap` — the caller clamps there
/// anyway, so the walk costs a screenful regardless of how long the content is.
fn fit_content_rows(box_w: u16, cap: u16, view: &PagerView) -> u16 {
    let logical = u16::try_from(view.lines.len()).unwrap_or(u16::MAX);
    if !view.wrap {
        return logical;
    }
    let (time_w, number_w, mark_w) = view.gutter_widths(view.lines.len());
    let body_w = (box_w as usize)
        .saturating_sub(2)
        .saturating_sub(time_w + number_w + mark_w);
    if body_w == 0 {
        return logical;
    }
    let cap = cap as usize;
    let mut rows = 0usize;
    for line in &view.lines {
        rows += visual_rows_capped(line, body_w, view.tabs(line), cap.saturating_sub(rows));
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
