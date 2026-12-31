//! The which-key popup's geometry: where its box sits and which entry each of
//! its body lines draws.
//!
//! **`chord_hint_layout` is the single source of truth for the popup's
//! geometry**, and [`ChordHint::laid_out`] adds its border's words. That is what
//! the renderer draws (`render/overlays.rs`), what the mouse goes by, which
//! gives a click on the box to the menu instead of to whatever the layout says
//! lies beneath it, and what a menu's `←`/`→` goes by, which [`entry_across`]
//! moves over the columns drawn. The rule [`super::tab_hit`] states for the tab bar
//! holds here: a hit-test that re-derived the box would drift from the one
//! drawn, and a click aimed at the menu would land beside it.
//!
//! A menu may say who claimed its entry above its rows: [`head`], or in its
//! top border: [`border`]. A long popup's rows are under headings: [`groups`].

mod border;
mod fire;
pub(in crate::app) mod groups;
pub(in crate::app) mod head;

use ratatui::layout::Rect;

use crate::app::ChordHint;
use crate::app::menus::About;
use crate::app::render::overlays::{place_clear_of_line, wrap_label};
use head::{HeadLine, HeadRow};

/// The label column's cap: a verbose entry wraps instead of widening the box
/// past a comfortable size.
const LABEL_MAX: usize = 38;

/// One body line of the popup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HintLine {
    /// The entry this line draws: an index into the hint's rows. `None` for a
    /// heading and for the blank line over one, which nothing fires.
    pub entry: Option<usize>,
    /// Whether this is the entry's first line, the one that carries its key.
    pub first: bool,
    /// This line's part of the entry's word-wrapped label, or the heading.
    pub label: String,
}

impl HintLine {
    /// A line that is no entry's.
    fn said(words: &str) -> Self {
        Self {
            entry: None,
            first: false,
            label: words.to_owned(),
        }
    }
}

/// One column of the popup's body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HintColumn {
    /// The widest key.
    pub key_w: usize,
    /// The widest label, capped at `LABEL_MAX`.
    pub label_w: usize,
    /// Top to bottom.
    pub lines: Vec<HintLine>,
}

impl HintColumn {
    /// One cell's width, ` <key>  <label> `.
    pub const fn width(&self) -> usize {
        self.key_w + self.label_w + 4
    }
}

/// Where the popup is drawn, and what each of its body lines holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChordHintLayout {
    /// The box, border included.
    pub rect: Rect,
    /// The top border's words, from the cell after its corner. They may be wider
    /// than the box, which ends them.
    pub border: HeadRow,
    /// The lines above the columns, each as wide as the box is inside.
    pub head: Vec<HeadRow>,
    /// How many of the first entries are the head's, drawn or not.
    said: usize,
    /// The body's columns, left to right.
    pub columns: Vec<HintColumn>,
    /// How many of the columns' entries the box has no room for.
    pub left_out: usize,
}

/// What the box says of `n` rows it has no room for; `None` where it has them all.
pub fn not_shown(n: usize) -> Option<String> {
    match n {
        0 => None,
        1 => Some(" 1 key not shown ".to_owned()),
        n => Some(format!(" {n} keys not shown ")),
    }
}

/// The cells inside a box's border.
#[derive(Debug, Clone, Copy)]
struct Room {
    w: usize,
    h: usize,
}

impl Room {
    /// What the largest box in `area` has.
    fn inside(area: Rect) -> Self {
        Self {
            w: usize::from(area.width).saturating_sub(2),
            h: usize::from(area.height).saturating_sub(2),
        }
    }
}

/// Whether there is something to list and room for a box.
const fn has_room(rows: &[(&str, &str)], area: Rect) -> bool {
    !rows.is_empty() && area.width >= 24 && area.height >= 8
}

/// How many of the `entries` in `columns` have no key on a screen with `room`.
fn left_out(columns: &[HintColumn], entries: usize, room: Room) -> usize {
    let mut left = 0;
    let mut drawn = 0;
    for column in columns {
        if left + column.key_w + 1 > room.w {
            break;
        }
        drawn += (column.lines.iter().take(room.h))
            .filter(|line| line.first)
            .count();
        left += column.width();
    }
    entries - drawn
}

