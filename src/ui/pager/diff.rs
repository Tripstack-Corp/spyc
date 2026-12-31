//! The files and hunks of a diff in the pager: which one is read, the way to
//! another, and files folded to their header.
//!
//! What there is to go to and the row each starts on are
//! [`crate::ui::diff_outline`]'s. A folded file's rows are taken out of `lines`
//! and kept here, so the view holds each row once, and a row that gets its
//! colours meanwhile gets them here ([`PagerView::put_diff_rows`]). Places are
//! then of two kinds: *lines* count every row of the layout, as the map does,
//! and *rows* those there are in `lines`.

use std::cell::{Ref, RefCell};
use std::collections::VecDeque;
use std::ops::Range;
use std::sync::Arc;

use ratatui::style::Style;
use ratatui::text::{Line, Span};

use super::PagerView;
use super::panel::Rows;
use crate::ui::diff_outline::{Entries, Map};

/// What a layout of a diff brings besides its rows.
pub struct Laid {
    pub entries: Arc<Entries>,
    pub map: Map,
    /// How the end of a folded file's header is drawn.
    pub marker: Style,
}

/// The rows a view no longer needs, for the caller to free where that takes no
/// one's time.
pub struct Leavings {
    _shown: VecDeque<Line<'static>>,
    _folded: Vec<Option<Vec<Line<'static>>>>,
}

/// The diff a view shows.
pub struct DiffPage {
    entries: Arc<Entries>,
    map: Map,
    marker: Style,
    /// By file, the rows below its header while it is folded.
    folded: Vec<Option<Vec<Line<'static>>>>,
    /// The row each file's header is on, and the one after the last file.
    starts: Vec<usize>,
    /// The files that are open and have hunks.
    open: Vec<usize>,
    /// The entries as the outline lists them, for the width it was last drawn at.
    rows: RefCell<Option<Rows>>,
}

impl DiffPage {
    fn new(laid: Laid) -> Self {
        let mut page = Self {
            folded: Vec::new(),
            starts: Vec::new(),
            open: Vec::new(),
            rows: RefCell::default(),
            entries: laid.entries,
            map: laid.map,
            marker: laid.marker,
        };
        page.folded.resize_with(page.entries.files(), || None);
        page.find_starts();
        page
    }

    /// The lines of file `file`, its header the first. The rows after the last
    /// file are none's.
    fn lines_of(&self, file: usize) -> Range<usize> {
        let start = |file| self.map.row(self.entries.entry_of(file));
        start(file)..start(file + 1)
    }

    fn is_folded(&self, file: usize) -> bool {
        self.folded.get(file).is_some_and(Option::is_some)
    }

    fn find_starts(&mut self) {
        let mut at = self.lines_of(0).start;
        self.starts.clear();
        self.open.clear();
        for file in 0..self.entries.files() {
            self.starts.push(at);
            at += if self.is_folded(file) {
                1
            } else {
                self.lines_of(file).len()
            };
            let first = self.entries.entry_of(file);
            if !self.is_folded(file) && self.entries.entry_of(file + 1) > first + 1 {
                self.open.push(file);
            }
        }
        self.starts.push(at);
    }

    /// The last of `starts` at or above `row`: a file, or the end.
    fn start_above(&self, row: usize) -> Option<usize> {
        let after = self.starts.partition_point(|start| {
            #[cfg(test)]
            crate::ui::markdown::outline::looked_at::add(1);
            *start <= row
        });
        after.checked_sub(1)
    }

    /// The line row `row` shows.
    pub(super) fn line_of(&self, row: usize) -> usize {
        let Some(file) = self.start_above(row) else {
            return row;
        };
        self.lines_of(file).start + (row - self.starts[file])
    }

    /// The row that shows line `line`: its own, or its folded file's header.
    pub(super) fn row_showing(&self, line: usize) -> usize {
        let Some(entry) = self.map.entry_at(line) else {
            return line;
        };
        let mut file = self.entries.file_of(entry);
        if line >= self.lines_of(file).end {
            // Below the last file.
            file += 1;
        }
        if self.is_folded(file) {
            return self.starts[file];
        }
        self.starts[file] + (line - self.lines_of(file).start)
    }

