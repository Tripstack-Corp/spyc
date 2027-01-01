//! A line with more rows than the screen, as a minified file's one line has.
//! `scroll` counts lines, so for such a line the view also keeps the byte its
//! top row starts at ([`Inside`]), and `j`, a page, `G` and a search hit move
//! through it by rows.
//!
//! Nothing here reads more of a line than the rows it moves over or shows. So
//! the rows above the top one aren't counted: `G` measures back from the
//! line's end, and the rows it shows can be cut at other places than a walk
//! from the line's start would cut them. A tab or a hidden character's mark
//! that a row would cut in two starts the row below whole when that one is on
//! top.

use std::borrow::Cow;

use ratatui::text::Line;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

use super::layout::{rows_from, visual_rows_capped};
use super::tabs::Tabs;
use super::{PagerView, VisualKind};
use crate::ui::hidden;

/// Where the screen's top row starts in a line it doesn't show the start of.
/// It holds while `line` is the top one.
#[derive(Debug, Clone, Copy)]
pub(super) struct Inside {
    pub line: usize,
    pub byte: usize,
    /// The columns before `byte` ([`super::tabs`]): selections count in them.
    pub columns: usize,
}

/// The bytes of `line`'s text.
pub(super) fn text_len(line: &Line<'_>) -> usize {
    line.spans.iter().map(|s| s.content.len()).sum()
}

/// The grapheme clusters of `line` from byte `from` on, each with its place.
pub(super) fn clusters<'a>(
    line: &'a Line<'_>,
    from: usize,
) -> impl Iterator<Item = (usize, &'a str)> {
    let mut end = 0;
    line.spans.iter().flat_map(move |span| {
        let start = end;
        end += span.content.len();
        let skip = from.saturating_sub(start).min(span.content.len());
        let part = span.content[skip..].grapheme_indices(true);
        part.map(move |(at, g)| (start + skip + at, g))
    })
}

/// The grapheme clusters of `line` before byte `to`, the last one first.
fn clusters_back<'a>(line: &'a Line<'_>, to: usize) -> impl Iterator<Item = (usize, &'a str)> {
    let mut start = text_len(line);
    line.spans.iter().rev().flat_map(move |span| {
        start -= span.content.len();
        let from = start;
        let keep = to.saturating_sub(from).min(span.content.len());
        let part = span.content[..keep].grapheme_indices(true).rev();
        part.map(move |(at, g)| (from + at, g))
    })
}

/// Where what is drawn at byte `at` of `line` starts. `at` can be of a text the
/// line had before: inside a cluster of this one, or past its end. A mark in
/// another span than its letter is drawn with the letter.
fn drawn_from(line: &Line<'_>, at: usize) -> usize {
    let len = text_len(line);
    let past = (at + 1..len).find(|to| is_boundary(line, *to));
    clusters_back(line, past.unwrap_or(len))
        .find(|(_, cluster)| !cell_widths(cluster, || 1).is_empty())
        .map_or(0, |(from, _)| from)
}

/// Where the place at byte `at` in `line` is, a text that may have changed since: where
/// what is drawn there starts. `None` past its end, and at its start.
fn place_now(line: &Line<'_>, at: usize) -> Option<usize> {
    let there = (at < text_len(line)).then(|| drawn_from(line, at));
    there.filter(|at| *at > 0)
}

/// The widths of the cells `cluster` is drawn in, which a row can end between.
/// `tab` is how many a tab is there.
fn cell_widths(cluster: &str, tab: impl FnOnce() -> usize) -> Cow<'static, [usize]> {
    #[cfg(test)]
    super::layout::text_read::add(1);
    if cluster == "\t" {
        return vec![1; tab()].into();
    }
    if hidden::suspect(cluster) {
        let cells = hidden::cells(cluster).into_iter();
        return cells.map(|(_, width)| width).collect();
    }
    match cluster.width() {
        0 => Cow::Borrowed(&[]),
        1 => Cow::Borrowed(&[1]),
        2 => Cow::Borrowed(&[2]),
        wide => vec![wide].into(),
    }
}

/// Where the row below the one that starts at byte `from` starts, or `None`
/// when that one is the line's last. `tabs` are of the part from there on.
fn row_below(line: &Line<'_>, from: usize, width: usize, tabs: Tabs) -> Option<usize> {
    let (mut filled, mut column) = (0, 0);
    for (at, cluster) in clusters(line, from) {
        let widths = cell_widths(cluster, || tabs.cells(column));
        column += if cluster == "\t" {
            widths.len()
        } else {
            cluster.chars().count()
        };
        for (i, w) in widths.iter().enumerate() {
            if filled > 0 && filled + w > width {
                // A cluster longer than a row is passed whole.
                let next = if i > 0 && at == from {
                    at + cluster.len()
                } else {
                    at
                };
                return (next < text_len(line)).then_some(next);
            }
            filled += w;
        }
    }
    None
}

