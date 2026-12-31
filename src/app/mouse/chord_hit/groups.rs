//! The geometry of a popup whose rows are under headings ([`super`] has that of
//! one without).
//!
//! A group stays whole and goes beside the ones before it or under them,
//! whichever makes the box least tall, in as few columns as that takes. Each
//! column is as wide as its own rows ask. In a window too small for that, what
//! gives way, in order: the blank line between two groups; the labels' width,
//! which then take two lines; the headings, and with them the groups; and
//! last some of the rows, which the box's bottom border counts.

use ratatui::layout::Rect;

use super::{
    Body, ChordHintLayout, HintColumn, HintLine, LABEL_MAX, Room, fill_columns, flow_columns,
    has_room, left_out, not_shown, placed,
};
use crate::app::mouse::chord_hit::head::HeadRow;
use crate::ui::display_width;

/// A heading, and the entry it is over: the first of its group.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Heading {
    pub at: usize,
    pub text: &'static str,
}

/// The narrowest a key column is, so that a heading sticks out to the left of
/// the one-letter keys under it.
const KEY_LEAST: usize = 3;

/// The narrowest the labels wrap to for the sake of a small window.
const LABEL_LEAST: usize = 12;

/// Lay `rows` out under `headings` in a box in `area`, as
/// [`super::chord_hint_layout`] does those of a popup with none.
pub fn layout(
    rows: &[(&str, &str)],
    headings: &[Heading],
    area: Rect,
    h_divider_row: Option<u16>,
    v_divider_col: Option<u16>,
) -> Option<ChordHintLayout> {
    if !has_room(rows, area) {
        return None;
    }
    let room = Room::inside(area);
    let columns = under_headings(rows, headings, room).unwrap_or_else(|| plain(rows, room));
    let left_out = left_out(&columns, rows.len(), room);
    let said = not_shown(left_out).map_or(0, |words| display_width(&words));
    let inner_w = wide(&columns).max(said).min(room.w);
    let rect = placed(
        inner_w,
        tall(&columns).min(room.h),
        area,
        h_divider_row,
        v_divider_col,
    );
    Some(ChordHintLayout {
        rect,
        border: HeadRow::default(),
        head: Vec::new(),
        said: 0,
        columns,
        left_out,
    })
}

fn wide(columns: &[HintColumn]) -> usize {
    columns.iter().map(HintColumn::width).sum()
}

fn tall(columns: &[HintColumn]) -> usize {
    columns.iter().map(|c| c.lines.len()).max().unwrap_or(0)
}

/// The widths to try for the labels, the widest that any asks for first.
fn label_widths(rows: &[(&str, &str)]) -> impl Iterator<Item = usize> {
    let widest = rows.iter().map(|(_, label)| display_width(label)).max();
    let widest = widest.unwrap_or(0).clamp(1, LABEL_MAX);
    (LABEL_LEAST.min(widest)..=widest).rev()
}

/// Every row under its heading; `None` where they don't all fit.
fn under_headings(
    rows: &[(&str, &str)],
    headings: &[Heading],
    room: Room,
) -> Option<Vec<HintColumn>> {
    label_widths(rows).find_map(|label_w| {
        let groups = groups(rows, headings, label_w);
        [true, false]
            .into_iter()
            .find_map(|spaced| side_by_side(&groups, spaced, room))
    })
}

/// Each group as a column of its own: its heading, then its rows.
fn groups(rows: &[(&str, &str)], headings: &[Heading], label_w: usize) -> Vec<HintColumn> {
    let ends = headings.iter().skip(1).map(|h| h.at).chain([rows.len()]);
    let group = |(heading, end): (&Heading, usize)| {
        let body = Body::new(&rows[..end], heading.at, label_w);
        let key_w = body.key_w.max(KEY_LEAST);
        let title = display_width(heading.text).saturating_sub(key_w + 2);
        HintColumn {
            key_w,
            label_w: body.label_w.max(title),
            lines: std::iter::once(HintLine::said(heading.text))
                .chain(body.cells.into_iter().flatten())
                .collect(),
        }
    };
    headings.iter().zip(ends).map(group).collect()
}

/// The least tall of the ways to put `groups`, in their order, into columns
/// that `room` has room for; of those as tall, the one of fewest columns.
fn side_by_side(groups: &[HintColumn], spaced: bool, room: Room) -> Option<Vec<HintColumn>> {
    let ways = 1_usize << groups.len().saturating_sub(1);
    (0..ways)
        .map(|breaks| joined(groups, breaks, spaced))
        .filter(|columns| wide(columns) <= room.w && tall(columns) <= room.h)
        .min_by_key(|columns| (tall(columns), columns.len(), wide(columns)))
}

