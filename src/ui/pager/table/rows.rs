//! A CSV or TSV file's records, from its text as it comes: where each one
//! starts, how wide its columns are and which of them hold numbers. No terminal
//! and no file, so a worker runs it.
//!
//! The text is kept as it is and a record's fields are taken from it when they
//! are drawn, so a file takes its own size in memory and little more. The `csv`
//! crate says where records and fields end. Only a quote that nothing closes
//! is dealt with here: the crate would read the rest of the file as one field.

use std::io::{Chain, Cursor, Read};
use std::path::Path;

use csv::{ByteRecord, Position, Reader, ReaderBuilder, StringRecord};

use crate::ui::{display_width, hidden};

/// The most columns of the screen a column of the table takes.
pub const WIDEST: usize = 40;

/// The bytes past which a record whose quote is still open has one that
/// nothing closes.
const OPEN_QUOTE: usize = 4 * 1024 * 1024;

/// How many quotes that nothing closes a file has before its lines are read
/// without them.
const OPEN_QUOTES: usize = 16;

/// The records looked at for the separator.
const SNIFFED: usize = 50;

const LINE_ENDS: [char; 2] = ['\r', '\n'];

/// Whether the file at `path` is a table by its name.
pub fn is_table_path(path: &Path) -> bool {
    has_extension(path, "csv") || has_extension(path, "tsv")
}

fn has_extension(path: &Path, wanted: &str) -> bool {
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case(wanted))
}

const MARK: &str = "\u{feff}";
const MARKS: &str = "\u{feff}\u{feff}";

/// The records of a text one after the other. A byte-order mark the text starts
/// with is part of its first field: the crate drops one at the start of what it
/// reads, so it gets two in place of that one. They come in one read, as a mark
/// that comes alone is taken for all there is to read.
struct Records<'a> {
    reader: Reader<Chain<&'a [u8], &'a [u8]>>,
    /// The bytes it got before the text's own.
    before: usize,
}

impl<'a> Records<'a> {
    fn new(text: &'a str, separator: u8, quotes: bool) -> Self {
        let room = text.len().clamp(64, 64 * 1024);
        let (marks, rest) = match text.strip_prefix(MARK) {
            Some(rest) => (MARKS, rest),
            None => ("", text),
        };
        let both = marks.as_bytes().chain(rest.as_bytes());
        Self {
            reader: reader_of(both, separator, quotes, room),
            before: marks.len() + rest.len() - text.len(),
        }
    }

    /// Read the next one into `fields`: where in the text it starts, line ends
    /// before it included. `None` when there is no more. Reading from memory,
    /// with rows of any length, has no way to fail.
    fn next(&mut self, fields: &mut ByteRecord) -> Option<usize> {
        let there = self.reader.read_byte_record(fields).unwrap_or(false);
        let at = fields.position().map_or(0, |at| at.byte() as usize);
        there.then(|| at.saturating_sub(self.before))
    }

    /// Where in the text the next one starts.
    fn at(&self) -> usize {
        (self.reader.position().byte() as usize).saturating_sub(self.before)
    }
}

fn reader_of<R: Read>(text: R, separator: u8, quotes: bool, room: usize) -> Reader<R> {
    #[cfg(test)]
    super::tests::work::reader();
    ReaderBuilder::new()
        .has_headers(false)
        .flexible(true)
        .delimiter(separator)
        .quoting(quotes)
        .buffer_capacity(room)
        .from_reader(text)
}

/// What parts the fields of the file at `path`, which starts with `head` or is
/// the `whole` of it: a tab in a `.tsv` that has any, else the separator that
/// makes the best table of the first records, a comma before the others. `None`
/// when none makes one of two columns.
pub fn separator_of(path: &Path, head: &str, whole: bool) -> Option<u8> {
    let head = head.strip_prefix(MARK).unwrap_or(head);
    // A quote that nothing closes would make one field of all there is.
    let quotes = !has_open_quote(head, b',');
    let shape = |separator| usual_shape(head, separator, whole, quotes);
    if has_extension(path, "tsv") && shape(b'\t').1 > 1 {
        return Some(b'\t');
    }
    let mut best = ((0, 1), None);
    for separator in *b",;|\t" {
        let shape = shape(separator);
        if shape.1 > 1 && shape > best.0 {
            best = (shape, Some(separator));
        }
    }
    best.1
}