/// Where the `rows` rows that end at byte `to` start, and how many there are:
/// fewer than `rows` only from the line's start. `tabs` are the line's.
fn rows_above(line: &Line<'_>, to: usize, rows: usize, width: usize, tabs: Tabs) -> (usize, usize) {
    if rows == 0 {
        return (to, 0);
    }
    let (mut start, mut filled, mut full) = (to, 0, 0);
    for (at, cluster) in clusters_back(line, to) {
        let widths = cell_widths(cluster, || tabs.starting_at(line, at).cells(0));
        for w in widths.iter().rev() {
            if filled > 0 && filled + w > width {
                full += 1;
                if full == rows {
                    return (if start == to { at } else { start }, rows);
                }
                filled = 0;
            }
            filled += w;
        }
        // One that takes no cells is on the row of what is before it.
        if !widths.is_empty() {
            start = at;
        }
    }
    (0, full + usize::from(filled > 0))
}

/// The columns of `line` between bytes `from` and `to`. `tabs` gives those of
/// the part from `from` on, and is asked only if there is a tab.
fn columns_between(line: &Line<'_>, from: usize, to: usize, tabs: impl FnOnce() -> Tabs) -> usize {
    let mut end = 0;
    let parts = line.spans.iter().map(move |span| {
        let (start, len) = (end, span.content.len());
        end += len;
        let (a, b) = (from.saturating_sub(start), to.saturating_sub(start));
        &span.content[a.min(len)..b.min(len)]
    });
    if parts.clone().any(|part| part.contains('\t')) {
        return tabs().columns(parts);
    }
    parts.map(|part| part.chars().count()).sum()
}

/// The end of the document in a viewport ([`PagerView::end_in`]).
#[derive(Clone, Copy)]
pub(super) struct End {
    /// The top line and the byte in it that put the document's end on the last
    /// row, or on the one above it when the end marker needs that.
    pub place: (usize, usize),
    /// Everything fits, without the marker.
    pub all_fits: bool,
}

impl PagerView {
    /// The width lines wrap at, or `None` where each takes one row: with wrap
    /// off, in several columns, in a block selection and before a first frame.
    fn wrap_width(&self) -> Option<usize> {
        let block = self.visual.is_some_and(|v| v.kind == VisualKind::Block);
        let width = usize::from(self.last_body_w.get());
        (self.wrap && self.columns <= 1 && !block && width > 0).then_some(width)
    }

    /// Where the top row starts in its line, in bytes and in columns.
    pub(super) fn inside_top(&self) -> (usize, usize) {
        let inside = self
            .inside
            .filter(|inside| inside.line == self.scroll && self.wrap_width().is_some());
        let place = inside.zip(self.lines.get(self.scroll));
        place
            .and_then(|(inside, line)| Some((place_now(line, inside.byte)?, inside.columns)))
            .unwrap_or((0, 0))
    }

    /// Where what is drawn of line `line` starts in it, in bytes and in
    /// columns.
    pub(super) fn starts_at(&self, line: usize) -> (usize, usize) {
        if line == self.scroll {
            self.inside_top()
        } else {
            (0, 0)
        }
    }

    /// The line on the top row and the byte in it that row starts at.
    pub fn top_place(&self) -> (usize, usize) {
        if let Some(table) = &self.table {
            return (table.line(), table.cell().1);
        }
        (self.scroll, self.inside_top().0)
    }

    /// Put byte `byte` of line `line` at the start of the top row.
    pub(super) fn put_on_top(&mut self, (line, byte): (usize, usize)) {
        let (from, before) = self.inside_top();
        let was = if line == self.scroll { from } else { 0 };
        let before = if line == self.scroll { before } else { 0 };
        self.scroll = line;
        self.inside = (byte > 0).then(|| {
            let text = &self.lines[line];
            let tabs = self.tabs(text);
            let columns = if byte >= was {
                before + columns_between(text, was, byte, || tabs.after(before))
            } else {
                let passed = columns_between(text, byte, was, || tabs.starting_at(text, byte));
                before.saturating_sub(passed)
            };
            Inside {
                line,
                byte,
                columns,
            }
        });
    }

    /// Hold the place inside the top line to that line as it is now, since the
    /// view's lines were replaced.
    pub(super) fn settle_inside(&mut self) {
        let rule = self.tab_rule();
        let line = self.inside.and_then(|inside| self.lines.get(inside.line));
        self.inside = self.inside.zip(line).and_then(|(inside, line)| {
            let byte = place_now(line, inside.byte)?;
            Some(Inside {
                columns: columns_between(line, 0, byte, || rule.of(line)),
                byte,
                ..inside
            })
        });
    }

