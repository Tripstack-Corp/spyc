//! Markdown outline folding and heading motions for the pager.
//!
//! The pure half — which lines a section owns, and what the buffer looks like
//! with some of them gone — lives in [`crate::ui::markdown::outline`]. This is
//! the `PagerView` glue: hold the unfolded document, rebuild `lines` when the
//! fold set changes, and keep the reading position anchored across the rebuild.

use std::cell::{Ref, RefCell};
use std::collections::{BTreeSet, HashMap, VecDeque};
use std::sync::Arc;

use ratatui::text::Line;

use crate::ui::markdown::{Heading, MermaidBlock, outline};

use super::PagerView;
use super::panel::Rows;

/// The unfolded rendered document, retained so a fold is a rebuild rather than
/// a re-parse.
///
/// Boxed onto `PagerView` as one field: four loose fields would all have to be
/// kept in step by hand, and three of them are meaningless without the fourth.
pub struct MarkdownFold {
    /// Every rendered line, folds ignored. The master copy.
    pub lines: Vec<Line<'static>>,
    pub headings: Vec<Heading>,
    /// Mermaid ranges against `lines` — i.e. unfolded indices.
    pub mermaid_blocks: Vec<MermaidBlock>,
    /// Indices into `headings` whose bodies are currently hidden.
    pub folded: BTreeSet<usize>,
    /// Style for the `▸ N lines` marker on a collapsed heading. Captured at
    /// construction, where the theme is already in hand — carrying it here
    /// keeps every fold operation off the theme, which the pager's key handler
    /// cannot lend out while it holds the view borrow.
    pub marker: ratatui::style::Style,
    /// The markdown itself, to lay it out for another width. Empty where there
    /// is nothing to: no headings, so no outline that comes and goes.
    pub source: Arc<str>,
    /// The columns it is laid out for.
    pub laid_for: u16,
    /// The worker that lays it out again, by the number it was given, and for
    /// how many columns.
    asked: Option<(u32, u16)>,
    /// The line of each heading and the end, as the page was opened. Empty
    /// until it is laid out again.
    opened: Vec<usize>,
    /// The reader's place when it was last laid out again, and the top row
    /// then. It holds while the view stays there: read off the lines anew each
    /// time, the place would creep up to the start of its paragraph.
    place: Option<(super::place::InSection, (usize, usize))>,
    /// The headings as the outline beside the page lists them, for the width it
    /// was last drawn at.
    pub(super) rows: RefCell<Option<Rows>>,
}

/// A page is laid out again for more columns only when it leaves this many
/// free: the width of its line numbers is a guess when it is first laid out.
const FREE: u16 = 3;

impl MarkdownFold {
    /// A page with nothing folded.
    pub const fn new(
        lines: Vec<Line<'static>>,
        headings: Vec<Heading>,
        mermaid_blocks: Vec<MermaidBlock>,
        marker: ratatui::style::Style,
        source: Arc<str>,
        laid_for: u16,
    ) -> Self {
        Self {
            lines,
            headings,
            mermaid_blocks,
            folded: BTreeSet::new(),
            marker,
            source,
            laid_for,
            asked: None,
            opened: Vec::new(),
            place: None,
            rows: RefCell::new(None),
        }
    }

    /// The headings laid out for an outline `width` columns wide.
    pub(super) fn rows_for(&self, width: usize) -> Ref<'_, Rows> {
        let fits = self.rows.borrow().as_ref().is_some_and(|r| r.is_for(width));
        if !fits {
            *self.rows.borrow_mut() = Some(Rows::new(&self.headings, width));
        }
        Ref::map(self.rows.borrow(), |rows| {
            rows.as_ref().expect("the rows were just laid out")
        })
    }
}

/// Which of the headings `now` are the `folded` ones of those there were: as
/// deep, with the same text, and the same one of several alike.
fn same_sections(was: &[Heading], folded: &BTreeSet<usize>, now: &[Heading]) -> BTreeSet<usize> {
    if folded.is_empty() {
        return BTreeSet::new();
    }
    let name = |heading: &Heading| (heading.level, heading.text.clone());
    let mut alike: HashMap<_, VecDeque<usize>> = HashMap::new();
    for (h, heading) in now.iter().enumerate() {
        alike.entry(name(heading)).or_default().push_back(h);
    }
    let mut same = |heading: &Heading| alike.get_mut(&name(heading))?.pop_front();
    let same = was.iter().enumerate().map(|(h, old)| (h, same(old)));
    same.filter(|(h, _)| folded.contains(h))
        .filter_map(|(_, now)| now)
        .collect()
}

