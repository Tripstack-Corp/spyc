//! A transcript handed to its view in parts, the newest first, so `^a v` can
//! show the end of a long conversation before the rest of it is read:
//! [`RecordsFromEnd`] reads a JSONL file backwards and [`Sizes`] says how much
//! of it goes in a part.

use std::fs::File;
use std::os::unix::fs::FileExt as _;
use std::path::Path;

use jiff::tz::TimeZone;
use ratatui::style::Style;
use ratatui::text::{Line, Span};

use crate::state::TranscriptDoc;
use crate::ui::theme::Theme;

/// How a transcript view is to look.
#[derive(Clone, Copy)]
pub struct TranscriptLook<'a> {
    pub theme: &'a Theme,
    /// The pager's body width (cells), which prose is wrapped at; `None` falls
    /// back to the Markdown viewer's own.
    pub width: Option<usize>,
    /// Whether tool calls and their results show (`t`).
    pub show_tool_calls: bool,
    /// The zone the times beside each message are shown in.
    pub tz: &'a TimeZone,
}

/// A piece of a rendered transcript, which goes above the ones before it.
pub struct TranscriptPart {
    pub doc: TranscriptDoc,
    /// How many lines are still to come above it: 0 for the last part, `None`
    /// while that isn't known.
    pub above: Option<usize>,
}

/// How many of a transcript's newest lines go to the view first, at least: more
/// than any screen shows.
const NEWEST_LINES: usize = 500;

/// The most lines a view of a transcript that comes in parts holds, the newest:
/// they take tens of megabytes.
pub const MAX_LINES: usize = 100_000;

/// Said at the top of a view of [`MAX_LINES`] with more messages above them.
pub const LEFT_OUT: &str =
    "[… older messages left out: this view holds the newest 100,000 lines …]";

/// Said at the top of what was read of a file that got shorter meanwhile.
pub const NOT_READ: &str =
    "[… older messages not read: the file was cut short, r reads it again …]";

/// The same of a file that another was written over.
pub const WRITTEN_OVER: &str =
    "[… older messages not read: the file was written over, r reads it again …]";

/// Said in the place of a message of `bytes` that is longer than a record may
/// be ([`crate::state::MAX_TRANSCRIPT_RECORD_BYTES`]).
pub fn too_long(bytes: usize) -> String {
    let size = crate::ui::format_size(bytes as u64);
    format!("[… a message of {size} left out: it is too long to show …]")
}

/// How much of a transcript is read, rendered and sent at a time.
#[derive(Clone, Copy)]
pub struct Sizes {
    /// Bytes read from the file at once.
    pub block: usize,
    /// Bytes of records rendered at once, at least.
    pub batch: usize,
    /// Bytes of records after which one is cut off from those before it though
    /// nothing in them settles the time last shown.
    pub batch_most: usize,
    /// Bytes of the file after whose reading a part is sent with the lines it
    /// has, since most of a conversation can be what the view doesn't show.
    pub read_most: u64,
    /// Lines in the first part, at least, unless it is sent for what was read.
    pub newest: usize,
    /// Lines in each later part, likewise: enough that a long transcript
    /// doesn't cost hundreds of frames, few enough to be put in place between
    /// two of them.
    pub part: usize,
    /// Lines in all the parts, at most.
    pub most: usize,
}

impl Sizes {
    /// What `^a v` reads by.
    pub const VIEW: Self = Self {
        block: 64 * 1024,
        batch: 128 * 1024,
        batch_most: 16 * 1024 * 1024,
        read_most: 4 * 1024 * 1024,
        newest: NEWEST_LINES,
        part: 2_000,
        most: MAX_LINES,
    };
}

/// A line of a JSONL file, as [`RecordsFromEnd`] hands it on.
#[derive(Debug, PartialEq, Eq)]
pub enum Record {
    Text(String),
    /// One longer than the reader keeps, and how many bytes it has.
    TooLong(usize),
}

impl Record {
    /// The memory it takes.
    pub const fn held_bytes(&self) -> usize {
        match self {
            Self::Text(text) => text.len(),
            Self::TooLong(_) => 0,
        }
    }
}

/// How much of the start of a file tells whether it is still the same one: an
/// agent only adds to the end of its transcript, and a first record has its
/// session's id or a time in it.
const START_BYTES: usize = 1024;

/// How much of the start of a line too long to keep is kept for `skip`.
const OPENING_BYTES: usize = 64;

/// A JSONL file's lines, the last first. The file is read as it was when
/// opened: what is written after its end then isn't looked at, and once it is
/// shorter or starts with something else no more of it is read. A line `skip`
/// rejects from its bytes, of which it may get only the first
/// [`OPENING_BYTES`], is passed over without being decoded.
pub struct RecordsFromEnd {
    file: File,
    /// The file's length when it was opened.
    len: u64,
    /// Where what has been read begins.
    from: u64,
    block_bytes: usize,
    /// The part of the last block read that is still to be handed on.
    block: Vec<u8>,
    /// The end of the line the block's start is in, its last piece first; of
    /// a line longer than `max_record_bytes`, only the start of what was read.
    tail: Vec<Vec<u8>>,
    /// The length of what was read of that line.
    tail_bytes: usize,
    max_record_bytes: usize,
    skip: fn(&[u8]) -> bool,
    /// The file's first bytes when it was opened.
    start: Vec<u8>,
    /// Why the start of the file couldn't be reached, as the view says it.
    stopped: Option<&'static str>,
    /// Where reading pauses: 0 for not before the start.
    pause_at: u64,
}

