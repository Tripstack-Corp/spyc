//! A CSV or TSV file shown as a table: its columns lined up under a header that
//! stays, a cell for a cursor, and one record on its side to read a field per
//! line.
//!
//! [`rows`] makes the records off the loop and [`Table`] puts them together as
//! they come, at no cost for the ones it has. [`draw`] formats only the cells on
//! the screen. It also settles what the screen starts with, since only a frame
//! knows how much room there is: a key moves the cursor and the frame follows.
//!
//! Places in the file are its own lines, so that a place kept for the text is
//! good for the table and the other way round.

use std::cell::Cell;
use std::sync::Arc;

use csv::StringRecord;

mod draw;
mod find;
pub mod rows;
#[cfg(test)]
mod tests;

pub(super) use draw::render;
pub use find::SearchWork;
use find::{Find, Seek, Sought};
use rows::{Column, Rows};

use super::PagerView;
use super::below::LOADING;

/// How far from its place a record is looked for once its file has changed.
const LOOKED_THROUGH: usize = 10_000;

/// What the title says once a quote was found that nothing seems to close and
/// the cells from there on may be wrong.
const OPEN_QUOTE: &str = " \u{26a0} open quote";

/// What is said while a search goes on off the loop.
pub(super) const SEARCHING: &str = "searching…";

/// The records are counted from the header, which is record 0, and the rows
/// from the one below it.
pub struct Table {
    separator: u8,
    /// Each with the number of its first record.
    chunks: Vec<(usize, Arc<Rows>)>,
    records: usize,
    columns: Vec<Column>,
    header: Vec<String>,
    row: usize,
    col: usize,
    /// The first row and column on the screen, settled by each frame.
    top: Cell<usize>,
    left: Cell<usize>,
    on_its_side: bool,
    /// On its side: the first field on the screen, the lines of the reader's
    /// field above the screen, how many it has and how many the screen shows.
    first_field: Cell<usize>,
    inside: Cell<usize>,
    lines_in_field: Cell<usize>,
    find: Option<Arc<Find>>,
    /// The search under way, once it is one for a worker.
    seek: Option<Seek>,
    /// Why the table ends before the file does.
    ends: Option<String>,
}

/// How a table is shown, but for its rows.
pub(super) struct Seen {
    cell: (usize, usize),
    /// The rows on the screen above the reader's.
    above: usize,
    left: usize,
    on_its_side: bool,
    first_field: usize,
    inside: usize,
    find: Option<Arc<Find>>,
}

impl Table {
    pub const fn new(separator: u8) -> Self {
        Self {
            separator,
            chunks: Vec::new(),
            records: 0,
            columns: Vec::new(),
            header: Vec::new(),
            row: 0,
            col: 0,
            top: Cell::new(0),
            left: Cell::new(0),
            on_its_side: false,
            first_field: Cell::new(0),
            inside: Cell::new(0),
            lines_in_field: Cell::new(0),
            find: None,
            seek: None,
            ends: None,
        }
    }

    /// Put `rows` below the ones there are.
    pub fn append(&mut self, rows: Rows) {
        if self.columns.len() < rows.columns.len() {
            self.columns.resize(rows.columns.len(), Column::default());
        }
        for (column, more) in self.columns.iter_mut().zip(&rows.columns) {
            column.merge(more);
        }
        let first = self.records;
        self.records += rows.len();
        self.chunks.push((first, Arc::new(rows)));
        if first == 0 {
            self.header = self.fields(0).iter().map(str::to_owned).collect();
        }
    }

    /// Say `why` after the last row, where the file goes on.
    pub fn end_with(&mut self, why: String) {
        self.ends = Some(why);
    }

    /// The rows below the header.
    pub const fn rows(&self) -> usize {
        self.records.saturating_sub(1)
    }

    pub const fn columns(&self) -> usize {
        self.columns.len()
    }

    /// The row and the column of the reader's cell, from 0.
    pub const fn cell(&self) -> (usize, usize) {
        (self.row, self.col)
    }

    pub const fn is_on_its_side(&self) -> bool {
        self.on_its_side
    }