impl PagerView {
    /// Is there an outline to list? A rendered Markdown page's headings, not
    /// while the `m` toggle is showing the source (whose line numbers are
    /// different), or a diff's files and hunks, where there are several.
    pub fn has_outline(&self) -> bool {
        self.has_headings() || self.diff.as_ref().is_some_and(|page| page.has_a_list())
    }

    /// Whether the view shows a Markdown page that has headings.
    pub fn has_headings(&self) -> bool {
        self.markdown_rendered
            && self
                .md_fold
                .as_ref()
                .is_some_and(|f| !f.headings.is_empty())
    }

    /// Fold or unfold the section the viewport is sitting in. Returns false when
    /// there is nothing to act on, so the caller can flash instead.
    ///
    /// The target is the nearest heading at or above the top visible line — the
    /// pager scrolls rather than carrying a cursor, so "the section I am reading"
    /// is the one whose heading I last passed. With front matter on top there is
    /// none, and on a page that all fits there never is: then it is
    /// [`Self::section_on_screen`].
    pub fn toggle_fold(&mut self, viewport: u16) -> bool {
        if !self.has_headings() {
            return false;
        }
        // `scroll` indexes the FOLDED buffer; the outline indexes the unfolded
        // one. Translate before asking which heading owns the line, or every
        // fold past the first lands on the wrong section. Resolved BEFORE the
        // mutable borrow below, which would otherwise lock out the read.
        let read = self.section_read().map(|h| self.shown_for(h));
        let Some(h) = read.or_else(|| self.section_on_screen(viewport)) else {
            return false;
        };
        let Some(fold) = self.md_fold.as_mut() else {
            return false;
        };
        if !fold.folded.remove(&h) {
            fold.folded.insert(h);
        }
        self.reapply_folds(Some(h), viewport);
        if read.is_none() {
            // Found on screen, not gone to: the next `za` looks again.
            self.now_reading(None);
        }
        true
    }

    /// Collapse every section (`zM`).
    pub fn fold_all(&mut self, viewport: u16) -> bool {
        if !self.has_headings() {
            return false;
        }
        let anchor = self.section_read();
        if let Some(fold) = self.md_fold.as_mut() {
            fold.folded = (0..fold.headings.len()).collect();
        }
        self.reapply_folds(anchor, viewport);
        true
    }

    /// Expand everything (`zR`).
    pub fn unfold_all(&mut self, viewport: u16) -> bool {
        if !self.has_headings() {
            return false;
        }
        let anchor = self.section_read();
        if let Some(fold) = self.md_fold.as_mut() {
            fold.folded.clear();
        }
        self.reapply_folds(anchor, viewport);
        true
    }

    /// Scroll to the next (`forward`) or previous heading. Returns false when
    /// there isn't one in that direction.
    pub fn goto_heading(&mut self, forward: bool, viewport: u16) -> bool {
        if !self.has_headings() {
            return false;
        }
        // One of the last headings, gone to, stays below the top row.
        let gone_to = self
            .section_read()
            .filter(|h| Some(*h) != self.section_at_the_top());
        let gone_to = gone_to.and_then(|h| Some(self.md_fold.as_ref()?.headings.get(h)?.line));
        let top = gone_to.unwrap_or_else(|| self.unfolded_index(self.scroll));
        let Some(fold) = self.md_fold.as_ref() else {
            return false;
        };
        // From the reader outward, to the first heading that a fold doesn't hide.
        let after = |line: usize| {
            let above = outline::heading_at_or_above(&fold.headings, line);
            above.map_or(0, |h| h + 1)
        };
        let shown = |(h, heading): (usize, &Heading)| Some((h, self.folded_row(heading.line)?));
        let target = if forward {
            let mut below = fold.headings.iter().enumerate().skip(after(top));
            below.find_map(shown)
        } else {
            let above = top.checked_sub(1).map_or(0, after);
            fold.headings[..above]
                .iter()
                .enumerate()
                .rev()
                .find_map(shown)
        };
        let Some((heading, row)) = target else {
            return false;
        };
        self.scroll = row;
        self.inside = None;
        self.clamp_scroll(viewport);
        self.now_reading(Some(heading));
        true
    }

