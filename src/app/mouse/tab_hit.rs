//! Pure divider tab-bar layout: column widths, and which tab a pointer column
//! falls in.
//!
//! Sibling of [`super::route`]'s `region_at` — that hit-tests the pointer
//! against `FrameLayout`'s rects, this resolves the finer question of *which
//! tab* within the divider's one row.
//!
//! **`tab_widths` is the single source of truth for the tab bar's geometry**,
//! consumed by both the renderer (`render/chrome.rs`, for its advance and
//! overflow break) and the hit-test here. Deriving the widths twice is the
//! obvious shortcut and it silently breaks: any drift makes a click land on the
//! neighbouring tab, and only for the tabs *after* the one that drifted — which
//! reads as "clicks are off by one sometimes" rather than as a width bug.

use crate::pane::tabs::{PaneTabs, TabEntry};
use crate::ui::theme::PROD_WIDTH;
use unicode_segmentation::UnicodeSegmentation;

/// A tab's clickable extent on the divider: absolute screen columns
/// `start..end`, end exclusive.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TabSpan {
    pub index: usize,
    pub start: u16,
    pub end: u16,
}

/// One tab's fitted geometry: its total width in display columns and the
/// exact label text (padding spaces included, as they survived the fit) the
/// renderer must paint.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TabCell {
    /// 0 for a tab that isn't drawn ([`PRODUCTION`]).
    pub width: u16,
    pub label_text: String,
    /// [`PRODUCTION`] stands before its number.
    pub marked: bool,
}

/// What a tab's label adds while its jar answers nothing.
pub const NOT_ANSWERING: &str = "not answering";
/// What the tab bar says of a tab that holds what was typed until its program
/// takes it.
pub const INPUT_HELD: &str = "input held";

/// What it adds while the tab waits for a host that can't be reached.
pub const HOST_AWAY: &str = "host away";

/// What it adds while the tab waits for a host the user disconnected.
pub const HOST_CUT_OFF: &str = "disconnected";

/// What stands before the number of a tab on a production host, never cropped. Where the
/// bar has no room for every tab and its mark, the active tab alone keeps it, and
/// where there is none for that, the tabs furthest from it go.
pub const PRODUCTION: &str = crate::ui::theme::PROD;