impl RecordsFromEnd {
    /// `None` when the file at `path` can't be opened.
    pub fn open(
        path: &Path,
        block_bytes: usize,
        max_record_bytes: usize,
        skip: fn(&[u8]) -> bool,
    ) -> Option<Self> {
        let file = File::open(path).ok()?;
        let len = file.metadata().ok()?.len();
        let start = start_of(&file, len).ok()?;
        Some(Self {
            file,
            len,
            from: len,
            block_bytes,
            block: Vec::new(),
            tail: Vec::new(),
            tail_bytes: 0,
            max_record_bytes,
            skip,
            start,
            stopped: None,
            pause_at: 0,
        })
    }

    /// The line above the last one handed on. `None` at the start of the file,
    /// where it can't be read any more ([`Self::stopped`]), once `open` says
    /// nobody is waiting, and at a pause ([`Self::pause_after`]).
    pub fn next(&mut self, open: &dyn Fn() -> bool) -> Option<Record> {
        loop {
            if let Some(end) = self.block.iter().rposition(|&b| b == b'\n') {
                let line = self.block.split_off(end + 1);
                self.block.pop();
                self.hold(line);
                if let Some(record) = self.take_line() {
                    return Some(record);
                }
                continue;
            }
            let start_of_line = std::mem::take(&mut self.block);
            self.hold(start_of_line);
            if self.from == 0 {
                return self.take_line();
            }
            if self.paused() || !open() || !self.read_block() {
                return None;
            }
        }
    }

    /// Read `bytes` more, and pause: [`Self::next`] then gives `None` until this
    /// is called again, and goes on in the middle of a line if it was in one.
    pub const fn pause_after(&mut self, bytes: u64) {
        self.pause_at = self.from.saturating_sub(bytes);
    }

    /// Whether reading has paused, with more of the file above.
    pub const fn paused(&self) -> bool {
        self.from > 0 && self.from <= self.pause_at
    }

    /// What to say if the file got shorter, was written over or couldn't be
    /// read before its start was reached.
    pub const fn stopped(&self) -> Option<&'static str> {
        self.stopped
    }

    /// Keep `piece`, which goes before what is held of its line.
    fn hold(&mut self, piece: Vec<u8>) {
        if piece.is_empty() {
            return;
        }
        self.tail_bytes += piece.len();
        self.tail.push(piece);
        if self.tail_bytes > self.max_record_bytes {
            let pieces = self.tail.iter().rev();
            let opening = pieces.flatten().take(OPENING_BYTES).copied().collect();
            self.tail = vec![opening];
        }
    }

    /// The line that is held, now that its start is, unless it is passed over.
    /// Decoded only here, so a character that two blocks share is whole.
    fn take_line(&mut self) -> Option<Record> {
        let pieces = std::mem::take(&mut self.tail);
        let bytes = std::mem::take(&mut self.tail_bytes);
        let mut line = Vec::with_capacity(pieces.iter().map(Vec::len).sum());
        for piece in pieces.iter().rev() {
            line.extend_from_slice(piece);
        }
        let shown = !line.trim_ascii().is_empty() && !(self.skip)(&line);
        shown.then(|| {
            if bytes > self.max_record_bytes {
                Record::TooLong(bytes)
            } else {
                Record::Text(String::from_utf8_lossy_owned(line))
            }
        })
    }

    /// Read the block above the last one. False when the file is shorter than
    /// it was or starts with something else: what is there now may be
    /// anything. Looked at after the block is read, so that a block of another
    /// file whose start was there by then is never handed on.
    fn read_block(&mut self) -> bool {
        let from = self.from.saturating_sub(self.block_bytes as u64);
        let mut block = vec![0; (self.from - from) as usize];
        let read = self.file.read_exact_at(&mut block, from);
        if read.is_err() || self.file.metadata().is_ok_and(|now| now.len() < self.len) {
            self.stopped = Some(NOT_READ);
            return false;
        }
        if !start_of(&self.file, self.len).is_ok_and(|now| now == self.start) {
            self.stopped = Some(WRITTEN_OVER);
            return false;
        }
        self.block = block;
        self.from = from;
        true
    }
}

/// The first [`START_BYTES`] of `file`, or all of its `len`.
fn start_of(file: &File, len: u64) -> std::io::Result<Vec<u8>> {
    let mut start = vec![0; START_BYTES.min(len as usize)];
    file.read_exact_at(&mut start, 0)?;
    Ok(start)
}

/// Put the line `why` at the top of `doc`, which says why no older messages are
/// above it and which copies leave out.
pub fn say_at_the_top(doc: &mut TranscriptDoc, why: &str, theme: &Theme) {
    let style = Style::default().fg(theme.status_suffix);
    let said = Line::from(Span::styled(why.to_owned(), style));
    doc.insert_lines(0, vec![said, Line::from("")]);
    doc.display_only.add_line(0);
    doc.display_only.add_line(1);
}

/// A transcript rendered whole, as the view gets it: its newest lines, then
/// those above them.
pub fn newest_first(mut doc: TranscriptDoc) -> impl Iterator<Item = TranscriptPart> {
    let older = doc.take_older(NEWEST_LINES);
    let above = older.lines.len();
    let older = (above > 0).then_some(TranscriptPart {
        doc: older,
        above: Some(0),
    });
    let above = Some(above);
    std::iter::once(TranscriptPart { doc, above }).chain(older)
}