/// How many of the first records have as many fields as most do, and how many
/// that is.
fn usual_shape(head: &str, separator: u8, whole: bool, quotes: bool) -> (usize, usize) {
    let mut records = Records::new(head, separator, quotes);
    let (mut record, mut counts) = (ByteRecord::new(), Vec::new());
    while counts.len() < SNIFFED && records.next(&mut record).is_some() {
        // The last one goes on past the head.
        let cut = !whole && records.at() == head.len();
        if !cut || counts.is_empty() {
            counts.push(record.len());
        }
    }
    let times = |n: usize| counts.iter().filter(|count| **count == n).count();
    counts
        .iter()
        .map(|&n| (times(n), n))
        .max()
        .unwrap_or((0, 0))
}

/// What is known of a column by the records read.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Column {
    /// The columns of the screen its widest field takes, [`WIDEST`] at most.
    pub width: usize,
    /// Its fields below the header that aren't blank, and the numbers of them.
    filled: usize,
    numbers: usize,
}

impl Column {
    /// Whether it is set to the right: nine in ten of its fields are numbers.
    pub const fn is_numeric(&self) -> bool {
        self.numbers > 0 && self.numbers * 10 >= self.filled * 9
    }

    fn add(&mut self, field: &str, header: bool) {
        self.width = self.width.max(cell_width(field));
        if !header && !field.trim().is_empty() {
            self.filled += 1;
            self.numbers += usize::from(is_number(field));
        }
    }

    pub(super) fn merge(&mut self, more: &Self) {
        self.width = self.width.max(more.width);
        self.filled += more.filled;
        self.numbers += more.numbers;
    }
}

/// The columns of the screen `field` takes on one line, [`WIDEST`] at most.
pub(super) fn cell_width(field: &str) -> usize {
    let plain = |bytes: &[u8]| bytes.iter().all(|b| (0x20..0x7f).contains(b));
    let start = &field.as_bytes()[..field.len().min(WIDEST)];
    if plain(start) && (start.len() == field.len() || start.len() == WIDEST) {
        return start.len();
    }
    let start: String = field.chars().take(4 * WIDEST).collect();
    display_width(&hidden::title(&start)).min(WIDEST)
}

/// Whether `field` is a number as people write them: a sign, a currency's
/// sign, commas between thousands, a decimal point, an exponent, a per cent.
fn is_number(field: &str) -> bool {
    let field = field.trim();
    let field = field.strip_prefix(['-', '+', '\u{2212}']).unwrap_or(field);
    let field = field.strip_prefix(['$', '€', '£', '¥']).unwrap_or(field);
    let field = field.strip_suffix('%').unwrap_or(field).trim_end();
    let (digits, exponent) = field.split_once(['e', 'E']).unwrap_or((field, "0"));
    let exponent = exponent.strip_prefix(['-', '+']).unwrap_or(exponent);
    let all_digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    digits.bytes().any(|b| b.is_ascii_digit())
        && digits
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'.' | b','))
        && digits.bytes().filter(|b| *b == b'.').count() <= 1
        && all_digits(exponent)
}

/// Some of a file's records, one after the other.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Rows {
    /// The file's text they are in, blank lines and all.
    text: String,
    /// Where in it each starts.
    starts: Vec<u32>,
    /// The ones read without quotes, as one has a quote that nothing closes.
    unquoted: Vec<u32>,
    /// The first one from which on quotes may have been read wrongly: the end
    /// of a long field had not come, or too many quotes were open.
    pub unsure: Option<usize>,
    /// The line of the file the text starts on, from 0.
    first_line: usize,
    pub columns: Vec<Column>,
}

impl Rows {
    pub const fn len(&self) -> usize {
        self.starts.len()
    }