/// `groups` in columns, a new one before group `n + 1` where bit `n` of
/// `breaks` is set.
fn joined(groups: &[HintColumn], breaks: usize, spaced: bool) -> Vec<HintColumn> {
    let mut columns: Vec<HintColumn> = Vec::new();
    for (n, group) in groups.iter().enumerate() {
        let is_new = n > 0 && breaks & (1 << (n - 1)) != 0;
        match columns.last_mut().filter(|_| !is_new) {
            Some(column) => {
                column.key_w = column.key_w.max(group.key_w);
                column.label_w = column.label_w.max(group.label_w);
                column.lines.extend(spaced.then(|| HintLine::said("")));
                column.lines.extend(group.lines.iter().cloned());
            }
            None => columns.push(group.clone()),
        }
    }
    columns
}

/// The rows with no headings, their labels as wide as lets the most of them on
/// the screen.
fn plain(rows: &[(&str, &str)], room: Room) -> Vec<HintColumn> {
    let ways = label_widths(rows).map(|label_w| {
        let body = Body::new(rows, 0, label_w);
        let (key_w, label_w) = (body.key_w, body.label_w);
        let fit = (room.w / body.col_w.max(1)).max(1);
        let mut columns = flow_columns(body.cells.clone(), room.h, usize::MAX);
        if columns.len() > fit {
            columns = fill_columns(body.cells, room.h);
        }
        let columns = columns.into_iter().take(fit).map(|lines| HintColumn {
            key_w,
            label_w,
            lines,
        });
        columns.collect::<Vec<_>>()
    });
    ways.min_by_key(|columns| left_out(columns, rows.len(), room))
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    const LABEL: &str = "does a thing of its own";

    /// Groups of so many rows each, headed by a letter.
    fn laid(sizes: &[usize], w: u16, h: u16) -> ChordHintLayout {
        let rows = vec![("k", LABEL); sizes.iter().sum()];
        let names = ["A", "B", "C", "D", "E"];
        let mut at = 0;
        let mut headings = Vec::new();
        for (size, text) in sizes.iter().zip(names) {
            headings.push(Heading { at, text });
            at += size;
        }
        layout(&rows, &headings, Rect::new(0, 0, w, h), None, None).expect("a box")
    }

    /// Each column as its lines: a heading's word, a row's entry, or a blank.
    fn read(layout: &ChordHintLayout) -> Vec<Vec<String>> {
        let line = |l: &HintLine| l.entry.map_or_else(|| l.label.clone(), |e| e.to_string());
        let columns = layout.columns.iter();
        columns
            .map(|c| c.lines.iter().map(line).collect())
            .collect()
    }

    #[test]
    fn groups_go_beside_each_other_where_there_is_room_and_under_where_not() {
        let side = read(&laid(&[2, 1], 100, 30));
        assert_eq!(side, [vec!["A", "0", "1"], vec!["B", "2"]]);
        let under = read(&laid(&[2, 1], 40, 30));
        assert_eq!(under, [vec!["A", "0", "1", "", "B", "2"]]);
    }

    /// Three groups of the same height as two columns as in three stay in two.
    #[test]
    fn no_column_is_added_that_makes_the_box_no_shorter() {
        assert_eq!(laid(&[8, 2, 3], 200, 30).columns.len(), 2);
        assert_eq!(laid(&[4, 4, 4], 200, 30).columns.len(), 3);
    }

    #[test]
    fn a_short_window_drops_the_blank_line_then_the_headings_then_says_what_is_cut() {
        // Two lines are the border's.
        assert_eq!(laid(&[4, 4], 36, 13).columns[0].lines.len(), 11);
        assert_eq!(laid(&[4, 4], 36, 12).columns[0].lines.len(), 10);
        let bare = laid(&[4, 4], 36, 11);
        assert!(bare.columns[0].lines.iter().all(|l| l.entry.is_some()));
        assert_eq!((bare.columns[0].lines.len(), bare.left_out), (8, 0));
        assert_eq!(laid(&[4, 4], 30, 8).left_out, 2);
    }

    /// Too narrow for two columns as they are: the labels wrap, and every row
    /// is still there under its heading.
    #[test]
    fn labels_wrap_where_that_keeps_every_row() {
        let layout = laid(&[6, 6], 56, 15);
        assert_eq!((layout.columns.len(), layout.left_out), (2, 0));
        assert!(layout.columns[0].label_w < display_width(LABEL));
        assert!(layout.rect.width <= 56);
    }
}