    fn chunk_of(&self, record: usize) -> Option<(&Rows, usize)> {
        let after = self.chunks.partition_point(|(first, _)| *first <= record);
        let (first, rows) = self.chunks.get(after.checked_sub(1)?)?;
        let rows: &Rows = rows;
        let record = record - first;
        (record < rows.len()).then_some((rows, record))
    }

    /// The fields of record `record`: none, if there is no such record.
    fn fields(&self, record: usize) -> StringRecord {
        #[cfg(test)]
        tests::work::record();
        self.chunk_of(record)
            .map_or_else(StringRecord::new, |(rows, record)| {
                rows.fields(record, self.separator)
            })
    }

    /// The text of the reader's field.
    pub fn field(&self) -> String {
        let fields = self.fields(self.row + 1);
        fields.get(self.col).unwrap_or_default().to_owned()
    }

    /// Row `row` as the file has it.
    fn written(&self, row: usize) -> Option<&str> {
        let (rows, record) = self.chunk_of(row + 1)?;
        Some(rows.written(record))
    }

    /// The reader's row as the file has it.
    pub fn row_as_written(&self) -> &str {
        self.written(self.row).unwrap_or_default()
    }

    /// The bytes the table holds in memory.
    pub(super) fn held(&self) -> usize {
        let rows = self.chunks.iter().map(|(_, rows)| rows.held());
        let header = self.header.iter().map(String::capacity);
        rows.sum::<usize>()
            + self.chunks.capacity() * (size_of::<(usize, Arc<Rows>)>() + size_of::<Rows>())
            + self.columns.capacity() * size_of::<Column>()
            + self.header.capacity() * size_of::<String>()
            + header.sum::<usize>()
    }

    // ---- Moving ----------------------------------------------------------

    /// Put the reader on this cell, or the nearest there is.
    pub fn go_to(&mut self, row: usize, col: usize) {
        let to = (
            row.min(self.rows().saturating_sub(1)),
            col.min(self.columns().saturating_sub(1)),
        );
        if to != (self.row, self.col) {
            self.inside.set(0);
        }
        (self.row, self.col) = to;
    }

    pub fn move_rows(&mut self, by: isize) {
        self.go_to(self.row.saturating_add_signed(by), self.col);
    }

    pub fn move_columns(&mut self, by: isize) {
        self.go_to(self.row, self.col.saturating_add_signed(by));
    }

    pub fn go_to_last_row(&mut self) {
        self.go_to(usize::MAX, self.col);
    }

    pub fn go_to_last_column(&mut self) {
        self.go_to(self.row, usize::MAX);
    }

    /// Move the rows and the cursor `by` rows on, so that it stays where it is
    /// on the screen.
    pub fn page(&mut self, by: isize) {
        self.top.set(self.top.get().saturating_add_signed(by));
        self.move_rows(by);
    }

    /// Move the rows `by` under the cursor, which stays on its row while that
    /// is on a screen `height` rows high.
    pub fn scroll(&mut self, by: isize, height: usize) {
        if self.on_its_side {
            for _ in 0..by.unsigned_abs() {
                self.next_line_of_the_record(by > 0, height);
            }
            return;
        }
        let last = (self.rows() + 1).saturating_sub(height);
        let top = self.top.get().saturating_add_signed(by).min(last);
        self.top.set(top);
        // The end's line has the last row above it.
        let on_screen = self.row.clamp(top, top + height.saturating_sub(1));
        self.go_to(on_screen, self.col);
    }

    /// On its side: to the next field, or the previous one, by a line at a time
    /// through one taller than the screen's `height` lines.
    pub fn next_line_of_the_record(&mut self, down: bool, height: usize) {
        let inside = self.inside.get();
        if down && self.lines_in_field.get() > inside + height.max(1) {
            self.inside.set(inside + 1);
        } else if !down && inside > 0 {
            self.inside.set(inside - 1);
        } else {
            self.move_columns(if down { 1 } else { -1 });
        }
    }

    /// Turn the reader's record on its side, or the table back.
    pub const fn turn(&mut self) {
        self.on_its_side = !self.on_its_side;
    }

    // ---- Places in the file ----------------------------------------------

