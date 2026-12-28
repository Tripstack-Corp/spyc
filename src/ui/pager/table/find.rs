//! `/` and `n` in a table: the next field that has the text, found from where
//! the reader is and not listed beforehand, since a file of millions of rows
//! has too many to keep. Where no field has it, the columns' names are searched.
//!
//! A search that takes long goes on in a worker ([`SearchWork`]), over the same
//! rows: they never change once they have come.

use std::collections::VecDeque;
use std::ops::Range;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use csv::StringRecord;
use regex::{Regex, RegexBuilder};

use super::Table;
use super::rows::Rows;

pub(super) struct Find {
    pub query: String,
    pub backward: bool,
    /// The query in a field's text.
    field: Regex,
    /// The query in the file's own text, where a quote in a field is written
    /// twice.
    written: Regex,
}

impl Find {
    pub fn new(query: &str, backward: bool) -> Option<Self> {
        let regex = |pattern: &str| {
            RegexBuilder::new(pattern)
                .case_insensitive(true)
                .build()
                .ok()
        };
        let field = regex::escape(query);
        Some(Self {
            query: query.to_owned(),
            backward,
            written: regex(&field.replace('"', "\"+"))?,
            field: regex(&field)?,
        })
    }

    pub fn is_in(&self, field: &str) -> bool {
        self.field.is_match(field)
    }

    /// The fields that have it, by column.
    fn hits_among(&self, fields: &StringRecord) -> Vec<usize> {
        let hits = fields.iter().enumerate().filter(|(_, f)| self.is_in(f));
        hits.map(|(col, _)| col).collect()
    }
}

/// The most that is looked through on the loop: for a key, some 20 ms of work,
/// and for each part of a file being read. A byte looked through counts as one
/// and a record taken apart as [`RECORD`]. A worker does the rest.
const FOR_A_KEY: usize = 16 * 1024 * 1024;
const FOR_NEW_ROWS: usize = 256 * 1024;
const RECORD: usize = 500;

/// How much of the text is looked through between two looks at the work done and
/// at whether anyone still waits.
const PIECE: usize = 64 * 1024;

/// A search under way: what is left to look through, off the loop once it is
/// long. Dropped, it ends.
pub(super) struct Seek {
    backward: bool,
    /// The records to look through, in this order.
    left: VecDeque<Range<usize>>,
    /// The records there were when `left` was made.
    known: usize,
    /// The reader's cell, which the search is for only while they stay on it.
    from: (usize, usize),
    /// The field of the reader's own row that comes last, round the end.
    last: Option<usize>,
    /// The number of the worker that looks for it, once there is one.
    worker: Option<u32>,
    stop: Arc<AtomicBool>,
}

impl Drop for Seek {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// What a worker needs to go on with a search.
pub struct SearchWork {
    chunks: Vec<(usize, Arc<Rows>)>,
    separator: u8,
    find: Arc<Find>,
    backward: bool,
    left: VecDeque<Range<usize>>,
    stop: Arc<AtomicBool>,
}

impl SearchWork {
    /// The record and the field in it that the search goes to, if there is
    /// one, or nothing at all once no one waits.
    pub fn run(mut self) -> Option<(usize, usize)> {
        let looked = Looker {
            chunks: &self.chunks,
            separator: self.separator,
            find: &self.find,
            backward: self.backward,
        }
        .look(&mut self.left, usize::MAX, &self.stop);
        match looked {
            Looked::Hit(record, col) => Some((record, col)),
            Looked::Nothing | Looked::More => None,
        }
    }
}

enum Looked {
    /// A record and the field in it.
    Hit(usize, usize),
    Nothing,
    /// It is long: there is more to look through.
    More,
}

/// The rows, and what to look for in them.
struct Looker<'a> {
    chunks: &'a [(usize, Arc<Rows>)],
    separator: u8,
    find: &'a Find,
    backward: bool,
}