    /// The bytes the folded files' rows hold.
    pub(super) fn folded_rows(&self) -> impl Iterator<Item = &Vec<Line<'static>>> {
        self.folded.iter().flatten()
    }

    /// The outline's rows, laid out for `width` columns.
    pub(super) fn rows_for(&self, width: usize) -> Ref<'_, Rows> {
        let fits = self.rows.borrow().as_ref().is_some_and(|r| r.is_for(width));
        if !fits {
            *self.rows.borrow_mut() = Some(Rows::of_diff(&self.entries, width));
        }
        Ref::map(self.rows.borrow(), |rows| {
            rows.as_ref().expect("the rows were just laid out")
        })
    }

    pub(super) const fn rows_drawn(&self) -> &RefCell<Option<Rows>> {
        &self.rows
    }

    pub(super) fn has_a_list(&self) -> bool {
        self.entries.are_worth_a_list()
    }

    pub(super) fn entries(&self) -> usize {
        self.entries.len()
    }

    /// The entry of the file entry `entry` is in.
    pub(super) fn file_entry(&self, entry: usize) -> usize {
        self.entries.entry_of(self.entries.file_of(entry))
    }

    pub(super) fn line_of_entry(&self, entry: usize) -> usize {
        self.map.row(entry)
    }

    pub(super) fn entry_at(&self, line: usize) -> Option<usize> {
        self.map.entry_at(line)
    }

    /// What the header of folded `file` ends in, `hidden` the rows it hides.
    fn mark(&self, file: usize, hidden: &[Line<'static>]) -> Span<'static> {
        // The blank row between two files is neither's.
        let last = file + 1 == self.entries.files();
        let lines = hidden.len() - usize::from(!last && !hidden.is_empty());
        let counts = self.entries.counts(file);
        let counts = counts.map_or_else(String::new, |counts| format!("  {counts}"));
        let s = if lines == 1 { "" } else { "s" };
        Span::styled(format!("{counts}  \u{25b8} {lines} line{s}"), self.marker)
    }

    /// Fold the files `fold` says and open the others, in `lines`. Each row is
    /// moved once and none is copied.
    fn refold(&mut self, lines: &mut VecDeque<Line<'static>>, fold: impl Fn(usize) -> bool) {
        let first = self.lines_of(0).start;
        let mut old = std::mem::take(lines).into_iter();
        lines.extend(old.by_ref().take(first));
        for file in 0..self.entries.files() {
            let below = self.lines_of(file).len().saturating_sub(1);
            let Some(mut header) = old.next() else { break };
            let was = self.folded[file].take();
            match (was, fold(file)) {
                (None, false) => {
                    lines.push_back(header);
                    lines.extend(old.by_ref().take(below));
                }
                (None, true) => {
                    let hidden: Vec<_> = old.by_ref().take(below).collect();
                    header.spans.push(self.mark(file, &hidden));
                    lines.push_back(header);
                    self.folded[file] = Some(hidden);
                }
                (Some(hidden), false) => {
                    header.spans.pop();
                    lines.push_back(header);
                    lines.extend(hidden);
                }
                (hidden @ Some(_), true) => {
                    lines.push_back(header);
                    self.folded[file] = hidden;
                }
            }
        }
        lines.extend(old);
        self.find_starts();
    }
}

/// Files or hunks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stop {
    File,
    Hunk,
}

impl PagerView {
    /// Whether the view shows a diff.
    pub const fn has_diff(&self) -> bool {
        self.diff.is_some()
    }

    /// Show `rows`, a layout of a diff, or of what has no files where `laid` is
    /// `None`. In another layout of the diff it shows, the reader stays in the
    /// hunk they read, as far down it, and what they folded stays folded.
    pub fn show_rows(
        &mut self,
        laid: Option<Laid>,
        rows: VecDeque<Line<'static>>,
        wrap: bool,
    ) -> Leavings {
        let place = self.place_in_hunk();
        let gone_to = self.section_gone_to();
        let hit = self.current_hit();
        let moved = self.wrap != wrap
            || self.diff.as_ref().map(|page| &page.map) != laid.as_ref().map(|laid| &laid.map);
        self.wrap = wrap;
        // Before folds take rows out: these are all the diff's.
        self.holds_hidden = crate::ui::hidden::any_marked(&rows);
        let shown = std::mem::replace(&mut self.lines, rows);
        let mut folded = Vec::new();
        let old = self.diff.take();
        self.diff = laid.map(|laid| Box::new(DiffPage::new(laid)));
        if let (Some(page), Some(old)) = (self.diff.as_mut(), old)
            && Arc::ptr_eq(&page.entries, &old.entries)
        {
            let old = *old;
            page.rows = old.rows;
            let was = |file: usize| old.folded[file].is_some();
            if (0..old.folded.len()).any(was) {
                page.refold(&mut self.lines, was);
            }
            folded = old.folded;
        }
        if moved {
            self.inside = None;
            if let Some(line) = place.and_then(|place| self.line_in_hunk(place)) {
                self.scroll = self.row_showing(line);
            }
        }
        self.clamp_scroll_auto();
        if gone_to.is_some() {
            self.now_reading(gone_to);
        }
        if self.diff.is_some() {
            self.find_matches_among_folds(self.has_folded_files());
            self.stay_on_hit(hit);
        }
        Leavings {
            _shown: shown,
            _folded: folded,
        }
    }