/// A box of `inner_w` by `inner_h` cells in its border, centred in `area`. Its
/// border is nudged off the pane divider's row and the split's column, since a
/// box edge on a divider merges the two rules into one line that reads as
/// broken.
fn placed(
    inner_w: usize,
    inner_h: usize,
    area: Rect,
    h_divider_row: Option<u16>,
    v_divider_col: Option<u16>,
) -> Rect {
    let width = (inner_w as u16 + 2).min(area.width);
    let height = (inner_h as u16 + 2).min(area.height);
    let cx = area.x + area.width.saturating_sub(width) / 2;
    let cy = area.y + area.height.saturating_sub(height) / 2;
    Rect {
        x: place_clear_of_line(cx, width, v_divider_col, area.x, area.right()),
        y: place_clear_of_line(cy, height, h_divider_row, area.y, area.bottom()),
        width,
        height,
    }
}

impl ChordHintLayout {
    /// Whether `entry` is one of the head's that has no line on this screen, or
    /// no letter of it on a narrow one.
    pub fn hides(&self, entry: usize) -> bool {
        let mut parts = self.head.iter().flat_map(|row| &row.parts);
        let mut is_drawn =
            || parts.any(|part| part.entry == Some(entry) && !part.text.trim().is_empty());
        entry < self.said && !is_drawn()
    }
}

/// Lay `rows` (`(keys, label)` per entry) out in a box centred in `area`, under
/// `head`, whose entries are the first of them. The head takes the tallest of
/// its [`head::forms`] that leaves every row on the screen, and none where the
/// rows alone aren't all on it. `None` when there is nothing to list or no room for a box: then nothing is
/// drawn, and nothing is there to hit.
pub fn chord_hint_layout(
    head: &[HeadLine],
    rows: &[(&str, &str)],
    area: Rect,
    h_divider_row: Option<u16>,
    v_divider_col: Option<u16>,
) -> Option<ChordHintLayout> {
    if !has_room(rows, area) {
        return None;
    }
    let said = head::entries(head);
    let keys: Vec<&str> = rows.iter().take(said).map(|(k, _)| *k).collect();
    let body = Body::new(rows, said, LABEL_MAX);
    let room = Room::inside(area);
    let (inside, body_h) = (room.w, room.h);
    let max_cols = (inside / body.col_w.max(1)).max(1);
    let flow = |left: usize| flow_columns(body.cells.clone(), left.max(1), max_cols);
    // The rows' columns under a head of `lines`, if all of them are on screen.
    let under = |lines: usize| {
        let left = body_h.checked_sub(lines)?;
        let columns = flow(left);
        let tall = columns.iter().map(Vec::len).max().unwrap_or(0);
        (tall <= left && columns.len() <= max_cols).then_some(columns)
    };
    let mut forms = head::forms(head).into_iter();
    let fitted = under(0).map(|alone| {
        let fitted = forms.find_map(|form| under(form.len()).map(|columns| (form, columns)));
        fitted.unwrap_or_else(|| (Vec::new(), alone))
    });
    let (head, columns) = fitted.unwrap_or_else(|| (Vec::new(), flow(body_h)));
    let rows_tall = head.len() + columns.iter().map(Vec::len).max().unwrap_or(0);

    let n = columns.len();
    let inner_w = (n * body.col_w)
        .max(head::wanted(&head, &keys))
        .min(inside.max(1));
    // A lone column is as wide as the lines above it, so its highlight is too.
    let spare = if n == 1 {
        inner_w.saturating_sub(body.col_w)
    } else {
        0
    };
    let column = |lines| HintColumn {
        key_w: body.key_w,
        label_w: body.label_w + spare,
        lines,
    };
    let columns: Vec<HintColumn> = columns.into_iter().map(column).collect();
    let under_head = Room {
        h: body_h - head.len(),
        ..room
    };
    Some(ChordHintLayout {
        rect: placed(inner_w, rows_tall, area, h_divider_row, v_divider_col),
        left_out: left_out(&columns, rows.len() - said, under_head),
        border: HeadRow::default(),
        head: head::lay_out(&head, &keys, inner_w),
        said,
        columns,
    })
}