impl Looker<'_> {
    /// Look through the records of `left`, which it takes them from, until
    /// there is a hit, `work` is done or `stop` is set.
    fn look(&self, left: &mut VecDeque<Range<usize>>, work: usize, stop: &AtomicBool) -> Looked {
        let mut done = 0;
        while let Some(range) = left.front_mut() {
            if range.start >= range.end {
                left.pop_front();
                continue;
            }
            if done >= work || stop.load(Ordering::Relaxed) {
                return Looked::More;
            }
            let Some((first, rows, piece)) = self.next_piece(range) else {
                left.pop_front();
                continue;
            };
            let (from, to) = (rows.start(piece.start), rows.start(piece.end));
            // One record can be longer than all that may be done here.
            if to - from > work {
                return Looked::More;
            }
            let (hit, taken_apart) = self.look_in(first, rows, &piece);
            if let Some((record, col)) = hit {
                return Looked::Hit(record, col);
            }
            done += to - from + taken_apart * RECORD;
            if self.backward {
                range.end = first + piece.start;
            } else {
                range.start = first + piece.end;
            }
        }
        Looked::Nothing
    }

    /// The part of the file the next records of `range` are in, the number of
    /// its first one, and those records, counted from it: about a [`PIECE`] of
    /// text, or one record.
    fn next_piece(&self, range: &Range<usize>) -> Option<(usize, &Rows, Range<usize>)> {
        let next = if self.backward {
            range.end - 1
        } else {
            range.start
        };
        let after = self.chunks.partition_point(|(first, _)| *first <= next);
        let (first, rows) = self.chunks.get(after.checked_sub(1)?)?;
        let rows: &Rows = rows;
        let from = range.start.saturating_sub(*first);
        let to = (range.end - first).min(rows.len());
        if from >= to {
            return None;
        }
        let piece = if self.backward {
            let start = rows.record_at(rows.start(to).saturating_sub(PIECE));
            start.clamp(from, to - 1)..to
        } else {
            let end = rows.record_at(rows.start(from) + PIECE) + 1;
            from..end.min(to)
        };
        Some((*first, rows, piece))
    }

    /// The first hit in the records `piece` of `rows`, or the last if it goes
    /// backward, and how many records were taken apart for it.
    fn look_in(
        &self,
        first: usize,
        rows: &Rows,
        piece: &Range<usize>,
    ) -> (Option<(usize, usize)>, usize) {
        // Only a field in quotes can have the separator in it.
        let needs_quotes = self.find.query.as_bytes().contains(&self.separator);
        let start = rows.start(piece.start);
        let text = &rows.text()[start..rows.start(piece.end)];
        let (mut fields, mut taken_apart) = (None, 0);
        let with_hit = |record: usize| {
            if needs_quotes && !rows.written(record).contains('"') {
                return None;
            }
            #[cfg(test)]
            super::tests::work::record();
            taken_apart += 1;
            let fields = fields.get_or_insert_with(|| rows.many_fields(self.separator));
            let hits = self.find.hits_among(&fields(record));
            let col = first_of(&hits, self.backward)?;
            Some((first + record, col))
        };
        let mut last = None;
        let places = self.find.written.find_iter(text);
        let mut maybe = places
            .map(|place| rows.record_at(start + place.start()))
            .filter(|record| last.replace(*record) != Some(*record));
        let hit = if self.backward {
            let maybe: Vec<usize> = maybe.collect();
            maybe.into_iter().rev().find_map(with_hit)
        } else {
            maybe.find_map(with_hit)
        };
        (hit, taken_apart)
    }
}

const fn first_of(cols: &[usize], backward: bool) -> Option<usize> {
    if backward { cols.last() } else { cols.first() }.copied()
}

/// How a search in a table stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Sought {
    /// The reader is on a hit.
    Found,
    /// No row there is has it.
    Nowhere,
    /// It goes on off the loop.
    GoesOn,
}

