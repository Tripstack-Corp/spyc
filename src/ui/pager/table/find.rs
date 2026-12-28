//! `/` and `n` in a table: the next field that has the text, found from where
//! the reader is and not listed beforehand, since a file of millions of rows
//! has too many to keep. Where no field has it, the columns' names are searched.

use csv::StringRecord;
use regex::{Regex, RegexBuilder};

use super::Table;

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
}

impl Table {
    /// The columns of `record` whose field has what is searched for.
    fn hits_in(&self, find: &Find, record: usize) -> Vec<usize> {
        Self::hits_among(find, &self.fields(record))
    }

    fn hits_among(find: &Find, fields: &StringRecord) -> Vec<usize> {
        let hits = fields.iter().enumerate().filter(|(_, f)| find.is_in(f));
        hits.map(|(col, _)| col).collect()
    }

    /// The first of `records` with a hit, or the last if `backward`, and its
    /// columns that have one.
    fn first_with_hits(
        &self,
        find: &Find,
        records: std::ops::Range<usize>,
        backward: bool,
    ) -> Option<(usize, Vec<usize>)> {
        // Only a field in quotes can have the separator in it.
        let needs_quotes = find.query.as_bytes().contains(&self.separator);
        let mut chunks: Vec<usize> = (0..self.chunks.len()).collect();
        if backward {
            chunks.reverse();
        }
        for chunk in chunks {
            let (first, rows) = &self.chunks[chunk];
            let from = records.start.saturating_sub(*first).min(rows.len());
            let to = records.end.saturating_sub(*first).min(rows.len());
            if from >= to {
                continue;
            }
            let start = rows.start(from);
            let text = &rows.text()[start..rows.start(to)];
            let places = find.written.find_iter(text);
            let mut fields = rows.many_fields(self.separator);
            let with_hits = |record: usize| {
                if needs_quotes && !self.is_quoted(record) {
                    return None;
                }
                #[cfg(test)]
                super::tests::work::record();
                let hits = Self::hits_among(find, &fields(record - first));
                (!hits.is_empty()).then_some((record, hits))
            };
            let mut last = None;
            let mut maybe = places
                .map(|place| first + rows.record_at(start + place.start()))
                .filter(|record| last.replace(*record) != Some(*record));
            let found = if backward {
                let maybe: Vec<usize> = maybe.collect();
                maybe.into_iter().rev().find_map(with_hits)
            } else {
                maybe.find_map(with_hits)
            };
            if found.is_some() {
                return found;
            }
        }
        None
    }

    /// Go to the next field with a hit, or to the previous one if `backward`,
    /// round the end if need be: one after the reader's, or that one too if
    /// `here`. Whether there is one.
    pub(super) fn go_to_hit(&mut self, backward: bool, here: bool) -> bool {
        let Some(find) = &self.find else { return false };
        let (at, col) = (self.row + 1, self.col);
        let in_row = self.hits_in(find, at);
        let ahead =
            |hit: &usize| (here && *hit == col) || if backward { *hit < col } else { *hit > col };
        let first = |hits: Vec<usize>| {
            if backward {
                hits.last().copied()
            } else {
                hits.first().copied()
            }
        };
        let in_row_ahead: Vec<usize> = in_row.iter().copied().filter(ahead).collect();
        let (after, before) = (at + 1..self.records, 1..at);
        let (next, round) = if backward {
            (before, after)
        } else {
            (after, before)
        };
        let to = first(in_row_ahead)
            .map(|col| (at, col))
            .or_else(|| {
                let found = self
                    .first_with_hits(find, next, backward)
                    .or_else(|| self.first_with_hits(find, round, backward))?;
                Some((found.0, first(found.1)?))
            })
            .or_else(|| Some((at, first(in_row)?)));
        let Some((record, col)) = to else {
            return false;
        };
        self.go_to(record - 1, col);
        true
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

    /// Go to the first field with a hit from row `row` on, and no further than
    /// the end. Whether there is one.
    pub fn go_to_hit_from(&mut self, row: usize) -> bool {
        let Some(find) = &self.find else { return false };
        let found = self.first_with_hits(find, row + 1..self.records, false);
        let Some((record, hits)) = found else {
            return false;
        };
        self.go_to(record - 1, hits[0]);
        true
    }

    /// What the footer says of the search.
    pub fn find_status(&self) -> Option<String> {
        let find = self.find.as_ref()?;
        let sigil = if find.backward { '?' } else { '/' };
        Some(format!("{sigil}{}", find.query))
    }
}
