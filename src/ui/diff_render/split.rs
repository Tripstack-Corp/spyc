//! The side-by-side layout: old on the left, new on the right, each logical
//! line wrapped to its column and the shorter side padded so the two stay
//! aligned row for row.

use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span};

use super::pieces::{FileColours, Look, Side, Unit};
use super::{apply_bg, count_row, hunk_header_line, side_content};
use crate::git::model::{Hunk, LineOrigin, NO_NEWLINE};
use crate::ui::theme::Theme;
use crate::ui::{display_pad_right, display_truncate, display_width, hidden};

/// Column separator for the side-by-side layout, and its display width.
const SEP: &str = " │ ";
const SEP_W: usize = 3;
/// Minimum width of the per-cell line-number field in the side-by-side
/// layout. Files whose largest line number needs more digits widen the
/// field to fit (see [`lnum_width`]) so the marker / separator / right
/// column stay aligned; smaller files keep this stable narrow gutter.
const LNUM_W: usize = 4;
/// Cap on the visual rows a single side-by-side cell wraps into (see
/// [`wrap_spans`]) — a backstop that bounds allocation on a pathological
/// line (e.g. minified JS on one diff line) without truncating any realistic
/// source line. A cell cut there says so in a row more ([`cut_note`]).
const MAX_WRAP_ROWS_PER_CELL: usize = 512;

/// What a cell of `width` columns says below a line it doesn't show the end
/// of: in the narrowest one there is, too.
fn cut_note(width: usize) -> &'static str {
    const LONG: &str = "\u{2026} the line goes on: | shows all of it";
    const SHORT: &str = "\u{2026} cut: | shows all";
    if display_width(LONG) <= width {
        LONG
    } else {
        display_truncate(SHORT, width)
    }
}

/// Display columns `s` occupies once the pager has expanded its tabs.
///
/// The **single** width metric for the side-by-side layout: the wrap scan
/// ([`wrap_spans`]) measures with this and the cell padding ([`split_cell_rows`])
/// with the same over a whole row ([`row_tabbed_width`]),
/// and the layout is only correct while they agree. Two metrics that disagree by
/// one column produce exactly the raggedness this exists to prevent, so measure
/// per grapheme cluster and route it through here rather than adding a
/// per-`char` shortcut.
///
/// `unicode_width` scores a `\t` as ONE column, but the pager rewrites every
/// `\t` to `tab_width` spaces before drawing (`pager::render::expand_tabs`). The
/// side-by-side layout pads each cell to an exact width, so measuring with
/// `display_width` alone under-counts a tab-indented line by
/// `tab_width - 1` per tab — the cell then renders wider than its budget and
/// shoves the `│` separator (and the whole right column) right by that much.
/// Since indent depth varies line to line, so does the shove: the columns come
/// out visibly ragged on any tab-indented file (gofmt, Makefiles, plenty of C).
/// Tabs expand to a fixed width rather than to the next tab stop, which is what
/// makes a flat `tab_width` per tab exact.
///
/// A hidden character counts as the columns of the mark the pager draws for it
/// (`ui::hidden`).
fn tabbed_width(s: &str, tab_width: usize) -> usize {
    hidden::width(s) + tab_fill(s, tab_width)
}

/// The columns the tabs of `s` take past the one each is measured as.
fn tab_fill(s: &str, tab_width: usize) -> usize {
    let tabs = s.bytes().filter(|b| *b == b'\t').count();
    tabs * tab_width.max(1).saturating_sub(1)
}