impl ChordHint {
    /// The popup laid out by [`chord_hint_layout`], its border too: what is drawn
    /// and what a click hits.
    pub(in crate::app) fn laid_out(
        &self,
        area: Rect,
        h_divider_row: Option<u16>,
        v_divider_col: Option<u16>,
    ) -> Option<ChordHintLayout> {
        let rows = self.row_refs();
        let mut layout = if self.headings.is_empty() {
            chord_hint_layout(&self.head, &rows, area, h_divider_row, v_divider_col)?
        } else {
            groups::layout(&rows, &self.headings, area, h_divider_row, v_divider_col)?
        };
        let unsaid: &[HeadLine] = if layout.head.is_empty() {
            &self.head
        } else {
            &[]
        };
        let keys: Vec<&str> = rows.iter().take(layout.said).map(|(k, _)| *k).collect();
        let about = self.menu.as_ref().and_then(|menu| menu.about.as_ref());
        let name = about.and_then(About::entry_name).unwrap_or(&self.title);
        let width = usize::from(layout.rect.width).saturating_sub(2);
        layout.border = border::lay_out(&self.title, name, unsaid, &keys, width);
        Some(layout)
    }
}

/// The entries that flow into columns, before they do.
struct Body {
    key_w: usize,
    label_w: usize,
    col_w: usize,
    /// One cell per entry: its label word-wrapped to `label_w` across as many
    /// lines as it needs.
    cells: Vec<Vec<HintLine>>,
}

impl Body {
    /// Those of `rows` after the first `skipped`, their labels wrapped to
    /// `label_max` where they are wider.
    fn new(rows: &[(&str, &str)], skipped: usize, label_max: usize) -> Self {
        let own = || rows.iter().enumerate().skip(skipped);
        let width = |text: &str| crate::ui::display_width(text);
        let key_w = own().map(|(_, (k, _))| width(k)).max().unwrap_or(0);
        let label_w = own().map(|(_, (_, l))| width(l)).max().unwrap_or(0);
        let label_w = label_w.clamp(1, label_max);
        let cell = |(entry, (_, label)): (usize, &(&str, &str))| {
            let lines = wrap_label(label, label_w).into_iter().enumerate();
            lines
                .map(|(i, label)| HintLine {
                    entry: Some(entry),
                    first: i == 0,
                    label,
                })
                .collect()
        };
        Self {
            key_w,
            label_w,
            col_w: key_w + label_w + 4,
            cells: own().map(cell).collect(),
        }
    }
}

/// The entry drawn at (`col`, `row`): the cell under a click, mapped through
/// the same columns the renderer stitches. `None` past a column's last
/// line, on a heading, on a line of the head or a part of the border that is no
/// entry's, or outside the box.
pub fn entry_at(layout: &ChordHintLayout, col: u16, row: u16) -> Option<usize> {
    let rect = layout.rect;
    let inside = col > rect.x
        && row >= rect.y
        && col < rect.right().saturating_sub(1)
        && row < rect.bottom().saturating_sub(1);
    if !inside {
        return None;
    }
    let across = usize::from(col - rect.x - 1);
    if row == rect.y {
        return layout.border.entry_at(across);
    }
    let line = usize::from(row - rect.y - 1);
    let Some(line) = line.checked_sub(layout.head.len()) else {
        return layout.head[line].entry_at(across);
    };
    let mut end = 0;
    let column = layout.columns.iter().find(|column| {
        end += column.width();
        across < end
    })?;
    column.lines.get(line)?.entry
}

/// The entry a menu's `→` (`right`) or `←` moves its highlight to from
/// `selected`: the one drawn on the line where `selected`'s first line is, in
/// the next or previous column, or the nearest one below a heading there, or that
/// column's last when it ends above. With nothing highlighted, the first entry. `None` in a one-column menu, at the
/// outer column the arrow points past, or for an entry not drawn.
pub fn entry_across(
    layout: &ChordHintLayout,
    selected: Option<usize>,
    right: bool,
) -> Option<usize> {
    let columns = &layout.columns;
    if columns.len() < 2 {
        return None;
    }
    let Some(selected) = selected else {
        return columns.first()?.lines.iter().find_map(|line| line.entry);
    };
    let (column, line) = columns.iter().enumerate().find_map(|(c, column)| {
        let mut lines = column.lines.iter();
        let line = lines.position(|l| l.entry == Some(selected) && l.first)?;
        Some((c, line))
    })?;
    let target = if right {
        column + 1
    } else {
        column.checked_sub(1)?
    };
    let lines = &columns.get(target)?.lines;
    let from_there = lines.iter().skip(line);
    from_there
        .chain(lines.iter().rev())
        .find_map(|line| line.entry)
}