impl Table {
    /// Begin to look for the next field with a hit, or the previous one if
    /// `backward`, round the end if need be: one after the reader's, or that
    /// one too if `here`.
    pub(super) fn seek(&mut self, backward: bool, here: bool) -> Sought {
        let Some(find) = &self.find else {
            return Sought::Nowhere;
        };
        let (at, col) = (self.row + 1, self.col);
        let in_row = find.hits_among(&self.fields(at));
        let ahead =
            |hit: &usize| (here && *hit == col) || if backward { *hit < col } else { *hit > col };
        let in_row_ahead: Vec<usize> = in_row.iter().copied().filter(ahead).collect();
        if let Some(col) = first_of(&in_row_ahead, backward) {
            self.seek = None;
            self.go_to(self.row, col);
            return Sought::Found;
        }
        let (after, before) = (at + 1..self.records, 1..at);
        let left = if backward {
            [before, after]
        } else {
            [after, before]
        };
        let last = first_of(&in_row, backward);
        self.seek = Some(self.new_seek(backward, left.into(), last));
        self.go_on_seeking(FOR_A_KEY)
    }

    /// Look for the first hit from row `row` on, whose rows have just come.
    pub(super) fn seek_from(&mut self, row: usize) -> Sought {
        let left = std::iter::once(row + 1..self.records).collect();
        self.seek = Some(self.new_seek(false, left, None));
        self.go_on_seeking(FOR_NEW_ROWS)
    }

    fn new_seek(&self, backward: bool, left: VecDeque<Range<usize>>, last: Option<usize>) -> Seek {
        Seek {
            backward,
            left,
            known: self.records,
            from: (self.row, self.col),
            last,
            worker: None,
            stop: Arc::default(),
        }
    }

    /// Go on with the search on the loop, for `work` at most.
    fn go_on_seeking(&mut self, work: usize) -> Sought {
        let (Some(find), Some(mut seek)) = (self.find.clone(), self.seek.take()) else {
            return Sought::Nowhere;
        };
        // Rows have come since.
        seek.left.push_back(seek.known.max(1)..self.records);
        seek.known = self.records;
        let looker = Looker {
            chunks: &self.chunks,
            separator: self.separator,
            find: &find,
            backward: seek.backward,
        };
        match looker.look(&mut seek.left, work, &seek.stop) {
            Looked::Hit(record, col) => self.go_to(record - 1, col),
            Looked::More => {
                self.seek = Some(seek);
                return Sought::GoesOn;
            }
            Looked::Nothing => {
                let Some(col) = seek.last else {
                    return Sought::Nowhere;
                };
                self.go_to(self.row, col);
            }
        }
        Sought::Found
    }

    /// What worker `id` is to do for a search that has none yet.
    pub(super) fn search_work(&mut self, id: u32) -> Option<SearchWork> {
        let seek = self.seek.as_mut().filter(|seek| seek.worker.is_none())?;
        seek.worker = Some(id);
        Some(SearchWork {
            chunks: self.chunks.clone(),
            separator: self.separator,
            find: Arc::clone(self.find.as_ref()?),
            backward: seek.backward,
            left: std::mem::take(&mut seek.left),
            stop: Arc::clone(&seek.stop),
        })
    }

    pub(super) fn is_sought_by(&self, id: u32) -> bool {
        self.seek.as_ref().is_some_and(|s| s.worker == Some(id))
    }

    /// A worker looked through all it was given: go to what it `found`, or on
    /// in the rows that came meanwhile. How it stands then and whether it goes
    /// backward, or `None` if the reader has moved.
    pub(super) fn land_search(&mut self, found: Option<(usize, usize)>) -> Option<(Sought, bool)> {
        let seek = self.seek.as_mut()?;
        let backward = seek.backward;
        seek.worker = None;
        if seek.from != (self.row, self.col) {
            self.seek = None;
            return None;
        }
        let Some((record, col)) = found else {
            return Some((self.go_on_seeking(FOR_NEW_ROWS), backward));
        };
        self.seek = None;
        self.go_to(record - 1, col);
        Some((Sought::Found, backward))
    }