/// Fit every tab into `bar_width` display columns — the bar never overflows
/// and drops a tab only for the mark of the active one.
///
/// Mirrors what `render_divider` paints for each tab: the `─` separator, the
/// mark of one `is_production` says is on a production host, the `[N]` bracket,
/// exactly one status cell, and the (possibly cropped) label.
///
/// The status cell is one column for every tab except a suspended one, whose
/// 💤 is two columns wide — the one deliberate width difference in the bar (a
/// sticky toggle, unlike the per-frame flicker the reserved blank prevents).
///
/// When the natural layout overflows, columns are reclaimed in three stages:
/// 1. **Padding spaces first** (trailing then leading, rightmost tab first) —
///    uneven spacing across tabs is accepted; only as many spaces go as needed.
/// 2. **Then letters from the longest label**, one column at a time — which
///    converges the labels toward equal length, then shrinks them together.
/// 3. **Then names whose crops fit another are told apart** (`tell_apart`), each
///    within the columns the fit gave it. What a label says of its tab after the
///    name goes before the name does, and tells no two apart (#2685).
///
/// While the active tab holds lines, the bar leaves room to say so
/// (`app::held_lines`).
///
/// Only if the fixed chrome alone (`─[N]` + status cells) exceeds the bar do
/// tabs still drop, via the overflow break in `tab_spans` / the renderer.
pub fn tab_layout(
    tabs: &PaneTabs,
    is_scrolling: bool,
    bar_width: u16,
    is_production: impl Fn(&TabEntry) -> bool,
) -> Vec<TabCell> {
    let active = tabs.active_index();
    let (names, items): (Vec<String>, Vec<(usize, String)>) = tabs
        .tabs()
        .iter()
        .enumerate()
        .map(|(i, entry)| {
            // The active tab's label is uppercased in scroll mode, and case can
            // change display width (ß → SS), so measure the label spyc will
            // actually paint rather than the stored one.
            let name = if i == active && is_scrolling {
                entry.info.shown_label().to_uppercase()
            } else {
                entry.info.shown_label()
            };
            // A live tab whose jar answers nothing says so, as does one that
            // waits for its host.
            let label = if entry.pane.not_answering() {
                format!("{name} [{NOT_ANSWERING}]")
            } else if entry.host_cut_off() {
                format!("{name} [{HOST_CUT_OFF}]")
            } else if entry.host_away() {
                format!("{name} [{HOST_AWAY}]")
            } else if entry.pane.holds_input()
                && !entry.pane.left_for_good()
                // The bar's own line says it.
                && !(i == active && entry.pane.lines_held().is_some())
            {
                format!("{name} [{INPUT_HELD}]")
            } else {
                name.clone()
            };
            let cell = if entry.info.shown_suspended() { 2 } else { 1 };
            let fixed = 1 // "─" separator
                + crate::ui::display_width(&format!("[{}]", i + 1))
                + cell;
            (name, (fixed, label))
        })
        .unzip();
    let held = crate::app::held_lines::left_by_the_tabs(tabs, bar_width);
    let bar_width = bar_width.saturating_sub(held);
    let mut marked: Vec<bool> = tabs.tabs().iter().map(is_production).collect();
    let marks = marked.iter().filter(|m| **m).count() * PROD_WIDTH;
    if items.iter().map(|(fixed, _)| fixed).sum::<usize>() + marks > usize::from(bar_width) {
        for (i, mark) in marked.iter_mut().enumerate() {
            *mark &= i == active;
        }
    }
    let mark_width = |mark: bool| if mark { PROD_WIDTH } else { 0 };
    let with_marks: Vec<(usize, String)> = items
        .into_iter()
        .zip(&marked)
        .map(|((fixed, label), &mark)| (fixed + mark_width(mark), label))
        .collect();
    let shown = if marked.get(active) == Some(&true) {
        let widths: Vec<usize> = with_marks.iter().map(|(fixed, _)| *fixed).collect();
        around(active, &widths, usize::from(bar_width))
    } else {
        0..with_marks.len()
    };
    let before = shown.start;
    let items = with_marks.into_iter().take(shown.end).skip(before);
    let fitted = fit_tabs(items.collect(), &names[shown.clone()], bar_width);
    let mut cells = vec![TabCell::default(); marked.len()];
    for (cell, fitted) in cells[shown].iter_mut().zip(fitted) {
        *cell = fitted;
    }
    for (cell, mark) in cells.iter_mut().zip(marked) {
        cell.marked = mark;
    }
    cells
}

/// Which of the tabs, `widths` their widths with no label, have a place in `bar`
/// columns with the `active` one, as many as there can be: the one furthest from it
/// goes first.
fn around(active: usize, widths: &[usize], bar: usize) -> std::ops::Range<usize> {
    let mut shown = 0..widths.len();
    while shown.len() > 1 && widths[shown.clone()].iter().sum::<usize>() > bar {
        if active - shown.start > shown.end - 1 - active {
            shown.start += 1;
        } else {
            shown.end -= 1;
        }
    }
    shown
}