    /// The line of the file the reader is on, from 0. On the first row it is
    /// the header's, which is the top of the text.
    pub fn line(&self) -> usize {
        if self.row == 0 {
            return 0;
        }
        self.chunk_of(self.row + 1)
            .map_or(0, |(rows, record)| rows.line_of(record))
    }

    /// Put the reader on the row that line `line` of the file is in.
    pub fn go_to_line(&mut self, line: usize, col: usize) {
        let after = self
            .chunks
            .partition_point(|(_, rows)| rows.first_line() <= line);
        let chunk = after.checked_sub(1).and_then(|i| self.chunks.get(i));
        let record = chunk.map_or(0, |(first, rows)| first + rows.record_on(line));
        self.go_to(record.saturating_sub(1), col);
    }

    /// Whether line `line` of the file is in a row that has come.
    pub(super) fn has_line(&self, line: usize) -> bool {
        // Its row is known once a part that starts after it has come.
        let last = self.chunks.last();
        last.is_some_and(|(_, rows)| rows.first_line() > line)
    }

    /// Be shown as `old` was, the same file as it was before it changed: on the
    /// same record, wherever that is now.
    pub fn stay_on(&mut self, old: &Self) {
        let was = old.written(old.row);
        let is_it = |row: &usize| was.is_some() && self.written(*row) == was;
        let row = (0..=LOOKED_THROUGH)
            .flat_map(|by| [old.row.checked_sub(by), old.row.checked_add(by)])
            .flatten()
            .find(is_it);
        let row = row.unwrap_or(old.row);
        self.go_to(row, old.col);
        self.show_as(old.seen());
    }

    /// How the table is shown, for the same one read again.
    pub(super) fn seen(&self) -> Seen {
        Seen {
            cell: self.cell(),
            above: self.row.saturating_sub(self.top.get()),
            left: self.left.get(),
            on_its_side: self.on_its_side,
            first_field: self.first_field.get(),
            inside: self.inside.get(),
            find: self.find.clone(),
        }
    }

    /// Be shown as `seen`, about the reader's row.
    fn show_as(&mut self, seen: Seen) {
        self.top.set(self.row.saturating_sub(seen.above));
        self.left.set(seen.left);
        self.on_its_side = seen.on_its_side;
        self.first_field.set(seen.first_field);
        self.inside.set(seen.inside);
        self.find = seen.find;
    }

    /// Be shown as `seen` once all rows are in again, but for a reader who has
    /// moved or begun a search meanwhile.
    pub(super) fn take_up(&mut self, seen: Seen) {
        if self.find.is_some() {
            return;
        }
        if self.cell() == seen.cell {
            self.show_as(seen);
        } else {
            self.find = seen.find;
        }
    }

    /// Where the reader is, for the pager's bottom edge, in `room` columns.
    pub(super) fn position(&self, room: usize) -> String {
        let row = (self.row + 1).min(self.rows());
        let short = format!("{row}/{}", self.rows());
        let long = format!("row {short} · col {}/{}", self.col + 1, self.columns());
        let fits = |text: &String| crate::ui::display_width(text) <= room;
        [format!("{long} · m: as text"), long]
            .into_iter()
            .find(fits)
            .unwrap_or(short)
    }
}

impl PagerView {
    /// Put `rows`, whose fields `separator` parts, below the table's own. The
    /// first of them make the view a table.
    pub fn append_rows(&mut self, separator: u8, rows: Rows) {
        let table = self
            .table
            .get_or_insert_with(|| Box::new(Table::new(separator)));
        let first_new = table.rows();
        let unsure = rows.unsure.map(|record| (table.records + record).max(1));
        let text = match rows.text().strip_prefix('\u{FEFF}') {
            // A byte order mark that starts the file hides nothing.
            Some(rest) if first_new == 0 => rest,
            _ => rows.text(),
        };
        self.holds_hidden = self.holds_hidden || crate::ui::hidden::any_marked_in(text);
        table.append(rows);
        if let Some(row) = unsure.filter(|_| !self.title.ends_with(OPEN_QUOTE)) {
            self.title.push_str(OPEN_QUOTE);
            self.flash.get_or_insert_with(|| {
                format!("cells from row {row} on may be split wrongly: a quote may be open")
            });
        }
        self.go_on_in_the_table(first_new);
    }

