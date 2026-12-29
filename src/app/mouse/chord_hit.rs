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
//! top border: [`border`].

mod border;
mod fire;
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
    /// The entry this line draws: an index into the hint's rows.
    pub entry: usize,
    /// Whether this is the entry's first line, the one that carries its key.
    pub first: bool,
    /// This line's part of the entry's word-wrapped label.
    pub label: String,
}

/// Where the popup is drawn, and what each of its body lines holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChordHintLayout {
    /// The box, border included.
    pub rect: Rect,
    /// The widest key.
    pub key_w: usize,
    /// The label column: the widest label, capped at `LABEL_MAX`.
    pub label_w: usize,
    /// One cell's width, ` <key>  <label> `.
    pub col_w: usize,
    /// The top border's words, from the cell after its corner. They may be wider
    /// than the box, which ends them.
    pub border: HeadRow,
    /// The lines above the columns, each as wide as the box is inside.
    pub head: Vec<HeadRow>,
    /// How many of the first entries are the head's, drawn or not.
    said: usize,
    /// The body's columns, each its lines top to bottom.
    pub columns: Vec<Vec<HintLine>>,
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
/// rows alone aren't all on it. The box has its
/// border nudged off the pane divider's row and the split's column, since a box
/// edge on a divider merges the two rules into one line that reads as broken.
/// `None` when there is nothing to list or no room for a box: then nothing is
/// drawn, and nothing is there to hit.
pub fn chord_hint_layout(
    head: &[HeadLine],
    rows: &[(&str, &str)],
    area: Rect,
    h_divider_row: Option<u16>,
    v_divider_col: Option<u16>,
) -> Option<ChordHintLayout> {
    if rows.is_empty() || area.width < 24 || area.height < 8 {
        return None;
    }
    let said = head::entries(head);
    let keys: Vec<&str> = rows.iter().take(said).map(|(k, _)| *k).collect();
    let body = Body::new(rows, said);
    let inside = (area.width as usize).saturating_sub(2);
    let body_h = (area.height as usize).saturating_sub(2);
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
    let width = (inner_w as u16 + 2).min(area.width);
    let height = (rows_tall as u16 + 2).min(area.height);
    let cx = area.x + area.width.saturating_sub(width) / 2;
    let cy = area.y + area.height.saturating_sub(height) / 2;
    let rect = Rect {
        x: place_clear_of_line(cx, width, v_divider_col, area.x, area.right()),
        y: place_clear_of_line(cy, height, h_divider_row, area.y, area.bottom()),
        width,
        height,
    };
    Some(ChordHintLayout {
        rect,
        key_w: body.key_w,
        label_w: body.label_w + spare,
        col_w: body.col_w + spare,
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
        let mut layout = chord_hint_layout(&self.head, &rows, area, h_divider_row, v_divider_col)?;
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
    /// Those of `rows` after the first `skipped`.
    fn new(rows: &[(&str, &str)], skipped: usize) -> Self {
        let own = || rows.iter().enumerate().skip(skipped);
        let width = |text: &str| crate::ui::display_width(text);
        let key_w = own().map(|(_, (k, _))| width(k)).max().unwrap_or(0);
        let label_w = own().map(|(_, (_, l))| width(l)).max().unwrap_or(0);
        let label_w = label_w.clamp(1, LABEL_MAX);
        let cell = |(entry, (_, label)): (usize, &(&str, &str))| {
            let lines = wrap_label(label, label_w).into_iter().enumerate();
            lines
                .map(|(i, label)| HintLine {
                    entry,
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
/// line, on a line of the head or a part of the border that is no entry's, or
/// outside the box.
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
    let column = across / layout.col_w.max(1);
    let line = usize::from(row - rect.y - 1);
    let Some(line) = line.checked_sub(layout.head.len()) else {
        return layout.head[line].entry_at(across);
    };
    layout.columns.get(column)?.get(line).map(|l| l.entry)
}

/// The entry a menu's `→` (`right`) or `←` moves its highlight to from
/// `selected`: the one drawn on the line where `selected`'s first line is, in
/// the next or previous column, or that column's last when it ends above. With
/// nothing highlighted, the first entry. `None` in a one-column menu, at the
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
        return columns.first()?.first().map(|line| line.entry);
    };
    let (column, line) = columns.iter().enumerate().find_map(|(c, lines)| {
        let line = lines.iter().position(|l| l.entry == selected && l.first)?;
        Some((c, line))
    })?;
    let target = if right {
        column + 1
    } else {
        column.checked_sub(1)?
    };
    let lines = columns.get(target)?;
    lines.get(line).or_else(|| lines.last()).map(|l| l.entry)
}

/// Flow cells into columns, balancing by rendered-line count so a tall menu (or
/// one with wrapped labels) splits into columns rather than overflowing the
/// screen height. An entry never splits across columns.
fn flow_columns<T>(cells: Vec<Vec<T>>, body_h: usize, max_cols: usize) -> Vec<Vec<T>> {
    let total_lines: usize = cells.iter().map(Vec::len).sum();
    let n_cols = total_lines.div_ceil(body_h).clamp(1, max_cols);
    let target = total_lines.div_ceil(n_cols).max(1);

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
        assert_eq!((layout.key_w, layout.label_w), (2, "second entry".len()));
        assert_eq!(layout.col_w, 2 + 12 + 4);
        // One column of two lines, plus the border.
        assert_eq!(layout.rect, Rect::new((120 - 20) / 2, (24 - 4) / 2, 20, 4));
    }

    #[test]
    fn a_wrapped_label_keeps_its_key_on_its_first_line_only() {
        let long = "word ".repeat(12);
        let layout =
            chord_hint_layout(&[], &[("x", long.trim())], AREA, None, None).expect("a box");
        let lines: Vec<&HintLine> = layout.columns.iter().flatten().collect();
        assert!(lines.len() > 1, "a label past the cap wraps");
        assert!(lines[0].first);
        assert!(lines[1..].iter().all(|l| !l.first && l.entry == 0));
    }

    #[test]
    fn a_label_with_a_word_past_the_cap_stays_inside_its_column() {
        let label =
            "T=archive_container|archive_name|dsl_parse|render_markdown|highlight|jar_frame";
        let layout = chord_hint_layout(&[], &[("x", label)], AREA, None, None).expect("a box");
        let lines: Vec<&HintLine> = layout.columns.iter().flatten().collect();
        assert!(lines.len() > 1, "the word wraps");
        assert!(
            lines
                .iter()
                .all(|l| crate::ui::display_width(&l.label) <= layout.label_w),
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
            for (l, line) in column.iter().enumerate() {
                for dx in 0..layout.col_w {
                    let x = r.x + 1 + u16::try_from(c * layout.col_w + dx).unwrap();
                    let y = r.y + 1 + u16::try_from(l).unwrap();
                    assert_eq!(entry_at(&layout, x, y), Some(line.entry), "({x}, {y})");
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
            let tall = columns.iter().map(Vec::len).max().unwrap_or(0);
            let drawn = columns.len() * layout.col_w <= usize::from(layout.rect.width) - 2
                && layout.head.len() + tall <= usize::from(layout.rect.height) - 2;
            drawn && columns.iter().map(Vec::len).sum::<usize>() == lines
        };
        let lines = Body::new(&own, 0).cells.iter().map(Vec::len).sum();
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