    pub const fn first_line(&self) -> usize {
        self.first_line
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn start(&self, record: usize) -> usize {
        self.starts
            .get(record)
            .map_or(self.text.len(), |start| *start as usize)
    }

    /// The record that byte `at` of the text is in.
    pub fn record_at(&self, at: usize) -> usize {
        let after = self.starts.partition_point(|start| *start as usize <= at);
        after.saturating_sub(1)
    }

    /// The record as the file has it, without its line's end.
    pub fn written(&self, record: usize) -> &str {
        self.text[self.start(record)..self.start(record + 1)].trim_end_matches(LINE_ENDS)
    }

    pub fn fields(&self, record: usize, separator: u8) -> StringRecord {
        let quotes = self.unquoted.binary_search(&(record as u32)).is_err();
        let mut fields = StringRecord::new();
        // As in `Records::next`, there is no way to fail.
        let mut records = Records::new(self.written(record), separator, quotes);
        let _ = records.reader.read_record(&mut fields);
        fields
    }

    /// Takes records apart in any order with one reader, for many of them:
    /// making a reader costs as much as many records do.
    pub fn many_fields(&self, separator: u8) -> impl FnMut(usize) -> StringRecord {
        let text = Cursor::new(self.text.as_bytes());
        let mut reader = reader_of(text, separator, true, 1024);
        move |record| {
            // The reader would drop a mark wherever it goes to.
            let has_mark = self.text[self.start(record)..].starts_with(MARK);
            if has_mark || self.unquoted.binary_search(&(record as u32)).is_ok() {
                return self.fields(record, separator);
            }
            let (mut fields, mut at) = (StringRecord::new(), Position::new());
            at.set_byte(self.start(record) as u64);
            // As in `Records::next`, there is no way to fail.
            let _ = reader
                .seek(at)
                .and_then(|()| reader.read_record(&mut fields));
            fields
        }
    }

    /// The line of the file the record starts on, from 0.
    pub fn line_of(&self, record: usize) -> usize {
        self.first_line + newlines(&self.text[..self.start(record)])
    }

    /// The record that line `line` of the file is in.
    pub fn record_on(&self, line: usize) -> usize {
        let Some(before) = line.saturating_sub(self.first_line).checked_sub(1) else {
            return 0;
        };
        let mut ends = self.text.match_indices('\n');
        let at = ends.nth(before).map_or(self.text.len(), |(at, _)| at + 1);
        self.record_at(at)
    }

    /// The bytes it holds in memory.
    pub const fn held(&self) -> usize {
        self.text.capacity()
            + (self.starts.capacity() + self.unquoted.capacity()) * size_of::<u32>()
            + self.columns.capacity() * size_of::<Column>()
    }

    fn add(&mut self, start: usize, fields: &ByteRecord, header: bool) {
        self.starts.push(start as u32);
        if self.columns.len() < fields.len() {
            self.columns.resize(fields.len(), Column::default());
        }
        for (column, field) in self.columns.iter_mut().zip(fields) {
            column.add(std::str::from_utf8(field).unwrap_or_default(), header);
        }
    }
}

fn newlines(text: &str) -> usize {
    text.bytes().filter(|b| *b == b'\n').count()
}

/// Makes records of a file's text, in parts of any size.
pub struct Splitter {
    separator: u8,
    /// What isn't a whole record yet.
    open: String,
    /// How long that was when it was last looked at.
    tried: usize,
    begun: bool,
    header_seen: bool,
    /// The quotes found that nothing closes.
    open_quotes: usize,
    line: usize,
}

impl Splitter {
    pub const fn new(separator: u8) -> Self {
        Self {
            separator,
            open: String::new(),
            tried: 0,
            begun: false,
            header_seen: false,
            open_quotes: 0,
            line: 0,
        }
    }

    /// Take in more of the text: the records that are whole now.
    pub fn feed(&mut self, text: &str) -> Option<Rows> {
        let first = !std::mem::replace(&mut self.begun, true);
        let text = text.strip_prefix(MARK).filter(|_| first).unwrap_or(text);
        self.open.push_str(text);
        // A long record is looked at again only once there is twice as much of
        // it, or one of 100 MB would be read a hundred times.
        if self.open.len() < 2 * self.tried {
            return None;
        }
        self.split(false)
    }

    /// The last records: the text has ended.
    pub fn finish(&mut self) -> Option<Rows> {
        self.split(true)
    }