/// The pure fit itself: `items` is each tab's fixed chrome width (`─[N]` +
/// status cell) and its painted label, and `names` what each label begins with,
/// before what it says of the tab. Split out from [`tab_layout`] so the
/// algorithm is unit-testable without spawning a pty behind a `PaneTabs`.
fn fit_tabs(items: Vec<(usize, String)>, names: &[String], bar_width: u16) -> Vec<TabCell> {
    struct Fit {
        fixed: usize,
        label: String,
        lpad: bool,
        rpad: bool,
    }
    let mut fits: Vec<Fit> = items
        .into_iter()
        .map(|(fixed, label)| Fit {
            fixed,
            label,
            lpad: true,
            rpad: true,
        })
        .collect();
    let total = |fits: &[Fit]| -> usize {
        fits.iter()
            .map(|f| {
                f.fixed
                    + usize::from(f.lpad)
                    + crate::ui::display_width(&f.label)
                    + usize::from(f.rpad)
            })
            .sum()
    };
    let bar = bar_width as usize;
    // Stage 1: crop padding spaces, trailing before leading, right to left.
    'spaces: for trailing in [true, false] {
        for i in (0..fits.len()).rev() {
            if total(&fits) <= bar {
                break 'spaces;
            }
            if trailing {
                fits[i].rpad = false;
            } else {
                fits[i].lpad = false;
            }
        }
    }
    // Stage 2: shave one display column off the currently-longest label until
    // it fits (or every label is gone — fixed chrome alone overflows).
    // Eligibility and the cut are both in COLUMNS: a label that is non-empty
    // in bytes but zero columns wide (a lone ZWSP) can't shrink, and filtering
    // on `is_empty` would select it forever. Cutting on grapheme clusters
    // (`display_truncate`) keeps the width the fit sums equal to the width
    // the terminal draws.
    while total(&fits) > bar {
        let Some(longest) = fits
            .iter_mut()
            .filter(|f| crate::ui::display_width(&f.label) > 0)
            .max_by_key(|f| crate::ui::display_width(&f.label))
        else {
            break;
        };
        let target = crate::ui::display_width(&longest.label).saturating_sub(1);
        longest.label = crate::ui::display_truncate(&longest.label, target).to_string();
    }
    // Stage 3: the names whose crops fit another too, cropped to what differs.
    // One with room for all of its name needs nothing else to tell it.
    let cut = |(fit, name): (&Fit, &String)| {
        let whole = fit.label.starts_with(name.as_str());
        if whole { name } else { &fit.label }.clone()
    };
    let was: Vec<String> = fits.iter().zip(names).map(cut).collect();
    let mut crops = was.clone();
    tell_apart(names, &mut crops);
    for ((fit, crop), was) in fits.iter_mut().zip(crops).zip(was) {
        if crop != was {
            fit.label = crop;
        }
    }
    fits.into_iter()
        .map(|f| {
            let label_text = format!(
                "{}{}{}",
                if f.lpad { " " } else { "" },
                f.label,
                if f.rpad { " " } else { "" }
            );
            TabCell {
                width: u16::try_from(f.fixed + crate::ui::display_width(&label_text))
                    .unwrap_or(u16::MAX),
                label_text,
                marked: false,
            }
        })
        .collect()
}

/// Between a label's words: where a crop would rather begin.
const SEAMS: [&str; 6] = [" ", "-", "_", "/", ".", ":"];

/// A head shorter than this many columns says too little to go before a tail
/// that has room left over.
const HEAD: usize = 3;

/// A label the fit has cropped, or left whole.
struct Label<'a> {
    clusters: Vec<&'a str>,
    /// How many of its clusters its crop shows, from the first. A space at the
    /// end shows nothing.
    kept: usize,
    /// The columns its crop has.
    width: usize,
}

impl<'a> Label<'a> {
    fn new(label: &'a str, crop: &str) -> Self {
        Self {
            clusters: label.trim_end().graphemes(true).collect(),
            kept: crop.trim_end().graphemes(true).count(),
            width: crate::ui::display_width(crop),
        }
    }

    /// How many clusters both begin with, whatever their case: a scrolled
    /// tab's label is drawn in capitals.
    fn shared(&self, other: &Self) -> usize {
        let pairs = self.clusters.iter().zip(&other.clusters);
        pairs
            .take_while(|(a, b)| a.to_lowercase() == b.to_lowercase())
            .count()
    }

    fn is_same(&self, other: &Self) -> bool {
        let len = self.clusters.len();
        len == other.clusters.len() && self.shared(other) == len
    }

    /// Whether its crop stops before where the two part, so that it fits `other`
    /// too. The start that `other` goes on from has nowhere further to go.
    fn falls_short(&self, other: &Self) -> bool {
        (self.kept..self.clusters.len()).contains(&self.shared(other))
    }

    /// The first cluster that tells this label from `other`: where they part,
    /// past the seams there. The last, when `other` goes on from its end.
    fn parts_from(&self, other: &Self) -> usize {
        let at = self.shared(other);
        let past = self.clusters.iter().skip(at);
        let seams = past.take_while(|c| SEAMS.contains(*c)).count();
        (at + seams).min(self.clusters.len() - 1)
    }