    /// Go to the next column whose name has a hit, once no field has. Whether
    /// there is one.
    pub fn go_to_a_name(&mut self, backward: bool) -> bool {
        let Some(find) = &self.find else { return false };
        let count = self.header.len();
        let step = |i: usize| {
            let on = if backward { count - i % count } else { i };
            (self.col + on) % count
        };
        let found = (1..=count)
            .map(step)
            .find(|col| find.is_in(&self.header[*col]));
        if let Some(col) = found {
            self.go_to(self.row, col);
        }
        found.is_some()
    }

    /// What the footer says of the search.
    pub fn find_status(&self) -> Option<String> {
        let find = self.find.as_ref()?;
        let sigil = if find.backward { '?' } else { '/' };
        Some(format!("{sigil}{}", find.query))
    }
}

#[cfg(test)]
mod tests {
    use super::super::rows::Splitter;
    use super::*;

    /// Numbers that look like chance, the same ones each run.
    struct Dice(u64);

    impl Dice {
        fn below(&mut self, n: usize) -> usize {
            self.0 = self.0.wrapping_mul(6_364_136_223_846_793_005);
            self.0 = self.0.wrapping_add(1_442_695_040_888_963_407);
            (self.0 >> 33) as usize % n
        }
    }

    /// A file of rows of any length: quotes, line ends in fields, blank lines
    /// and byte-order marks, and here and there a row much longer than the rest.
    /// Few of them have an `@`.
    fn text(dice: &mut Dice) -> String {
        const FIELDS: [&str; 9] = [
            "",
            "7",
            "a name",
            "5\" pipe",
            "\"x, y\"",
            "\"a \"\"b\"\"\"",
            "\"one\r\ntwo\"",
            "\u{feff}",
            "é漢",
        ];
        let mut text = "id,name\n".to_owned();
        for _ in 0..4000 {
            for i in 0..=dice.below(6) {
                if i > 0 {
                    text.push(',');
                }
                match dice.below(2000) {
                    0 => text.push_str("\"A, @\"\"\""),
                    1 => text.push('@'),
                    2 if dice.below(20) == 0 => text.push_str(&"long ".repeat(30_000)),
                    3 if dice.below(10) == 0 => text.push_str("\"Rare, @\""),
                    n => text.push_str(FIELDS[n % FIELDS.len()]),
                }
            }
            text.push_str(["\n", "\n", "\r\n", "\n\n"][dice.below(4)]);
        }
        if dice.below(2) == 0 {
            text.push_str("8,\"open, @\n9,@");
        }
        text
    }

    /// The first rows of `text`, read in parts of any size, as a table, and the
    /// ones that are still to come.
    fn table(text: &str, dice: &mut Dice) -> (Table, Vec<Rows>) {
        let mut splitter = Splitter::new(b',');
        let (mut rows, mut rest) = (Vec::new(), text);
        while !rest.is_empty() {
            let part = rest.ceil_char_boundary(dice.below(200_000).min(rest.len()));
            rows.extend(splitter.feed(&rest[..part]));
            rest = &rest[part..];
        }
        rows.extend(splitter.finish());
        let late = rows.split_off(1 + dice.below(rows.len()));
        let mut table = Table::new(b',');
        for rows in rows {
            table.append(rows);
        }
        (table, late)
    }

    /// Every cell that has `query`, by taking each record apart.
    fn all_hits(table: &Table, query: &str) -> Vec<(usize, usize)> {
        let has = |field: &str| field.to_lowercase().contains(query);
        let in_row = |row: usize| {
            let fields = table.fields(row + 1);
            let cols = fields.iter().enumerate().filter(|(_, f)| has(f));
            cols.map(|(col, _)| (row, col)).collect::<Vec<_>>()
        };
        (0..table.rows()).flat_map(in_row).collect()
    }