/// Flow cells into columns, balancing by rendered-line count so a tall menu (or
/// one with wrapped labels) splits into columns rather than overflowing the
/// screen height. An entry never splits across columns.
fn flow_columns<T>(cells: Vec<Vec<T>>, body_h: usize, max_cols: usize) -> Vec<Vec<T>> {
    let total_lines: usize = cells.iter().map(Vec::len).sum();
    let n_cols = total_lines.div_ceil(body_h).clamp(1, max_cols);
    fill_columns(cells, total_lines.div_ceil(n_cols).max(1))
}

/// Fill columns of `target` lines with `cells`, one after the other.
fn fill_columns<T>(cells: Vec<Vec<T>>, target: usize) -> Vec<Vec<T>> {
    let mut columns = Vec::new();
    let mut cur = Vec::new();
    for cell in cells {
        if !cur.is_empty() && cur.len() + cell.len() > target {
            columns.push(std::mem::take(&mut cur));
        }
        cur.extend(cell);
    }
    if !cur.is_empty() {
        columns.push(cur);
    }
    columns
}

#[cfg(test)]
mod tests {
    use super::*;

    const AREA: Rect = Rect::new(0, 0, 120, 24);
    const ROWS: [(&str, &str); 2] = [("a", "first"), ("bb", "second entry")];

    #[test]
    fn the_box_is_centred_and_sized_to_its_entries() {
        let layout = chord_hint_layout(&[], &ROWS, AREA, None, None).expect("room for a box");
        let column = &layout.columns[0];
        assert_eq!((column.key_w, column.label_w), (2, "second entry".len()));
        assert_eq!(column.width(), 2 + 12 + 4);
        // One column of two lines, plus the border.
        assert_eq!(layout.rect, Rect::new((120 - 20) / 2, (24 - 4) / 2, 20, 4));
    }

    #[test]
    fn a_wrapped_label_keeps_its_key_on_its_first_line_only() {
        let long = "word ".repeat(12);
        let layout =
            chord_hint_layout(&[], &[("x", long.trim())], AREA, None, None).expect("a box");
        let lines: Vec<&HintLine> = layout.columns.iter().flat_map(|c| &c.lines).collect();
        assert!(lines.len() > 1, "a label past the cap wraps");
        assert!(lines[0].first);
        assert!(lines[1..].iter().all(|l| !l.first && l.entry == Some(0)));
    }

    #[test]
    fn a_label_with_a_word_past_the_cap_stays_inside_its_column() {
        let label =
            "T=archive_container|archive_name|dsl_parse|render_markdown|highlight|jar_frame";
        let layout = chord_hint_layout(&[], &[("x", label)], AREA, None, None).expect("a box");
        let lines: Vec<&HintLine> = layout.columns.iter().flat_map(|c| &c.lines).collect();
        assert!(lines.len() > 1, "the word wraps");
        assert!(
            lines
                .iter()
                .all(|l| crate::ui::display_width(&l.label) <= layout.columns[0].label_w),
            "no line runs past the label column: {lines:?}"
        );
    }

    #[test]
    fn the_box_steps_off_a_divider_its_edge_would_land_on() {
        let centred = chord_hint_layout(&[], &ROWS, AREA, None, None)
            .expect("a box")
            .rect;
        let nudged = chord_hint_layout(&[], &ROWS, AREA, Some(centred.y), Some(centred.x))
            .expect("a box")
            .rect;
        assert_ne!(nudged.x, centred.x, "off the split's column");
        assert_ne!(nudged.y, centred.y, "off the divider's row");
        assert_eq!(
            (nudged.width, nudged.height),
            (centred.width, centred.height)
        );
    }

