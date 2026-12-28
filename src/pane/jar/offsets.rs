//! Which jar offset the bytes a pane has parsed reach.
//!
//! The pane counts the bytes it parses; the jar numbers the bytes it logged.
//! The two drift apart at a gap, where the jar dropped bytes the pane never
//! saw, and at the resynchronizing byte the pane is handed before what follows
//! a gap, which the jar never sent. A snapshot is stored at the jar offset of
//! the last byte it reflects, or a later replay from it would apply bytes it
//! already holds.

/// Runs of bytes handed to the pane: from the `handed`-th byte on, they are
/// the jar's bytes from `at`, until the next run.
#[derive(Debug)]
pub struct Offsets {
    runs: Vec<Run>,
    handed: u64,
    expected: u64,
    /// How many of the bytes handed over have been read, by the pane or by a
    /// task that held the program before it.
    read: u64,
    /// The process group in front from the so-many-th byte handed over on.
    fronts: Vec<(u64, u32)>,
}

#[derive(Debug, Clone, Copy)]
struct Run {
    handed: u64,
    at: u64,
}

impl Offsets {
    /// The pane's first byte will be the jar's byte `from`.
    pub fn new(from: u64) -> Self {
        Self {
            runs: vec![Run {
                handed: 0,
                at: from,
            }],
            handed: 0,
            expected: from,
            read: 0,
            fronts: Vec::new(),
        }
    }

    /// `n` more of the bytes handed over were read.
    pub const fn count_read(&mut self, n: u64) {
        self.read += n;
    }

    /// How many of the bytes handed over have been read.
    pub const fn read(&self) -> u64 {
        self.read
    }

    /// The pane's first byte will be the jar's byte `from`, which follows a
    /// cut: the pane holds none of what came before it.
    pub fn after_cut(from: u64) -> Self {
        Self {
            expected: u64::MAX,
            ..Self::new(from)
        }
    }

    /// The jar's bytes `offset..offset + len` are handed over next. Returns
    /// whether they don't follow the last ones, in which case one
    /// resynchronizing byte is handed over first.
    pub fn hand(&mut self, offset: u64, len: u64) -> bool {
        let jumped = offset != self.expected;
        if jumped {
            self.handed += 1;
            self.runs.push(Run {
                handed: self.handed,
                at: offset,
            });
        }
        self.handed += len;
        self.expected = offset + len;
        jumped
    }

    /// `group` is in front as of the bytes handed over next.
    pub fn front_is(&mut self, group: u32) {
        if self.fronts.last().is_none_or(|(_, last)| *last != group) {
            self.fronts.push((self.handed, group));
        }
    }

    /// Who was in front as the byte after the first `parsed` was read, 0 for
    /// not known. `parsed` only grows, so what was before is dropped.
    pub fn front_at(&mut self, parsed: u64) -> u32 {
        let last = self.fronts.iter().rposition(|(from, _)| *from <= parsed);
        self.fronts.drain(..last.unwrap_or(0));
        last.map_or(0, |_| self.fronts[0].1)
    }

    /// The jar offset just past the last byte handed over.
    pub fn reached(&mut self) -> u64 {
        self.at(self.handed)
    }

    /// The jar offset just past the last of the first `parsed` bytes handed
    /// over. `parsed` only grows, so the runs before it are dropped.
    pub fn at(&mut self, parsed: u64) -> u64 {
        let last = self
            .runs
            .iter()
            .rposition(|r| r.handed <= parsed)
            .unwrap_or(0);
        self.runs.drain(..last);
        let run = self.runs[0];
        run.at + parsed.saturating_sub(run.handed)
    }
}
