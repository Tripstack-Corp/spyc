//! The which-key popup's geometry: where its box sits and which entry each of
//! its body lines draws.
//!
//! **`chord_hint_layout` is the single source of truth for the popup's
//! geometry**, consumed by the renderer (`render/overlays.rs`), by the mouse,
//! which gives a click on the box to the menu instead of to whatever the layout
//! says lies beneath it, and by a menu's `←`/`→`, which [`entry_across`] moves
//! over the columns drawn. The rule [`super::tab_hit`] states for the tab bar
//! holds here: a hit-test that re-derived the box would drift from the one
//! drawn, and a click aimed at the menu would land beside it.

mod fire;

use ratatui::layout::Rect;

use crate::app::render::overlays::{place_clear_of_line, wrap_label};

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
    /// The body's columns, each its lines top to bottom.
    pub columns: Vec<Vec<HintLine>>,
}

/// Lay `rows` (`(keys, label)` per entry) out in a box centred in `area`, its
/// border nudged off the pane divider's row and the split's column, since a box
/// edge on a divider merges the two rules into one line that reads as broken.
/// `None` when there is nothing to list or no room for a box: then nothing is
/// drawn, and nothing is there to hit.
pub fn chord_hint_layout(
    rows: &[(&str, &str)],
    area: Rect,
    h_divider_row: Option<u16>,
    v_divider_col: Option<u16>,
) -> Option<ChordHintLayout> {
    if rows.is_empty() || area.width < 24 || area.height < 8 {
        return None;
    }
    let key_w = rows
        .iter()
        .map(|(k, _)| crate::ui::display_width(k))
        .max()
        .unwrap_or(0);
    let label_w = rows
        .iter()
        .map(|(_, l)| crate::ui::display_width(l))
        .max()
        .unwrap_or(0)
        .clamp(1, LABEL_MAX);
    let col_w = key_w + label_w + 4;
    // One cell per entry: its label word-wrapped to `label_w` across as many
    // lines as it needs.
    let cells: Vec<Vec<HintLine>> = rows
        .iter()
        .enumerate()
        .map(|(entry, (_, label))| {
            wrap_label(label, label_w)
                .into_iter()
                .enumerate()
                .map(|(i, label)| HintLine {
                    entry,
                    first: i == 0,
                    label,
                })
                .collect()
        })
        .collect();

    let body_h = (area.height as usize).saturating_sub(2).max(1);
    let max_cols = ((area.width as usize).saturating_sub(2) / col_w.max(1)).max(1);
    let columns = flow_columns(cells, body_h, max_cols);

    let n = columns.len().max(1);
    let rows_tall = columns.iter().map(Vec::len).max().unwrap_or(0);
    let width = ((n * col_w) as u16 + 2).min(area.width);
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
        key_w,
        label_w,
        col_w,
        columns,
    })
}

/// The entry drawn at (`col`, `row`): the cell under a click, mapped through
/// the same columns the renderer stitches. `None` on the border, past a
/// column's last line, or outside the box.
pub fn entry_at(layout: &ChordHintLayout, col: u16, row: u16) -> Option<usize> {
    let rect = layout.rect;
    let inside = col > rect.x
        && row > rect.y
        && col < rect.right().saturating_sub(1)
        && row < rect.bottom().saturating_sub(1);
    if !inside {
        return None;
    }
    let column = usize::from(col - rect.x - 1) / layout.col_w.max(1);
    let line = usize::from(row - rect.y - 1);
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
        let layout = chord_hint_layout(&ROWS, AREA, None, None).expect("room for a box");
        assert_eq!((layout.key_w, layout.label_w), (2, "second entry".len()));
        assert_eq!(layout.col_w, 2 + 12 + 4);
        // One column of two lines, plus the border.
        assert_eq!(layout.rect, Rect::new((120 - 20) / 2, (24 - 4) / 2, 20, 4));
    }

    #[test]
    fn a_wrapped_label_keeps_its_key_on_its_first_line_only() {
        let long = "word ".repeat(12);
        let layout = chord_hint_layout(&[("x", long.trim())], AREA, None, None).expect("a box");
        let lines: Vec<&HintLine> = layout.columns.iter().flatten().collect();
        assert!(lines.len() > 1, "a label past the cap wraps");
        assert!(lines[0].first);
        assert!(lines[1..].iter().all(|l| !l.first && l.entry == 0));
    }

    #[test]
    fn a_label_with_a_word_past_the_cap_stays_inside_its_column() {
        let label =
            "T=archive_container|archive_name|dsl_parse|render_markdown|highlight|jar_frame";
        let layout = chord_hint_layout(&[("x", label)], AREA, None, None).expect("a box");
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
        let centred = chord_hint_layout(&ROWS, AREA, None, None)
            .expect("a box")
            .rect;
        let nudged = chord_hint_layout(&ROWS, AREA, Some(centred.y), Some(centred.x))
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
        let layout = chord_hint_layout(&rows, AREA, None, None).expect("a box");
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
        assert!(chord_hint_layout(&[], AREA, None, None).is_none());
        assert!(chord_hint_layout(&ROWS, Rect::new(0, 0, 23, 24), None, None).is_none());
        assert!(chord_hint_layout(&ROWS, Rect::new(0, 0, 120, 7), None, None).is_none());
    }
}