    /// The start of the word cluster `at` is in, if a seam comes before it.
    fn word_of(&self, at: usize) -> Option<usize> {
        let before = self.clusters[..at].iter();
        before
            .enumerate()
            .rev()
            .find(|(_, c)| SEAMS.contains(*c))
            .map(|(i, _)| i + 1)
    }

    /// The clusters from `start` on, as many as `width` columns hold.
    fn tail(&self, start: usize, width: usize) -> String {
        let rest = self.clusters[start..].concat();
        crate::ui::display_truncate(&rest, width).to_string()
    }

    /// The crops that begin at one of `starts` and show cluster `far`, then
    /// those with a little of the label's start before it, best first. A crop
    /// of one or two columns has no room for the mark of what is left out.
    fn crops(&self, starts: &[usize], far: usize) -> Vec<String> {
        let mark = if self.width < HEAD { "" } else { "…" };
        let room = self.width - crate::ui::display_width(mark);
        let mut crops = Vec::new();
        for &start in starts {
            let tail = self.tail(start, room);
            if start + tail.graphemes(true).count() <= far {
                continue;
            }
            let spare = room - crate::ui::display_width(&tail);
            let whole = start + tail.graphemes(true).count() == self.clusters.len();
            let head = if whole && spare >= HEAD {
                self.tail(0, spare)
            } else {
                String::new()
            };
            crops.push(format!("{head}{mark}{tail}"));
        }
        let mark = if self.width <= HEAD { "" } else { "…" };
        for &start in starts {
            for upto in 1..start {
                let head = format!("{}{mark}", self.clusters[..upto].concat());
                let room = self.width.saturating_sub(crate::ui::display_width(&head));
                crops.push(format!("{head}{}", self.tail(start, room)));
            }
        }
        // Two clusters brought together can join into a wider one.
        crops.retain(|c| (1..=self.width).contains(&crate::ui::display_width(c)));
        crops
    }
}

/// Crop again the labels whose crops fit another label too, to what tells them
/// apart.
///
/// Tabs named for one project start alike, and cut to one width they all show
/// that start (#483). One that is itself the start the others share keeps its
/// crop. Each of the others shows where it parts from them, from the start of
/// that word when there is room, and with some of the label's start before it
/// when there is more, or when another tab shows the same text already. No crop
/// takes more columns than the one it replaces.
fn tell_apart(labels: &[String], crops: &mut [String]) {
    let all: Vec<Label> = labels
        .iter()
        .zip(&*crops)
        .map(|(label, crop)| Label::new(label, crop))
        .collect();
    let (mut settled, mut alike) = (Vec::new(), Vec::new());
    for (i, label) in all.iter().enumerate() {
        let parts: Vec<usize> = all
            .iter()
            .filter(|other| label.falls_short(other))
            .map(|other| label.parts_from(other))
            .collect();
        if label.width == 0 || parts.is_empty() {
            settled.push(i);
        } else {
            alike.push((i, parts));
        }
    }
    for (i, parts) in alike {
        let label = &all[i];
        let near = parts.iter().copied().min().unwrap_or_default();
        let far = parts.iter().copied().max().unwrap_or_default();
        let starts: Vec<usize> = [
            label.word_of(near),
            Some(near),
            label.word_of(far),
            Some(far),
        ]
        .into_iter()
        .flatten()
        .collect();
        let is_free = |crop: &String| {
            settled.iter().all(|&j| {
                let same = crops[j].trim_end().to_lowercase() == crop.trim_end().to_lowercase();
                !same || label.is_same(&all[j])
            })
        };
        if let Some(crop) = label.crops(&starts, far).into_iter().find(is_free) {
            crops[i] = crop;
        }
        settled.push(i);
    }
}

/// Lay the tab bar out left-to-right from `origin_x`, dropping tabs that would
/// overflow `width` — the same overflow rule the renderer applies, so a tab
/// scrolled off the divider is not clickable either.
pub fn tab_spans(origin_x: u16, width: u16, widths: &[u16]) -> Vec<TabSpan> {
    let mut spans = Vec::with_capacity(widths.len());
    let mut used: u16 = 0;
    for (index, &w) in widths.iter().enumerate().filter(|(_, w)| **w > 0) {
        // Saturating: a pathological label can't wrap the budget into "fits".
        if used.saturating_add(w) > width {
            break;
        }
        spans.push(TabSpan {
            index,
            start: origin_x.saturating_add(used),
            end: origin_x.saturating_add(used).saturating_add(w),
        });
        used = used.saturating_add(w);
    }
    spans
}