    /// The file turned out not to be a table: its text comes instead.
    pub fn show_as_text(&mut self) {
        self.no_other_side();
        self.flash = Some("not a table: shown as text".to_owned());
    }

    /// Whether nothing of what the view shows has come yet.
    pub fn has_nothing_yet(&self) -> bool {
        self.table.is_none() && self.lines.is_empty()
    }

    /// Whether a search in the table goes on off the loop.
    pub fn is_searching_a_table(&self) -> bool {
        self.table.as_ref().is_some_and(|t| t.seek.is_some())
    }

    /// End a search in the table that goes on off the loop. Whether there was
    /// one.
    pub fn stop_table_search(&mut self) -> bool {
        let seek = self.table.as_mut().and_then(|table| table.seek.take());
        seek.is_some()
    }

    /// What worker `id` is to do for the table's search, if that waits for one.
    pub fn table_search_work(&mut self, id: u32) -> Option<SearchWork> {
        self.table.as_mut()?.search_work(id)
    }

    /// Whether worker `id` looks for what the table's search is to go to.
    pub fn is_sought_by(&self, id: u32) -> bool {
        self.table.as_ref().is_some_and(|t| t.is_sought_by(id))
    }

    /// Take in what the table's worker `found`, a record and a field in it.
    pub fn land_table_search(&mut self, found: Option<(usize, usize)>) {
        self.unsay(SEARCHING);
        let Some(table) = &mut self.table else { return };
        if let Some((sought, backward)) = table.land_search(found)
            && !self.settle_search(sought, backward)
        {
            self.flash = Some(self.nothing_found());
        }
    }

    /// The table's worker is gone, and `why`.
    pub fn table_search_failed(&mut self, why: String) {
        self.stop_table_search();
        self.flash = Some(why);
    }

    /// Whether a search that stands so has gone to a hit, a column's name once
    /// all the rows are in, the first before the reader if `backward`. If more
    /// are to come it goes on in those.
    fn settle_search(&mut self, sought: Sought, backward: bool) -> bool {
        let more = self.more_below();
        let Some(table) = &mut self.table else {
            return false;
        };
        let found = match sought {
            Sought::Found => true,
            Sought::GoesOn => {
                self.stop_wanting();
                return false;
            }
            Sought::Nowhere => !more && table.go_to_a_name(backward),
        };
        if found {
            self.stop_wanting();
        } else {
            self.want_a_hit();
        }
        found
    }

    /// Look for what the search is for in the rows from `first_new` on, which
    /// have just come.
    pub(super) fn search_new_rows(&mut self, first_new: usize) {
        let Some(table) = &mut self.table else { return };
        let sought = table.seek_from(first_new);
        if self.settle_search(sought, false) {
            self.unsay(LOADING);
        } else if sought == Sought::GoesOn || !self.more_below() {
            self.flash = Some(self.nothing_found());
        }
    }

    /// What the title counts.
    pub(super) fn size(&self) -> String {
        match &self.table {
            Some(table) => format!("{} rows", table.rows()),
            None => format!("{} lines", self.lines.len()),
        }
    }

    /// [`Self::commit_search`] in a table.
    pub(super) fn commit_table_search(&mut self, query: &str, backward: bool) -> bool {
        let Some(table) = &mut self.table else {
            return false;
        };
        table.seek = None;
        table.find = None;
        if query.is_empty() {
            return true;
        }
        table.find = Find::new(query, backward).map(Arc::new);
        let sought = table.seek(backward, true);
        self.settle_search(sought, backward)
    }

    /// `n`, or `N` if `opposite`, in a table.
    pub fn repeat_table_search(&mut self, opposite: bool) {
        let Some(table) = &mut self.table else { return };
        let Some(find) = &table.find else { return };
        let backward = find.backward != opposite;
        let sought = table.seek(backward, false);
        if !self.settle_search(sought, backward) {
            self.flash = Some(self.nothing_found());
        }
    }
}