    fn split(&mut self, last: bool) -> Option<Rows> {
        let mut rows = Rows {
            first_line: self.line,
            ..Rows::default()
        };
        let mut from = 0;
        while from < self.open.len() {
            let Some(at) = self.whole_records(from, &mut rows) else {
                from = self.open.len();
                break;
            };
            from = at;
            let rest = &self.open[at..];
            let ends = last || rest.len() > OPEN_QUOTE;
            if ends && has_open_quote(rest, self.separator) {
                from = self.without_quotes(at, last, &mut rows);
            } else if last {
                from = self.open.len();
                self.add_records(at, from, true, &mut rows);
            } else {
                break;
            }
        }
        // What is left is a record's start.
        let rest = self.open.split_off(from);
        rows.text = std::mem::replace(&mut self.open, rest);
        rows.text.shrink_to_fit();
        rows.starts.shrink_to_fit();
        self.tried = self.open.len();
        self.line += newlines(&rows.text);
        (!rows.starts.is_empty()).then_some(rows)
    }

    /// The record at byte `at` has a quote that nothing closes: its line is a
    /// record with the quote in it, and the next line starts another. After
    /// [`OPEN_QUOTES`] of those all the lines there are go the same way, since
    /// each has the rest read again. Where the records go on.
    fn without_quotes(&mut self, at: usize, last: bool, rows: &mut Rows) -> usize {
        self.open_quotes += 1;
        if !last || self.open_quotes > OPEN_QUOTES {
            rows.unsure.get_or_insert(rows.starts.len());
        }
        let start = at + leading_line_ends(&self.open[at..]);
        let text = &self.open[start..];
        let end = if self.open_quotes <= OPEN_QUOTES {
            let line = text.find(LINE_ENDS).unwrap_or(text.len());
            let both = text[line..].starts_with("\r\n");
            (line + 1 + usize::from(both)).min(text.len())
        } else if last {
            text.len()
        } else {
            text.rfind('\n').map_or(text.len(), |end| end + 1)
        };
        self.add_records(start, start + end, false, rows);
        start + end
    }

    /// Add the records from byte `from` on to `rows`. Where the last one
    /// starts, which may go on in the text to come; `None` if no record is left.
    fn whole_records(&mut self, from: usize, rows: &mut Rows) -> Option<usize> {
        let text = &self.open[from..];
        let mut records = Records::new(text, self.separator, true);
        let mut fields = ByteRecord::new();
        while let Some(at) = records.next(&mut fields) {
            if records.at() == text.len() {
                // A line that ends in `\r\n` ends after both.
                let half = text[..at].ends_with('\r') && text[at..].starts_with('\n');
                return Some(from + at + usize::from(half));
            }
            let start = from + at + leading_line_ends(&text[at..]);
            rows.add(start, &fields, !self.header_seen);
            self.header_seen = true;
        }
        None
    }

    /// Add the records that are whole from byte `from` to `to`.
    fn add_records(&mut self, from: usize, to: usize, quotes: bool, rows: &mut Rows) {
        let text = &self.open[from..to];
        let mut records = Records::new(text, self.separator, quotes);
        let mut fields = ByteRecord::new();
        while let Some(at) = records.next(&mut fields) {
            if !quotes {
                rows.unquoted.push(rows.starts.len() as u32);
            }
            let start = from + at + leading_line_ends(&text[at..]);
            rows.add(start, &fields, !self.header_seen);
            self.header_seen = true;
        }
    }
}

fn leading_line_ends(text: &str) -> usize {
    text.len() - text.trim_start_matches(LINE_ENDS).len()
}

/// Whether the last record of `text` has a quote that is still open: a line
/// put after it is part of it.
fn has_open_quote(text: &str, separator: u8) -> bool {
    if !text.contains('"') {
        return false;
    }
    let longer = format!("{text}\nx");
    let mut records = Records::new(&longer, separator, true);
    let mut record = ByteRecord::new();
    let mut count = 0;
    while count < 2 && records.next(&mut record).is_some() {
        count += 1;
    }
    count < 2
}

#[cfg(test)]
mod tests;