    /// The entry the top row is in, how many lines into it, and of how many.
    fn place_in_hunk(&self) -> Option<(usize, usize, usize)> {
        let page = self.diff.as_ref()?;
        let line = page.line_of(self.scroll);
        let entry = page.entry_at(line)?;
        let start = page.line_of_entry(entry);
        let lines = page.line_of_entry(entry + 1).max(line + 1) - start;
        Some((entry, line - start, lines))
    }

    /// The line as far into its entry as `place` was.
    fn line_in_hunk(&self, (entry, into, of): (usize, usize, usize)) -> Option<usize> {
        let page = self.diff.as_ref()?;
        let start = page.line_of_entry(entry);
        let lines = page.line_of_entry(entry + 1).saturating_sub(start);
        // Each layout starts a hunk with its header. To the nearest line, so that
        // going there and back again ends where it began.
        let into = (2 * into * lines + of) / (2 * of);
        Some(start + into.min(lines.saturating_sub(1)))
    }

    fn has_folded_files(&self) -> bool {
        let page = self.diff.as_ref();
        page.is_some_and(|page| page.folded.iter().any(Option::is_some))
    }

    /// Put `rows` in the place of as many from line `at` on, all of one file and
    /// none its header. Whether one of them is on the screen.
    pub fn put_diff_rows(&mut self, at: usize, rows: Vec<Line<'static>>) -> bool {
        let mut at = at;
        if let Some(page) = self.diff.as_mut()
            && let Some(entry) = page.map.entry_at(at)
        {
            let file = page.entries.file_of(entry);
            let below = at - page.lines_of(file).start;
            if let Some(hidden) = page.folded[file].as_mut() {
                let places = hidden.iter_mut().skip(below - 1);
                places.zip(rows).for_each(|(row, new)| *row = new);
                return false;
            }
            at = page.starts[file] + below;
        }
        let until = at + rows.len();
        let len = self.lines.len();
        let places = self.lines.range_mut(at.min(len)..until.min(len));
        places.zip(rows).for_each(|(row, new)| *row = new);
        // A row of the view takes one of the screen or more.
        let screen = usize::from(self.last_viewport_h.get().max(1));
        at < self.scroll + screen && self.scroll < until
    }

    /// The line of the layout the top row shows.
    pub fn line_on_top(&self) -> usize {
        self.unfolded_index(self.scroll)
    }