    /// The unfolded index of folded row `row`.
    ///
    /// `md_kept` is left EMPTY while nothing is folded rather than allocating a
    /// 1:1 table for every markdown pager, so the mapping is the identity then.
    /// Both directions go through these two so no call site can forget that —
    /// `goto_heading` did, and silently found no headings at all, because
    /// `position` over an empty map matches nothing.
    pub(super) fn unfolded_index(&self, row: usize) -> usize {
        if let Some(page) = &self.diff {
            return page.line_of(row);
        }
        self.md_kept.get(row).copied().unwrap_or(row)
    }

    /// The folded row currently showing unfolded line `line`, if any.
    fn folded_row(&self, line: usize) -> Option<usize> {
        if self.md_kept.is_empty() {
            return Some(line);
        }
        #[cfg(test)]
        outline::looked_at::add(1);
        self.md_kept.binary_search(&line).ok()
    }

    /// The folded row that shows unfolded line `line`: its own, or that of the
    /// fold that hides it.
    pub(super) fn row_showing(&self, line: usize) -> usize {
        if let Some(page) = &self.diff {
            return page.row_showing(line);
        }
        if self.md_kept.is_empty() {
            return line;
        }
        let after = self.md_kept.partition_point(|&kept| kept <= line);
        after.saturating_sub(1)
    }

    /// Heading `h`, or the one whose fold hides it.
    fn shown_for(&self, h: usize) -> usize {
        let shown = || {
            let fold = self.md_fold.as_ref()?;
            let line = self.unfolded_index(self.row_showing(fold.headings.get(h)?.line));
            outline::heading_at_or_above(&fold.headings, line)
        };
        shown().unwrap_or(h)
    }

    /// The unfolded line heading `h` is on, or a diff's entry `h`.
    pub(super) fn line_of_section(&self, h: usize) -> Option<usize> {
        if let Some(page) = &self.diff {
            return Some(page.line_of_entry(h));
        }
        Some(self.md_fold.as_ref()?.headings.get(h)?.line)
    }

    /// Put heading `h` on the top row, or the fold that hides it.
    pub(super) fn show_section(&mut self, h: usize) {
        let Some(line) = self.line_of_section(h) else {
            return;
        };
        self.stop_wanting();
        self.go_to_line(self.row_showing(line));
        self.now_reading(Some(h));
    }

    /// Go to heading `h` to read there: the folds that hide it open.
    pub fn go_to_section(&mut self, h: usize) {
        self.open_the_file_of(h);
        if let Some(fold) = self.md_fold.as_mut()
            && !fold.folded.is_empty()
            && let Some(mut level) = fold.headings.get(h).map(|heading| heading.level)
        {
            let folds = fold.folded.len();
            // The sections it is in: each heading before it that is less deep
            // than all between.
            for above in (0..h).rev() {
                if fold.headings[above].level < level {
                    level = fold.headings[above].level;
                    fold.folded.remove(&above);
                }
                if level <= 1 {
                    break;
                }
            }
            if fold.folded.len() != folds {
                self.reapply_folds(Some(h), self.height_or_a_guess());
            }
        }
        self.show_section(h);
    }

    /// The heading the viewport currently sits in, in outline indices.
    pub(super) fn section_at_the_top(&self) -> Option<usize> {
        self.section_of(self.scroll)
    }

    /// The heading line `row` is under, in outline indices.
    pub(super) fn section_of(&self, row: usize) -> Option<usize> {
        if let Some(page) = &self.diff {
            return page.entry_at(page.line_of(row));
        }
        let fold = self.md_fold.as_ref()?;
        outline::heading_at_or_above(&fold.headings, self.unfolded_index(row))
    }