    /// Whether `line` takes more rows of `width` than a viewport of `rows`, or
    /// may: a long line isn't measured, and moving through one by rows is
    /// right whether it is taller or not.
    fn is_tall(&self, line: &Line<'static>, width: usize, rows: usize) -> bool {
        // The most columns a byte takes, as the mark of a hidden character.
        const WIDEST_BYTE: usize = 8;
        let (bytes, room, tabs) = (text_len(line), width * rows, self.tabs(line));
        if bytes > room {
            return true;
        }
        bytes * tabs.widest().max(WIDEST_BYTE) > room
            && visual_rows_capped(line, width, tabs, rows + 1) > rows
    }

    /// Whether the top line is a tall one, as [`Self::is_tall`] has it.
    pub(super) fn top_line_is_tall(&self, viewport_height: u16) -> bool {
        let line = self.lines.get(self.scroll);
        line.zip(self.wrap_width())
            .is_some_and(|(line, width)| self.is_tall(line, width, viewport_height.into()))
    }

    /// Move by `delta`: a line at a time, and a row at a time in a line taller
    /// than the viewport.
    pub(super) fn step(&mut self, delta: i32, viewport_height: u16) {
        let Some(width) = self.wrap_width() else {
            let to = self.scroll as i64 + i64::from(delta);
            self.scroll = usize::try_from(to.max(0)).unwrap_or(usize::MAX);
            return;
        };
        let rows = usize::from(viewport_height);
        for _ in 0..delta.unsigned_abs() {
            let to = if delta < 0 {
                self.step_up(width, rows)
            } else {
                self.step_down(width, rows)
            };
            let Some(to) = to else { break };
            self.put_on_top(to);
        }
    }

    fn step_down(&self, width: usize, rows: usize) -> Option<(usize, usize)> {
        let line = self.lines.get(self.scroll)?;
        let (byte, columns) = self.inside_top();
        if (byte > 0 || self.is_tall(line, width, rows))
            && let Some(next) = row_below(line, byte, width, self.tabs(line).after(columns))
        {
            return Some((self.scroll, next));
        }
        Some((self.scroll + 1, 0))
    }

    fn step_up(&self, width: usize, rows: usize) -> Option<(usize, usize)> {
        let (_, byte) = self.top_place();
        if byte > 0 {
            let line = &self.lines[self.scroll];
            return Some((
                self.scroll,
                rows_above(line, byte, 1, width, self.tabs(line)).0,
            ));
        }
        let above = self.scroll.checked_sub(1)?;
        let Some(line) = self.lines.get(above) else {
            return Some((above, 0));
        };
        if !self.is_tall(line, width, rows) {
            return Some((above, 0));
        }
        let last = rows_above(line, text_len(line), 1, width, self.tabs(line)).0;
        Some((above, last))
    }

    /// Where the document ends in the viewport, with a row left for the end
    /// marker if `marker` says so. It walks from the end, so it measures one
    /// viewport of rows and not the document.
    pub(super) fn end_in(&self, viewport_height: u16, marker: bool) -> End {
        let vh = usize::from(viewport_height);
        let marker = usize::from(marker);
        let Some(width) = self.wrap_width().filter(|_| vh > 0) else {
            let content = self.lines.len().saturating_sub(vh);
            let fills = vh > 0 && self.lines.len() >= vh;
            return End {
                place: (content + if fills { marker } else { 0 }, 0),
                all_fits: content == 0,
            };
        };
        let mut rows = 0;
        for (i, line) in self.lines.iter().enumerate().rev() {
            if self.is_tall(line, width, vh) {
                let want = vh - rows - marker;
                if want == 0 {
                    return End {
                        place: (i + 1, 0),
                        all_fits: false,
                    };
                }
                let (byte, found) = rows_above(line, text_len(line), want, width, self.tabs(line));
                if byte > 0 {
                    // The marker's row may be all that is missing.
                    let whole = marker > 0
                        && i == 0
                        && rows_above(line, byte, 1, width, self.tabs(line)).0 == 0;
                    return End {
                        place: (i, byte),
                        all_fits: whole,
                    };
                }
                rows += found;
                if rows < vh {
                    continue;
                }
                return End {
                    place: (i, 0),
                    all_fits: i == 0,
                };
            }
            // The first line from the end whose rows, with those below it,
            // reach the viewport's height is the last one the top can be on:
            // drawn from there, the viewport ends at the document's end.
            rows += visual_rows_capped(line, width, self.tabs(line), vh - rows);
            if rows >= vh {
                return End {
                    place: (i + marker, 0),
                    all_fits: i == 0,
                };
            }
        }
        End {
            place: (0, 0),
            all_fits: true,
        }
    }