/// [`tabbed_width`] over a row of spans, for its padding. It is less than their
/// sum only where a span's edge parts a joiner from its letter: alone it would
/// be a mark, which the wrap leaves room for, and in the row it isn't.
fn row_tabbed_width(row: &[Span<'static>], tab_width: usize) -> usize {
    let tabs = row.iter().map(|s| tab_fill(&s.content, tab_width));
    hidden::row_width(row) + tabs.sum::<usize>()
}

/// The side-by-side rows of some of a file's `units`, plain where `colours` is
/// `None`. `lnum_w` is the whole file's [`lnum_width`], so its columns align.
///
/// The two lines of a pair wrap each to its own rows and are zipped together,
/// the shorter side padded.
pub(super) fn rows(
    hunks: &[Hunk],
    units: &[Unit],
    lnum_w: usize,
    colours: Option<&FileColours>,
    look: &Look,
    out: &mut Vec<Line<'static>>,
) {
    let (theme, tab_width) = (&look.theme, look.opts.tab_width);
    let col_w = look.width.saturating_sub(SEP_W) / 2;
    // Every cell in the file wraps to the same geometry.
    let cell = |side: Side, is_old: bool, change: Option<bool>, keep_cr: bool| {
        let content = side_content(hunks, side, is_old, change, colours, theme);
        let content = if keep_cr {
            content
        } else {
            without_cr(content)
        };
        let origin = match change {
            None => LineOrigin::Context,
            Some(true) => LineOrigin::Add,
            Some(false) => LineOrigin::Remove,
        };
        let mut rows = split_cell_rows(
            theme,
            Some(side.no),
            origin,
            content,
            col_w,
            lnum_w,
            tab_width,
        );
        if side.has_no_newline(hunks) {
            let wash = change.and_then(|is_add| theme.diff_row_bg(is_add));
            rows.push(note_row(NO_NEWLINE, col_w, lnum_w, wash, theme));
        }
        rows
    };
    for unit in units {
        match *unit {
            Unit::Header(h) => out.push(hunk_header_line(&hunks[h as usize], theme)),
            Unit::Context { old, new } => {
                let (left, right) = (cell(old, true, None, false), cell(new, false, None, false));
                push_split_rows(out, left, right, None, None, col_w, theme);
            }
            Unit::Change { old, new } => {
                // A pair that differs in its line break shows which side has
                // the carriage return.
                let ends_cr = |side: Side| side.text(hunks).ends_with('\r');
                let keep_cr = old.zip(new).is_some_and(|(o, n)| ends_cr(o) != ends_cr(n));
                let side_rows = |side: Option<Side>, is_add: bool| {
                    side.map_or_else(
                        || vec![blank_cell_row(col_w)],
                        |side| cell(side, !is_add, Some(is_add), keep_cr),
                    )
                };
                let wash =
                    |side: Option<Side>, is_add| side.and_then(|_| theme.diff_row_bg(is_add));
                push_split_rows(
                    out,
                    side_rows(old, false),
                    side_rows(new, true),
                    wash(old, false),
                    wash(new, true),
                    col_w,
                    theme,
                );
            }
        }
    }
}

/// `content` without the carriage return that ends it, half of a Windows line
/// break: in a cell it would be inside the row, and marked on every line of
/// such a file.
fn without_cr(mut content: Vec<Span<'static>>) -> Vec<Span<'static>> {
    // Colouring can leave an empty span after it, for the line break.
    if let Some(last) = content.iter_mut().rfind(|s| !s.content.is_empty())
        && let Some(text) = last.content.strip_suffix('\r')
    {
        last.content = text.to_owned().into();
    }
    content
}

/// Pair the wrapped visual rows of a left and right cell into `split_row`s,
/// padding the shorter side so both columns stay aligned. Consumes both row
/// vecs (no per-row clone).
///
/// `left_bg`/`right_bg` are that side's own row wash (`None` for a context
/// row, or for a side with no line at all this k — the caller already built
/// that as a bare [`blank_cell_row`]). They're used ONLY for the padding this
/// fn adds when one side's real wrapped rows run out before the other's: a
/// long removed line wrapping to 3 rows against a short added replacement's 1
/// row must not make that pair's bottom 2 rows go uncolored on the add side —
/// the wash should fill the whole paired block, same as `split_cell_rows`
/// washes a short row's own trailing columns instead of leaving them bare.
fn push_split_rows(
    out: &mut Vec<Line<'static>>,
    left_rows: Vec<Vec<Span<'static>>>,
    right_rows: Vec<Vec<Span<'static>>>,
    left_bg: Option<Color>,
    right_bg: Option<Color>,
    col_w: usize,
    theme: &Theme,
) {
    let n = left_rows.len().max(right_rows.len());
    let mut left = left_rows.into_iter();
    let mut right = right_rows.into_iter();
    for _ in 0..n {
        let l = left
            .next()
            .unwrap_or_else(|| washed_blank_row(col_w, left_bg));
        let r = right
            .next()
            .unwrap_or_else(|| washed_blank_row(col_w, right_bg));
        out.push(split_row(l, r, theme));
    }
}

/// One side-by-side cell split into wrapped visual rows. Each row is exactly
/// `col_w` columns wide. The first row carries `[lnum][space][marker]`;
/// continuation rows have a blank prefix of the same width so the content
/// indent stays consistent. `content` is already styled (wash + word highlight
/// via [`styled_content`]); background colours are applied to prefix + padding.
fn split_cell_rows(
    theme: &Theme,
    lnum: Option<u32>,
    origin: LineOrigin,
    content: Vec<Span<'static>>,
    col_w: usize,
    lnum_w: usize,
    tab_width: usize,
) -> Vec<Vec<Span<'static>>> {
    let (marker, row_bg, gutter_style) = match origin {
        LineOrigin::Context => (' ', None, Style::default()),
        LineOrigin::Add => ('+', theme.diff_row_bg(true), theme.diff_gutter_style(true)),
        LineOrigin::Remove => (
            '-',
            theme.diff_row_bg(false),
            theme.diff_gutter_style(false),
        ),
    };
    let lnum_str = lnum.map_or_else(|| " ".repeat(lnum_w), |n| format!("{n:>lnum_w$}"));
    let prefix_w = lnum_w + 2; // lnum + space + marker
    let content_w = col_w.saturating_sub(prefix_w);
    let pad_style = row_bg.map_or_else(Style::default, |c| Style::default().bg(c));

    let mut rows = wrap_spans(&content, content_w, tab_width);
    let bytes = |spans: &[Span<'static>]| spans.iter().map(|s| s.content.len()).sum::<usize>();
    let shown: usize = rows.iter().map(|row| bytes(row)).sum();
    if shown < bytes(&content) {
        let style = apply_bg(theme.diff_meta_style(), row_bg);
        rows.push(vec![Span::styled(cut_note(content_w), style)]);
    }
    rows.into_iter()
        .enumerate()
        .map(|(i, row_spans)| {
            let mut spans = Vec::with_capacity(row_spans.len() + 3);
            if i == 0 {
                spans.push(Span::styled(
                    format!("{lnum_str} "),
                    apply_bg(theme.diff_meta_style(), row_bg),
                ));
                spans.push(Span::styled(
                    marker.to_string(),
                    apply_bg(gutter_style, row_bg),
                ));
            } else {
                spans.push(Span::styled(" ".repeat(prefix_w), pad_style));
            }
            let used = row_tabbed_width(&row_spans, tab_width);
            spans.extend(row_spans);
            if used < content_w {
                spans.push(Span::styled(" ".repeat(content_w - used), pad_style));
            }
            spans
        })
        .collect()
}

/// A cell row that says `note`, in line with the text above it.
fn note_row(
    note: &str,
    col_w: usize,
    lnum_w: usize,
    bg: Option<Color>,
    theme: &Theme,
) -> Vec<Span<'static>> {
    let indent = (lnum_w + 2).min(col_w);
    let room = col_w - indent;
    let note = display_pad_right(display_truncate(note, room), room);
    let text = format!("{}{note}", " ".repeat(indent));
    vec![Span::styled(text, apply_bg(theme.diff_meta_style(), bg))]
}

/// A fully-blank side-by-side cell row: the absent side of an unbalanced
/// change region (no line at all for this k — genuinely nothing to wash).
fn blank_cell_row(col_w: usize) -> Vec<Span<'static>> {
    vec![Span::raw(" ".repeat(col_w))]
}