    /// Every row, those of folded files too, as a copy takes them.
    pub(super) fn unfolded_diff(&self) -> Option<Vec<Line<'static>>> {
        let page = self.diff.as_ref().filter(|_| self.has_folded_files())?;
        let mut rows = Vec::with_capacity(page.lines_of(page.entries.files()).start);
        for (row, line) in self.lines.iter().enumerate() {
            rows.push(line.clone());
            let Some(file) = page.start_above(row).filter(|file| page.is_folded(*file)) else {
                continue;
            };
            if let Some(header) = rows.last_mut() {
                header.spans.pop();
            }
            rows.extend(page.folded[file].iter().flatten().cloned());
        }
        Some(rows)
    }

    /// Go to the next file or hunk, or the one before: from within one, back is
    /// first to its own start. A folded file's hunks are passed by. `false`
    /// when there is none that way.
    pub fn go_in_diff(&mut self, stop: Stop, forward: bool) -> bool {
        let read = self.section_read();
        // The last ones can't get to the top row: one read there is gone on from.
        let on_it = read.is_some_and(|entry| {
            self.section_at_the_top() != Some(entry)
                || self.section_gone_to() == Some(entry)
                || self.line_of_section(entry) == Some(self.line_on_top())
        });
        let Some(page) = &self.diff else {
            return false;
        };
        let to = match stop {
            Stop::File => next_file(page, read, on_it, forward),
            Stop::Hunk => next_hunk(page, read, on_it, forward),
        };
        let Some(to) = to else { return false };
        self.show_section(to);
        true
    }

    /// Fold the file that is read, or open it. Where none is, as in a commit's
    /// message, that is the first folded one on the screen, or else the first.
    pub fn toggle_file(&mut self, viewport: u16) -> bool {
        let read = self.section_read();
        let on_screen = || self.file_on_screen(viewport);
        let Some(page) = &self.diff else {
            return false;
        };
        let file = read.map(|entry| page.entries.file_of(entry));
        let Some(file) = file.or_else(on_screen) else {
            return false;
        };
        let anchor = read.map(|_| page.entries.entry_of(file));
        let now: Vec<bool> = (0..page.entries.files())
            .map(|other| page.is_folded(other) != (other == file))
            .collect();
        self.fold_files(|file| now[file], anchor);
        true
    }

    /// Fold every file, or open them all.
    pub fn fold_all_files(&mut self, fold: bool) {
        let read = self.section_read();
        let anchor = match &self.diff {
            Some(page) if fold => read.map(|entry| page.file_entry(entry)),
            _ => read,
        };
        self.fold_files(|_| fold, anchor);
    }

    fn file_on_screen(&self, viewport: u16) -> Option<usize> {
        let page = self.diff.as_ref()?;
        let from = page.starts.partition_point(|start| *start < self.scroll);
        let below = self.first_below(viewport);
        let files = || (from..page.entries.files()).take_while(|f| page.starts[*f] < below);
        files()
            .find(|file| page.is_folded(*file))
            .or_else(|| files().next())
    }

    /// Fold the files `fold` says and open the others, `anchor` then being read:
    /// at the top, or its file's header is.
    pub(super) fn fold_files(&mut self, fold: impl Fn(usize) -> bool, anchor: Option<usize>) {
        let Some(page) = self.diff.as_mut() else {
            return;
        };
        page.refold(&mut self.lines, fold);
        self.inside = None;
        if let Some(line) = anchor.and_then(|entry| self.line_of_section(entry)) {
            self.scroll = self.row_showing(line);
        }
        self.clamp_scroll_auto();
        self.now_reading(anchor);
        (self.visual, self.placement) = (None, None);
        self.find_matches_among_folds(self.has_folded_files());
    }

    /// Open the file whose fold hides entry `entry`.
    pub(super) fn open_the_file_of(&mut self, entry: usize) {
        let Some(page) = self.diff.as_ref().filter(|page| entry < page.entries()) else {
            return;
        };
        let file = page.entries.file_of(entry);
        if page.entries.is_hunk(entry) && page.is_folded(file) {
            let now: Vec<bool> = (0..page.entries.files())
                .map(|other| other != file && page.is_folded(other))
                .collect();
            self.fold_files(|file| now[file], Some(entry));
        }
    }

    /// Whether the outline beside the diff has another width than the diff was
    /// last laid out for.
    pub fn diff_has_other_room(&self) -> bool {
        let room = self.room();
        self.has_diff()
            && !self.diff_kept
            && room > 0
            && self.panel_width(room).unwrap_or(0) != self.diff_beside
    }
}

fn next_file(page: &DiffPage, read: Option<usize>, on_it: bool, forward: bool) -> Option<usize> {
    let entries = &page.entries;
    let file = match (read, forward) {
        (None, true) => 0,
        (None, false) => return None,
        (Some(entry), true) => entries.file_of(entry) + 1,
        (Some(entry), false) if on_it && !entries.is_hunk(entry) => {
            entries.file_of(entry).checked_sub(1)?
        }
        (Some(entry), false) => entries.file_of(entry),
    };
    (file < entries.files()).then(|| entries.entry_of(file))
}

fn next_hunk(page: &DiffPage, read: Option<usize>, on_it: bool, forward: bool) -> Option<usize> {
    let entries = &page.entries;
    // How many of the open files with hunks are before `file`.
    let before = |file: usize| {
        page.open.partition_point(|open| {
            #[cfg(test)]
            crate::ui::markdown::outline::looked_at::add(1);
            *open < file
        })
    };
    let is_open = |file: usize| page.open.get(before(file)) == Some(&file);
    if forward {
        let at = read.map_or(0, |entry| entry + 1);
        if at >= entries.len() {
            return None;
        }
        let file = entries.file_of(at);
        if entries.is_hunk(at) && is_open(file) {
            return Some(at);
        }
        // `at` is a file, or a hunk that is folded.
        let next = file + usize::from(entries.is_hunk(at));
        let open = page.open.get(before(next))?;
        return Some(entries.entry_of(*open) + 1);
    }
    // The entry before this one is the first to look at.
    let at = (read? + usize::from(!on_it)).checked_sub(1)?;
    let file = entries.file_of(at);
    if entries.is_hunk(at) && is_open(file) {
        return Some(at);
    }
    let open = page.open.get(before(file).checked_sub(1)?)?;
    Some(entries.entry_of(open + 1) - 1)
}