    /// Bring a search that `sought` says goes on to its end, `work` at a time
    /// on the loop or in a worker, `late` rows coming meanwhile.
    fn finish(
        table: &mut Table,
        mut sought: Sought,
        dice: &mut Dice,
        late: &mut Vec<Rows>,
    ) -> Sought {
        while sought == Sought::GoesOn {
            if !late.is_empty() && dice.below(3) == 0 {
                table.append(late.remove(0));
            }
            sought = if dice.below(2) == 0 {
                table.go_on_seeking(1 + dice.below(300_000))
            } else {
                let found = table.search_work(1).expect("work").run();
                if !late.is_empty() && dice.below(2) == 0 {
                    table.append(late.remove(0));
                }
                table.land_search(found).expect("no one moved").0
            };
        }
        sought
    }

    /// However a search is cut up, between the loop and workers, at the ends of
    /// the file's parts and in a row longer than a piece, it goes where one that
    /// takes every record apart does, forward and back.
    #[test]
    fn a_search_in_pieces_goes_to_the_same_cells() {
        for seed in 0..8 {
            let mut dice = Dice(seed);
            let text = text(&mut dice);
            for query in ["@", ", @\"", "rare, @", "none"] {
                let (mut table, late) = table(&text, &mut dice);
                for rows in late {
                    table.append(rows);
                }
                let hits = all_hits(&table, query);
                for backward in [false, true] {
                    table.find = Find::new(query, backward).map(Arc::new);
                    table.go_to(dice.below(table.rows()), 0);
                    for step in 0..12 {
                        let at = table.cell();
                        // Whether a key's own share of the work is done first
                        // is no matter: begin with none.
                        let sought = begin(&mut table, backward);
                        let sought = finish(&mut table, sought, &mut dice, &mut Vec::new());
                        let next = if backward {
                            hits.iter().rev().find(|hit| **hit < at).or(hits.last())
                        } else {
                            hits.iter().find(|hit| **hit > at).or(hits.first())
                        };
                        let case =
                            format!("{query:?}, seed {seed}, back {backward}, {step}, {at:?}");
                        assert_eq!(sought == Sought::Found, next.is_some(), "{case}");
                        assert_eq!(table.cell(), *next.unwrap_or(&at), "{case}");
                    }
                }
            }
        }
    }

    /// [`Table::seek`], with next to nothing done on the loop.
    fn begin(table: &mut Table, backward: bool) -> Sought {
        let find = table.find.clone().expect("a search");
        let (at, col) = (table.row + 1, table.col);
        let in_row = find.hits_among(&table.fields(at));
        let ahead = |hit: &&usize| if backward { **hit < col } else { **hit > col };
        if in_row.iter().any(|hit| ahead(&hit)) {
            return table.seek(backward, false);
        }
        let (after, before) = (at + 1..table.records, 1..at);
        let left = if backward {
            [before, after]
        } else {
            [after, before]
        };
        table.seek = Some(table.new_seek(backward, left.into(), first_of(&in_row, backward)));
        Sought::GoesOn
    }

    /// Rows that come while it looks are looked through too: it ends on a hit
    /// if any row has one, and says that none has it only when none does.
    #[test]
    fn a_search_misses_no_row_that_comes_meanwhile() {
        for seed in 0..40 {
            let mut dice = Dice(seed);
            let text = text(&mut dice);
            for (query, backward) in [("@", false), ("rare, @", false), ("rare, @", true)] {
                let (mut table, mut late) = table(&text, &mut dice);
                table.find = Find::new(query, backward).map(Arc::new);
                let sought = begin(&mut table, backward);
                let sought = finish(&mut table, sought, &mut dice, &mut late);
                let hits = all_hits(&table, query);
                let case = format!("{query:?}, seed {seed}, back {backward}");
                assert_eq!(sought == Sought::Found, !hits.is_empty(), "{case}");
                assert!(hits.is_empty() || hits.contains(&table.cell()), "{case}");
            }
        }
    }
}