    /// The first line that starts below a screen of `viewport_height` rows.
    pub(super) fn first_below(&self, viewport_height: u16) -> usize {
        let vh = usize::from(viewport_height);
        let Some(width) = self.wrap_width() else {
            return self.scroll.saturating_add(vh).min(self.lines.len());
        };
        let mut rows = 0;
        for (i, line) in self.lines.iter().enumerate().skip(self.scroll) {
            if rows >= vh {
                return i;
            }
            let (from, before) = self.starts_at(i);
            rows += rows_from(line, from, width, self.tabs(line).after(before), vh - rows);
        }
        self.lines.len()
    }

    /// How far down the document `place` is, in thousandths of a line: a line
    /// taller than the screen is passed a part at a time.
    pub(super) fn depth(&self, (line, byte): (usize, usize)) -> u128 {
        let len = self.lines.get(line).map_or(0, text_len).max(1);
        line as u128 * 1000 + (byte as u128 * 1000) / len as u128
    }

    /// The top row that shows byte `byte` of line `line` `above` rows further
    /// down, when that line is taller than the viewport.
    pub(super) fn place_showing(
        &self,
        line: usize,
        byte: usize,
        above: usize,
        viewport_height: u16,
    ) -> Option<(usize, usize)> {
        let width = self.wrap_width()?;
        let text = self.lines.get(line)?;
        if !self.is_tall(text, width, usize::from(viewport_height)) {
            return None;
        }
        let byte = drawn_from(text, byte);
        let row = if is_plain_to(text, byte) {
            byte - byte % width
        } else {
            byte
        };
        Some((line, rows_above(text, row, above, width, self.tabs(text)).0))
    }

    /// The top row that puts line `line`, one no taller than the viewport,
    /// `above` rows further down, or fewer if it needs them. `None` if all of
    /// `line` is on the screen as it is. The last row isn't counted on, as a
    /// search's footer may take it.
    pub(super) fn place_if_below_the_screen(
        &self,
        line: usize,
        above: usize,
        viewport_height: u16,
    ) -> Option<(usize, usize)> {
        let width = self.wrap_width()?;
        let vh = usize::from(viewport_height);
        let rows = |i: usize, most: usize| {
            let (text, (byte, columns)) = (&self.lines[i], self.starts_at(i));
            rows_from(text, byte, width, self.tabs(text).after(columns), most)
        };
        let free = vh.saturating_sub(1);
        let mut left = free;
        let shown = (self.scroll..=line).all(|i| {
            let taken = rows(i, left + 1);
            let fits = taken <= left;
            left = left.saturating_sub(taken);
            fits
        });
        if shown {
            return None;
        }
        let whole = |i: usize| {
            let text = &self.lines[i];
            visual_rows_capped(text, width, self.tabs(text), vh)
        };
        let mut left = above.min(free.saturating_sub(whole(line)));
        let mut top = line;
        while left > 0 && top > 0 {
            let text = &self.lines[top - 1];
            if self.is_tall(text, width, vh) {
                let tabs = self.tabs(text);
                let (byte, _) = rows_above(text, text_len(text), left, width, tabs);
                return Some((top - 1, byte));
            }
            let taken = whole(top - 1);
            if taken > left {
                let mut byte = 0;
                for _ in left..taken {
                    let tabs = self.tabs(text).starting_at(text, byte);
                    byte = row_below(text, byte, width, tabs).unwrap_or(byte);
                }
                return Some((top - 1, byte));
            }
            left -= taken;
            top -= 1;
        }
        Some((top, 0))
    }
}

/// Whether byte `at` of `line` is where a character starts.
pub(super) fn is_boundary(line: &Line<'_>, at: usize) -> bool {
    let mut left = at;
    for span in &line.spans {
        if left < span.content.len() {
            return span.content.is_char_boundary(left);
        }
        left -= span.content.len();
    }
    left == 0
}

/// Whether `line` up to byte `to` is a column a byte, so its rows start at the
/// multiples of the width. It reads all of that: once for a jump, never for a
/// frame.
fn is_plain_to(line: &Line<'_>, to: usize) -> bool {
    let mut left = to;
    line.spans.iter().all(|span| {
        let part = &span.content.as_bytes()[..left.min(span.content.len())];
        left -= part.len();
        part.chunks(4096).all(|bytes| {
            bytes
                .iter()
                .fold(true, |ok, b| ok & (b' '..=b'~').contains(b))
        })
    })
}