    /// The first folded heading on screen, else the first heading there: so
    /// after `zM` each `za` opens one more section.
    fn section_on_screen(&self, viewport: u16) -> Option<usize> {
        let fold = self.md_fold.as_ref()?;
        let shown = self.scroll..self.first_below(viewport);
        let on_screen = |h: &usize| {
            let row = self.folded_row(fold.headings[*h].line);
            row.is_some_and(|row| shown.contains(&row))
        };
        let headings = || (0..fold.headings.len()).filter(on_screen);
        headings()
            .find(|h| fold.folded.contains(h))
            .or_else(|| headings().next())
    }

    /// Rebuild `lines` from the master copy and the fold set, then put `anchor`'s
    /// heading back under the top of the viewport.
    ///
    /// Everything that indexes `lines` is rebuilt in the same pass — the kept-line
    /// map, the mermaid ranges, the search's hits and the scroll. Doing any of them
    /// lazily is how a fold would leave the diagram hit-test pointing at the wrong rows.
    fn reapply_folds(&mut self, anchor: Option<usize>, viewport: u16) {
        let Some(fold) = self.md_fold.as_ref() else {
            return;
        };
        let folded = outline::apply(&fold.lines, &fold.headings, &fold.folded, fold.marker);
        let mermaid: Vec<MermaidBlock> = fold
            .mermaid_blocks
            .iter()
            .filter_map(|b| {
                outline::remap_range(&folded.kept, &b.line_range).map(|line_range| MermaidBlock {
                    line_range,
                    source: b.source.clone(),
                })
            })
            .collect();
        let anchor_row = anchor.and_then(|h| {
            let line = self.md_fold.as_ref()?.headings.get(h)?.line;
            // Its own row, or that of the fold that hides it.
            Some(
                folded
                    .kept
                    .partition_point(|&k| k <= line)
                    .saturating_sub(1),
            )
        });
        self.lines = folded.lines.into();
        self.md_kept = folded.kept;
        self.mermaid_blocks = mermaid;
        self.scroll = anchor_row.unwrap_or(self.scroll);
        self.inside = None;
        self.clamp_scroll(viewport);
        self.now_reading(anchor);
        if let Some(fold) = self.md_fold.as_mut() {
            fold.place = None;
        }
        (self.visual, self.placement) = (None, None);
        self.find_matches_among_folds(self.is_folded());
    }

    /// Whether a section is folded away.
    pub(super) fn is_folded(&self) -> bool {
        (self.md_fold.as_ref()).is_some_and(|fold| !fold.folded.is_empty())
    }

    /// Fold the sections that are folded in `old`, the same page as it was, as
    /// far as this one has them.
    pub(super) fn fold_as(&mut self, old: &Self) {
        let (Some(fold), Some(was)) = (self.md_fold.as_mut(), old.md_fold.as_ref()) else {
            return;
        };
        fold.folded = same_sections(&was.headings, &was.folded, &fold.headings);
        if fold.folded.is_empty() {
            return;
        }
        // The folds are in the page's rendered side.
        let source = !self.markdown_rendered;
        if source {
            self.toggle_markdown();
        }
        self.reapply_folds(None, self.height_or_a_guess());
        if source {
            self.toggle_markdown();
        }
    }

    /// The row that shows what the top row of `old` did, the same file as it
    /// was: the same line of it, or in a page laid out for another width the one
    /// that holds the same text.
    pub(super) fn row_read_in(&self, old: &Self) -> usize {
        let line = old.reading_line();
        let rendered = self.markdown_rendered && old.markdown_rendered;
        let folds = self.md_fold.as_ref().zip(old.md_fold.as_ref());
        let Some((fold, was)) = folds.filter(|_| rendered) else {
            return line;
        };
        self.row_showing(if fold.laid_for == was.laid_for {
            old.unfolded_index(line)
        } else {
            self.line_at(old.place_in_section())
        })
    }

    /// The markdown and the columns to lay it out for, when the view as last
    /// drawn has other room for it than it is laid out for. Worker `id` is to do
    /// that. Not while one does, or while the user marks a place in the lines
    /// there are.
    pub fn ask_for_the_width(&mut self, id: u32) -> Option<(Arc<str>, u16)> {
        let has = self.last_body_w.get();
        let marks = self.visual.is_some() || self.placement.is_some() || self.is_typing_search();
        let coming = self
            .loading
            .as_ref()
            .is_some_and(super::below::Loading::has_text_to_come);
        if !self.has_headings() || self.columns > 1 || has == 0 || marks || coming {
            return None;
        }
        let fold = self.md_fold.as_mut()?;
        let fits = fold.laid_for <= has && has - fold.laid_for <= FREE;
        if fits || fold.asked.is_some() || fold.source.is_empty() {
            return None;
        }
        fold.asked = Some((id, has));
        Some((Arc::clone(&fold.source), has))
    }