    /// Every body cell of a multi-column menu maps to the entry drawn there,
    /// column by column, and the border maps to none: the column packing is
    /// where a re-derived hit-test would drift.
    #[test]
    fn a_click_maps_to_the_entry_drawn_under_it_in_every_column() {
        let labels: Vec<String> = (0..30).map(|i| format!("entry {i}")).collect();
        let rows: Vec<(&str, &str)> = labels.iter().map(|l| ("k", l.as_str())).collect();
        let layout = chord_hint_layout(&[], &rows, AREA, None, None).expect("a box");
        assert!(
            layout.columns.len() > 1,
            "premise: thirty rows need two columns"
        );
        let r = layout.rect;
        for (c, column) in layout.columns.iter().enumerate() {
            for (l, line) in column.lines.iter().enumerate() {
                for dx in 0..column.width() {
                    let x = r.x + 1 + u16::try_from(c * column.width() + dx).unwrap();
                    let y = r.y + 1 + u16::try_from(l).unwrap();
                    assert_eq!(entry_at(&layout, x, y), line.entry, "({x}, {y})");
                }
            }
        }
        for x in r.x..r.right() {
            assert_eq!(entry_at(&layout, x, r.y), None, "the top border");
            assert_eq!(
                entry_at(&layout, x, r.bottom() - 1),
                None,
                "the bottom border"
            );
        }
        assert_eq!(entry_at(&layout, r.x, r.y + 1), None, "the left border");
    }

    #[test]
    fn there_is_no_box_without_rows_or_room() {
        assert!(chord_hint_layout(&[], &[], AREA, None, None).is_none());
        assert!(chord_hint_layout(&[], &ROWS, Rect::new(0, 0, 23, 24), None, None).is_none());
        assert!(chord_hint_layout(&[], &ROWS, Rect::new(0, 0, 120, 7), None, None).is_none());
    }

    /// On every screen as wide as a column that has room for all the rows alone,
    /// all of them are there under any head too, in one column or several.
    #[test]
    fn a_head_never_takes_a_row_off_the_screen() {
        let agents = 5;
        let agent = |entry| HeadLine::Agent {
            entry,
            name: "claude".to_owned(),
            facts: head::Facts::default(),
        };
        let paths = |entry| HeadLine::Paths {
            entry,
            paths: vec!["a.rs".to_owned()],
        };
        let mut head = vec![HeadLine::Heading("Claimed inside by:")];
        head.extend((0..agents).flat_map(|n| [agent(n), paths(n)]));
        let (entry, more) = (agents, 0);
        head.extend([HeadLine::More { entry, more }, HeadLine::Rule]);
        let long = "a label with words enough to take two lines or three of its column";
        let own = (0..20).map(|n| ("k", if n % 3 == 0 { long } else { "a row" }));
        let own: Vec<(&str, &str)> = own.collect();
        let mut rows = vec![("", ""); agents + 1];
        rows.extend(&own);
        let is_whole = |layout: &ChordHintLayout, lines: usize| {
            let columns = &layout.columns;
            let tall = columns.iter().map(|c| c.lines.len()).max().unwrap_or(0);
            let wide: usize = columns.iter().map(HintColumn::width).sum();
            let drawn = wide <= usize::from(layout.rect.width) - 2
                && layout.head.len() + tall <= usize::from(layout.rect.height) - 2;
            drawn && columns.iter().map(|c| c.lines.len()).sum::<usize>() == lines
        };
        let lines = Body::new(&own, 0, LABEL_MAX)
            .cells
            .iter()
            .map(Vec::len)
            .sum();
        let (mut whole, mut brief) = (0, 0);
        for (w, h) in (45..200).flat_map(|w| (8..60).map(move |h| (w, h))) {
            let area = Rect::new(0, 0, w, h);
            let alone = chord_hint_layout(&[], &own, area, None, None).unwrap();
            let with = chord_hint_layout(&head, &rows, area, None, None).unwrap();
            if is_whole(&alone, lines) {
                assert!(is_whole(&with, lines), "{w}x{h}: {with:?}");
                whole += 1;
                brief += usize::from(with.head.len() < head.len() - 1);
            } else {
                assert!(with.head.is_empty(), "{w}x{h}: {with:?}");
            }
        }
        assert!(whole > 1000 && brief > 100, "premise: {whole}, {brief}");
    }
}