/// Like [`blank_cell_row`], but washed with `bg` — the shorter side's
/// continuation row when its paired line wrapped to fewer visual rows than
/// the other side's.
fn washed_blank_row(col_w: usize, bg: Option<Color>) -> Vec<Span<'static>> {
    vec![Span::styled(
        " ".repeat(col_w),
        apply_bg(Style::default(), bg),
    )]
}

/// Join a left + right cell with the column separator into one row.
fn split_row(left: Vec<Span<'static>>, right: Vec<Span<'static>>, theme: &Theme) -> Line<'static> {
    count_row();
    let mut spans = left;
    spans.push(Span::styled(SEP.to_string(), theme.diff_meta_style()));
    spans.extend(right);
    Line::from(spans)
}

/// Width of the line-number field for a file's side-by-side cells: the digit
/// count of the largest line number actually rendered, floored at [`LNUM_W`].
/// Without this, a number wider than the fixed field (≥ 10000 with `LNUM_W`
/// = 4) widened only that cell, shoving the marker, separator, and entire
/// right column out of alignment for the rest of the file.
pub(super) fn lnum_width(hunks: &[Hunk]) -> usize {
    let mut max_no = 0u32;
    for h in hunks {
        let (mut old, mut new) = (h.old_start, h.new_start);
        for line in &h.lines {
            match line.origin {
                LineOrigin::Context => {
                    max_no = max_no.max(old).max(new);
                    old += 1;
                    new += 1;
                }
                LineOrigin::Remove => {
                    max_no = max_no.max(old);
                    old += 1;
                }
                LineOrigin::Add => {
                    max_no = max_no.max(new);
                    new += 1;
                }
            }
        }
    }
    let digits = if max_no == 0 {
        1
    } else {
        (max_no.ilog10() + 1) as usize
    };
    digits.max(LNUM_W)
}