/// Which tab column `x` falls in, if any.
///
/// The leading `─` separator counts as part of its tab: it is one column, and
/// excluding it would leave a dead stripe between adjacent labels that reads as
/// a missed click.
pub fn tab_at(x: u16, spans: &[TabSpan]) -> Option<usize> {
    spans
        .iter()
        .find(|s| x >= s.start && x < s.end)
        .map(|s| s.index)
}

/// Which tab the pointer is over, given the divider's rect.
///
/// `None` when there is no divider (pane closed), the pointer is on another row,
/// or it is past the last tab — all of which must stay chrome-selectable.
pub fn tab_at_point(
    divider: Option<ratatui::layout::Rect>,
    widths: &[u16],
    col: u16,
    row: u16,
) -> Option<usize> {
    let d = divider?;
    if row < d.y || row >= d.y.saturating_add(d.height) {
        return None;
    }
    tab_at(col, &tab_spans(d.x, d.width, widths))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::layout::Rect;

    const fn divider(y: u16) -> Rect {
        Rect {
            x: 0,
            y,
            width: 80,
            height: 1,
        }
    }

    #[test]
    fn a_pointer_on_another_row_is_not_a_tab_hit() {
        assert_eq!(tab_at_point(Some(divider(10)), &[6, 6], 2, 10), Some(0));
        assert_eq!(
            tab_at_point(Some(divider(10)), &[6, 6], 2, 9),
            None,
            "row above"
        );
        assert_eq!(
            tab_at_point(Some(divider(10)), &[6, 6], 2, 11),
            None,
            "row below"
        );
    }

    /// No pane → no divider → the tab bar can't be hit at all.
    #[test]
    fn no_divider_is_never_a_tab_hit() {
        assert_eq!(tab_at_point(None, &[6], 2, 0), None);
    }

    /// The divider's tail (cwd, empty space) must fall through so it stays
    /// chrome-selectable — the whole row activating a tab would make the path
    /// uncopyable.
    #[test]
    fn the_dividers_tail_is_not_a_tab_hit() {
        assert_eq!(tab_at_point(Some(divider(0)), &[6, 6], 11, 0), Some(1));
        assert_eq!(tab_at_point(Some(divider(0)), &[6, 6], 12, 0), None, "tail");
        assert_eq!(
            tab_at_point(Some(divider(0)), &[6, 6], 79, 0),
            None,
            "far tail"
        );
    }

    #[test]
    fn spans_are_contiguous_from_the_origin() {
        let spans = tab_spans(10, 100, &[8, 6, 7]);
        assert_eq!(
            spans,
            vec![
                TabSpan {
                    index: 0,
                    start: 10,
                    end: 18
                },
                TabSpan {
                    index: 1,
                    start: 18,
                    end: 24
                },
                TabSpan {
                    index: 2,
                    start: 24,
                    end: 31
                },
            ]
        );
    }

    /// A tab the renderer dropped for overflow must not be clickable — else a
    /// click in the divider's empty tail activates an invisible tab.
    #[test]
    fn overflow_drops_the_tabs_the_renderer_drops() {
        let spans = tab_spans(0, 15, &[8, 6, 7]);
        assert_eq!(spans.len(), 2, "third tab overflows 15 cols: {spans:?}");
        assert_eq!(spans[1].end, 14);
        assert_eq!(tab_at(14, &spans), None, "past the last tab: no hit");
    }

    #[test]
    fn hit_test_maps_every_column_of_a_tab_including_its_separator() {
        let spans = tab_spans(5, 100, &[4, 4]);
        for x in 5..9 {
            assert_eq!(tab_at(x, &spans), Some(0), "col {x}");
        }
        for x in 9..13 {
            assert_eq!(tab_at(x, &spans), Some(1), "col {x}");
        }
        assert_eq!(tab_at(4, &spans), None, "left of the bar");
        assert_eq!(tab_at(13, &spans), None, "right of the bar");
    }

    /// Single-digit tab: `─` + `[N]` + one status cell = 5 fixed columns.
    fn item(label: &str) -> (usize, String) {
        (5, label.to_string())
    }

    /// [`super::fit_tabs`] of tabs with nothing noted of them.
    fn fit_tabs(items: Vec<(usize, String)>, bar: u16) -> Vec<TabCell> {
        let names: Vec<String> = items.iter().map(|(_, label)| label.clone()).collect();
        super::fit_tabs(items, &names, bar)
    }

    fn bar_total(cells: &[TabCell]) -> u16 {
        cells.iter().map(|c| c.width).sum()
    }

    #[test]
    fn fit_keeps_padding_when_there_is_room() {
        let cells = fit_tabs(vec![item("claude"), item("bash")], 80);
        assert_eq!(cells[0].label_text, " claude ");
        assert_eq!(cells[1].label_text, " bash ");
        assert_eq!(cells[0].width, 13);
        assert_eq!(cells[1].width, 11);
    }

    /// Two columns over: only padding spaces go (trailing first, rightmost
    /// tab first) — every letter survives, spacing ends up uneven.
    #[test]
    fn fit_crops_spaces_before_letters() {
        let cells = fit_tabs(vec![item("claude"), item("bash")], 22);
        assert_eq!(
            cells[1].label_text, " bash",
            "rightmost trailing space first"
        );
        assert_eq!(cells[0].label_text, " claude", "then the next tab's");
        assert_eq!(bar_total(&cells), 22);
    }

    /// Deep overflow: after the spaces, letters come off whichever label is
    /// currently longest, converging the labels toward equal length.
    #[test]
    fn fit_shaves_longest_label_first() {
        let cells = fit_tabs(vec![item("claude"), item("bash")], 16);
        assert_eq!(cells[0].label_text, "cla");
        assert_eq!(cells[1].label_text, "bas");
        assert_eq!(bar_total(&cells), 16);
    }

    /// The bar must never overflow, whatever the label pressure — that is the
    /// whole point of the fit (tabs used to silently drop instead).
    #[test]
    fn fit_never_overflows_the_bar() {
        let labels = [
            "coordinator",
            "discipline",
            "watercooler",
            "martlet",
            "topo-oceans",
            "codex-dev",
            "system",
            "shell",
        ];
        for bar in [200u16, 120, 80, 60, 48, 41] {
            let cells = fit_tabs(labels.iter().map(|l| item(l)).collect(), bar);
            assert_eq!(cells.len(), labels.len(), "no tab dropped at {bar}");
            assert!(
                bar_total(&cells) <= bar,
                "overflow at bar={bar}: {}",
                bar_total(&cells)
            );
        }
    }

    /// What each tab named in `labels` shows of its label in a bar `bar` wide,
    /// its padding left off.
    fn shown(labels: &[&str], bar: u16) -> Vec<String> {
        let cells = fit_tabs(labels.iter().map(|l| item(l)).collect(), bar);
        assert!(bar_total(&cells) <= bar, "overflow at {bar}: {cells:?}");
        for cell in &cells {
            let drawn = 5 + crate::ui::display_width(&cell.label_text);
            assert_eq!(usize::from(cell.width), drawn, "{cell:?}");
        }
        let text = |c: &TabCell| c.label_text.trim().to_string();
        cells.iter().map(text).collect()
    }

    const WATERCOOLERS: [&str; 3] = ["watercooler", "watercooler-cloud", "watercooler-dashboard"];

    /// #483: tabs whose labels start alike are cropped to what tells them
    /// apart, cut at a word where there is one, not all to the start they
    /// share.
    #[test]
    fn labels_that_start_alike_stay_different() {
        for (bar, want) in [
            (
                64,
                ["watercooler", "watercooler-cloud", "watercooler-dashboard"],
            ),
            (48, ["watercooler", "water…cloud", "…dashboard"]),
            (36, ["waterco", "…cloud", "…dashbo"]),
            (24, ["wat", "…cl", "…da"]),
            (18, ["w", "c", "d"]),
        ] {
            assert_eq!(shown(&WATERCOOLERS, bar), want, "at {bar}");
        }
        assert_eq!(
            shown(&["api-dash", "api-data", "zsh"], 23),
            ["…sh", "…ta", "zs"],
            "too narrow for the word, so from where they part"
        );
        assert_eq!(
            shown(&["feat/log-in", "feat/log-out", "main"], 32),
            ["feat…in", "…out", "main"]
        );
    }

    /// A crop that fits another tab's label too says no more than one that
    /// reads the same: `watercooler-d` could be either of two tabs.
    #[test]
    fn a_crop_that_fits_another_label_shows_where_it_parts() {
        let labels = [
            "watercooler",
            "watercooler-cloud",
            "watercooler-dashboard",
            "watercooler-docs",
            "zsh",
        ];
        let want = [
            "watercooler",
            "watercooler-cl",
            "watercooler-da",
            "watercoo…docs",
            "zsh",
        ];
        assert_eq!(shown(&labels, 80), want);
    }

    /// Any labels, however alike, are told apart in any bar with room to: no
    /// two that differ show the same text. Two that are the same may.
    #[test]
    fn different_labels_never_show_the_same_text() {
        let sets: [&[&str]; 6] = [
            &WATERCOOLERS,
            &["alpha-cloud", "alpha-web", "beta-cloud", "beta-web"],
            &["a-b-c", "a-b-d", "a-x", "a-b", "a"],
            &["claude", "claude", "claude [not answering]", "CLAUDE-2"],
            &["日本語-東京", "日本語-大阪", "日本語"],
            &["worktree/one", "worktree/two", "worktree/three", "bash"],
        ];
        for labels in sets {
            let tabs = labels.len() as u16;
            // Four columns a label is room for a mark, a head and a tail.
            for bar in (tabs * 9)..=160 {
                let shown = shown(labels, bar);
                for (i, a) in labels.iter().enumerate() {
                    for (j, b) in labels.iter().enumerate().skip(i + 1) {
                        let same = shown[i] == shown[j];
                        assert!(a == b || !same, "{a} and {b} at {bar}: {shown:?}");
                    }
                }
            }
        }
    }

    /// A scrolled tab's label is drawn in capitals, so two labels that differ
    /// never show texts that are alike but for case.
    #[test]
    fn labels_alike_but_for_case_are_told_apart() {
        let sets: [&[&str]; 2] = [
            &["claude-one", "CLAUDE-TWO"],
            &["Worktree/one", "worktree/two", "WORKTREE/three"],
        ];
        for labels in sets {
            let tabs = labels.len() as u16;
            for bar in (tabs * 9)..=160 {
                let shown = shown(labels, bar);
                for (i, a) in labels.iter().enumerate() {
                    for (j, b) in labels.iter().enumerate().skip(i + 1) {
                        let alike = shown[i].to_lowercase() == shown[j].to_lowercase();
                        assert!(!alike, "{a} and {b} at {bar}: {shown:?}");
                    }
                }
            }
        }
    }

    /// What each tab shows in a bar `bar` wide, each a name and what is noted of
    /// it, if anything.
    fn noted(tabs: &[(&str, &str)], bar: u16) -> Vec<String> {
        let label = |(name, note): &(&str, &str)| match *note {
            "" => (*name).to_owned(),
            note => format!("{name} [{note}]"),
        };
        let items = tabs.iter().map(|tab| item(&label(tab))).collect();
        let names: Vec<String> = tabs.iter().map(|(name, _)| (*name).to_owned()).collect();
        let cells = super::fit_tabs(items, &names, bar);
        assert!(bar_total(&cells) <= bar, "overflow at {bar}: {cells:?}");
        let text = |c: &TabCell| c.label_text.trim().to_string();
        cells.iter().map(text).collect()
    }

    /// What is noted of a tab gives way to its name: a crop that has to tell two
    /// tabs apart goes by their names alone (#2685).
    #[test]
    fn a_noted_tab_keeps_its_name() {
        let same = [("claude", ""), ("claude", NOT_ANSWERING)];
        for bar in 22..=60 {
            let shown = noted(&same, bar);
            assert!(shown[1].starts_with("claude"), "at {bar}: {shown:?}");
        }
        // Two names that start alike are still told apart.
        let alike = [("claude", ""), ("claude-2", NOT_ANSWERING)];
        assert_eq!(noted(&alike, 22), ["claude", "clau…2"]);
    }

    /// Names alike with other notes, in a bar of any width: no tab shows a note, or
    /// the start of one, before all of its name, and with room each shows both.
    #[test]
    fn a_note_shows_only_after_a_whole_name() {
        let notes = ["", NOT_ANSWERING, HOST_AWAY, HOST_CUT_OFF, INPUT_HELD];
        for name in ["claude", "watercooler-cloud", "設計の作業"] {
            let tabs = notes.map(|note| (name, note));
            for bar in 25..=200 {
                let shown = noted(&tabs, bar);
                for (text, (_, note)) in shown.iter().zip(tabs) {
                    let is_name = name.starts_with(text.as_str());
                    assert!(is_name || text.starts_with(name), "at {bar}: {shown:?}");
                    assert!(!note.is_empty() || is_name, "at {bar}: {shown:?}");
                }
            }
            let whole = noted(&tabs, 250);
            assert!(whole[1].ends_with("[not answering]"), "{whole:?}");
        }
    }

    #[test]
    fn the_bar_as_it_narrows() {
        let tabs = [
            ("claude", ""),
            ("claude", NOT_ANSWERING),
            ("zsh", HOST_AWAY),
        ];
        let rows =
            [70, 50, 40, 30, 20].map(|bar| format!("{bar}: {}", noted(&tabs, bar).join(" | ")));
        insta::assert_snapshot!(rows.join("\n"), @r"
        70: claude | claude [not answering] | zsh [host away]
        50: claude | claude [not ans | zsh [host away
        40: claude | claude [no | zsh [host
        30: claud | claud | zsh [
        20: cl | cl | z
        ");
    }

    /// Below the fixed chrome floor (8 tabs × 5 cols = 40) the labels are gone
    /// and the old overflow-drop in `tab_spans` remains the backstop.
    #[test]
    fn fit_gives_up_at_the_fixed_chrome_floor() {
        let cells = fit_tabs(vec![item("claude"), item("bash")], 8);
        assert!(cells.iter().all(|c| c.label_text.is_empty()));
        assert_eq!(bar_total(&cells), 10, "the fixed chrome itself remains");
    }

    /// A label that is non-empty in bytes but zero display columns (a lone
    /// zero-width space, a variation selector) must not wedge the shave loop:
    /// it can't be shrunk, so the fit has to look past it — and return.
    /// Reachable from `[[pane.tab]] label = "..."`, which isn't validated.
    #[test]
    fn fit_terminates_on_zero_width_label() {
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let cells = fit_tabs(vec![item("\u{200b}"), item("claude")], 8);
            let _ = tx.send(cells);
        });
        let cells = rx
            .recv_timeout(std::time::Duration::from_secs(3))
            .expect("fit_tabs never returned on a zero-width label");
        assert!(bar_total(&cells) <= 10, "fixed chrome floor holds");
    }

    /// Shaving cuts on grapheme clusters. A flag is two regional indicators
    /// drawn as one 2-column glyph; with one column left for the label it goes
    /// whole, where cutting a scalar at a time would leave a lone indicator,
    /// which the terminal draws as a letter tile.
    #[test]
    fn fit_shaves_whole_clusters() {
        let cells = fit_tabs(vec![item("\u{1f1e8}\u{1f1e6}")], 6);
        assert_eq!(cells[0].label_text, "", "a lone regional indicator is left");
        assert!(bar_total(&cells) <= 6);
    }

    #[test]
    fn no_tabs_means_no_hits() {
        let spans = tab_spans(0, 80, &[]);
        assert_eq!(spans, [] as [crate::app::mouse::tab_hit::TabSpan; 0]);
        assert_eq!(tab_at(0, &spans), None);
    }

    /// Zero width (a fully collapsed divider) must not produce a span that
    /// swallows the whole row.
    #[test]
    fn zero_width_yields_nothing() {
        assert_eq!(
            tab_spans(0, 0, &[4]),
            [] as [crate::app::mouse::tab_hit::TabSpan; 0]
        );
    }
}