    /// Whether worker `id` lays this page out.
    pub fn is_laid_out_by(&self, id: u32) -> bool {
        let asked = self.md_fold.as_ref().and_then(|fold| fold.asked);
        asked.is_some_and(|(by, _)| by == id)
    }

    /// The page laid out again, or `None` when that failed: the folds and the
    /// reader stay where they were. Whether the view changed.
    ///
    /// It is dropped if the user marks something in the lines there are, or
    /// looks at the source: the next frame asks for it again.
    pub fn lay_out_again(&mut self, side: Option<super::below::OtherSide>) -> bool {
        let marks = self.visual.is_some() || self.placement.is_some();
        let shows = self.has_headings();
        let Some(fold) = self.md_fold.as_mut() else {
            return false;
        };
        let Some((_, width)) = fold.asked.take() else {
            return false;
        };
        let both = side.and_then(|mut side| side.fold.take().map(|fold| (side, fold)));
        let Some((side, mut new)) = both else {
            // Asked again, it would fail again.
            fold.laid_for = width;
            return false;
        };
        if marks || !shows {
            return false;
        }
        let kept = fold.place;
        let top = self.top_place();
        let kept = kept.filter(|(_, at)| *at == top);
        let place = kept.map_or_else(|| self.place_in_section(), |(place, _)| place);
        // At the end the new layout says what is marked: it may put the end out of view.
        let on_top = || self.section_at_the_top().filter(|_| !self.is_at_its_end());
        let read = self.section_gone_to().or_else(on_top);
        let hit = self.current_hit();
        let Some(old) = self.md_fold.as_mut() else {
            return false;
        };
        new.folded = std::mem::take(&mut old.folded);
        new.opened = std::mem::take(&mut old.opened);
        // The same headings, on other lines.
        new.rows = std::mem::take(&mut old.rows);
        if new.opened.is_empty() {
            new.opened = old.headings.iter().map(|h| h.line).collect();
            new.opened.push(old.lines.len());
        }
        let whole = new.folded.is_empty();
        **old = *new;
        self.md_kept = Vec::new();
        if whole {
            self.lines = side.lines.into();
            self.mermaid_blocks = side.mermaid_blocks;
        } else {
            self.reapply_folds(None, self.height_or_a_guess());
        }
        self.inside = None;
        self.scroll = self.row_showing(self.line_at(place));
        self.clamp_scroll_auto();
        self.now_reading(read);
        let top = self.top_place();
        if let Some(fold) = self.md_fold.as_mut() {
            fold.place = Some((place, top));
        }
        self.find_matches_among_folds(self.is_folded());
        self.stay_on_hit(hit);
        true
    }

    /// The line being read, as the page had it when it was opened: another
    /// opening lays it out like that, so that is the one to go back to.
    pub fn reading_line_as_opened(&self) -> usize {
        let line = self.reading_line();
        if let Some(page) = &self.diff {
            // An editor gets a diff with every file open.
            return page.line_of(line);
        }
        let Some(fold) = self.md_fold.as_ref().filter(|_| self.has_headings()) else {
            return line;
        };
        let Some(end) = fold.opened.last() else {
            return line;
        };
        let line = self.unfolded_index(line);
        let h = outline::heading_at_or_above(&fold.headings, line);
        let next = h.map_or(0, |h| h + 1);
        let from = h.map_or(0, |h| fold.headings[h].line);
        let to = fold.headings.get(next).map_or(fold.lines.len(), |h| h.line);
        let was_from = h.map_or(0, |h| *fold.opened.get(h).unwrap_or(end));
        let was_to = fold.opened.get(next).unwrap_or(end);
        // As far into its section as it is now.
        was_from + (line - from) * (was_to - was_from) / (to - from).max(1)
    }
}