/// Split `spans` into visual rows of at most `width` display columns each,
/// preserving span styles across row boundaries. Returns at least one row
/// (an empty row when `spans` is empty or `width` is zero).
///
/// Where a row ends depends on the text alone, never on where a span does: a
/// line takes the same rows plain as in its colours, which land later.
pub(super) fn wrap_spans(
    spans: &[Span<'static>],
    width: usize,
    tab_width: usize,
) -> Vec<Vec<Span<'static>>> {
    if width == 0 {
        return vec![spans.to_vec()];
    }
    let ends = if let [only] = spans {
        row_ends(&only.content, width, tab_width)
    } else {
        let text: String = spans.iter().map(|s| s.content.as_ref()).collect();
        row_ends(&text, width, tab_width)
    };
    let mut rows = Vec::with_capacity(ends.len());
    let mut spans = spans.iter();
    // What is left of the span a row ended in, and where it starts in the text.
    let (mut rest, mut style, mut at) = ("", Style::default(), 0usize);
    for end in ends {
        let mut row = Vec::new();
        while at < end {
            if rest.is_empty() {
                let Some(span) = spans.next() else { break };
                rest = &span.content;
                style = span.style;
                continue;
            }
            let (chunk, after) = rest.split_at(rest.len().min(end - at));
            row.push(Span::styled(chunk.to_string(), style));
            at += chunk.len();
            rest = after;
        }
        rows.push(row);
    }
    rows
}

/// Where each visual row of `text` ends, at most `width` columns after it
/// starts: one end at least, [`MAX_WRAP_ROWS_PER_CELL`] at most.
fn row_ends(text: &str, width: usize, tab_width: usize) -> Vec<usize> {
    let mut ends = Vec::new();
    let (mut start, mut used) = (0usize, 0usize);
    // Advance by grapheme cluster, measured with `tabbed_width` — the same fn
    // the cell padding uses. A per-`char` walk under-counts an
    // emoji-presentation sequence (base + U+FE0F: 1 + 0 per char, 2 as a
    // cluster), so it would admit a column the padding then believes is
    // already occupied, and the cell would overrun its budget.
    for (at, cluster) in hidden::pieces(text) {
        let w = tabbed_width(cluster, tab_width);
        // A cluster wider than the row has one to itself.
        if used + w > width && at > start {
            ends.push(at);
            if ends.len() == MAX_WRAP_ROWS_PER_CELL {
                return ends;
            }
            (start, used) = (at, 0);
        }
        used += w;
    }
    ends.push(text.len());
    ends
}

#[cfg(test)]
mod tests {
    use super::*;

    fn columns(row: &[Span<'static>], tab_width: usize) -> usize {
        row.iter()
            .map(|s| tabbed_width(&s.content, tab_width))
            .sum()
    }

    /// No row is wider than its cell: a wide character that starts a span
    /// goes to the next row when one column is left, and a run of joiners on
    /// one letter is cut between its marks.
    #[test]
    fn a_row_is_never_wider_than_its_cell() {
        let parted = [Span::raw("aaaa"), Span::raw("日本")];
        let run = [Span::raw(format!("a{}b", "\u{200D}".repeat(9)))];
        for (spans, width) in [(&parted[..], 5), (&run[..], 20)] {
            let rows = wrap_spans(spans, width, 4);
            for row in &rows {
                assert!(columns(row, 4) <= width, "{rows:?}");
            }
            let text = |spans: &[Span<'static>]| -> String {
                spans.iter().map(|s| s.content.as_ref()).collect()
            };
            assert_eq!(text(&rows.concat()), text(spans));
        }
    }

    /// A grammar can match the line feed on its own, which leaves an empty span
    /// after the carriage return: the line is cut as its plain text is.
    #[test]
    fn a_carriage_return_goes_whatever_span_ends_the_line() {
        for ends in [vec!["a", "b\r"], vec!["a", "b\r", ""]] {
            let spans = without_cr(ends.into_iter().map(Span::raw).collect());
            let text: String = spans.iter().map(|s| s.content.as_ref()).collect();
            assert_eq!(text, "ab");
        }
    }

    /// Colouring can part a letter from the joiner it is spelt with, which is
    /// then no mark, and the cell is padded for what is drawn.
    #[test]
    fn a_parted_joiner_takes_no_columns_from_the_padding() {
        let content = vec![Span::raw("می"), Span::raw("\u{200C}"), Span::raw("خ")];
        let theme = Theme::default();
        let rows = split_cell_rows(&theme, Some(1), LineOrigin::Context, content, 30, 4, 4);
        let drawn: usize = rows[0]
            .iter()
            .map(|s| crate::ui::display_width(&s.content))
            .sum();
        assert_eq!((rows.len(), drawn), (1, 30), "{rows:?}");
    }
}
