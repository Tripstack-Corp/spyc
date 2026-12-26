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
    /// Lines in the first part, at least.
    pub newest: usize,
    /// Lines in each later part, at least: enough that a long transcript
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
        newest: NEWEST_LINES,
        part: 2_000,
        most: MAX_LINES,
    };
}

/// A JSONL file's lines, the last first. The file is read as it was when
/// opened: what is written after its end then isn't looked at. A line `skip`
/// rejects from its bytes, or one longer than `max_record_bytes`, is passed
/// over without being decoded.
pub struct RecordsFromEnd {
    file: File,
    /// The file's length when it was opened.
    len: u64,
    /// Where what has been read begins.
    from: u64,
    block_bytes: usize,
    /// The part of the last block read that is still to be handed on.
    block: Vec<u8>,
    /// The end of the line the block's start is in, its last piece first.
    tail: Vec<Vec<u8>>,
    tail_bytes: usize,
    /// The line whose end was read is too long to keep.
    oversize: bool,
    max_record_bytes: usize,
    skip: fn(&[u8]) -> bool,
    /// The start of the file couldn't be reached.
    cut_short: bool,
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
        Some(Self {
            file,
            len,
            from: len,
            block_bytes,
            block: Vec::new(),
            tail: Vec::new(),
            tail_bytes: 0,
            oversize: false,
            max_record_bytes,
            skip,
            cut_short: false,
        })
    }

    /// The line above the last one handed on. `None` at the start of the file,
    /// where it can't be read any more ([`Self::cut_short`]) and once `open`
    /// says nobody is waiting.
    pub fn next(&mut self, open: &dyn Fn() -> bool) -> Option<String> {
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
            if !open() || !self.read_block() {
                return None;
            }
        }
    }

    /// Whether the file got shorter, or couldn't be read, before its start was
    /// reached.
    pub const fn cut_short(&self) -> bool {
        self.cut_short
    }

    /// Keep `piece`, which goes before what is held of its line.
    fn hold(&mut self, piece: Vec<u8>) {
        if self.oversize || self.tail_bytes + piece.len() > self.max_record_bytes {
            self.oversize = true;
            self.tail = Vec::new();
        } else if !piece.is_empty() {
            self.tail_bytes += piece.len();
            self.tail.push(piece);
        }
    }

    /// The line that is held, now that its start is, unless it is passed over.
    /// Decoded only here, so a character that two blocks share is whole.
    fn take_line(&mut self) -> Option<String> {
        let pieces = std::mem::take(&mut self.tail);
        self.tail_bytes = 0;
        if std::mem::take(&mut self.oversize) {
            return None;
        }
        let mut line = Vec::with_capacity(pieces.iter().map(Vec::len).sum());
        for piece in pieces.iter().rev() {
            line.extend_from_slice(piece);
        }
        let shown = !line.trim_ascii().is_empty() && !(self.skip)(&line);
        shown.then(|| String::from_utf8_lossy_owned(line))
    }

    /// Read the block above the last one. False when the file is shorter than
    /// it was: what is there now may be anything.
    fn read_block(&mut self) -> bool {
        let from = self.from.saturating_sub(self.block_bytes as u64);
        let mut block = vec![0; (self.from - from) as usize];
        let read = self.file.read_exact_at(&mut block, from);
        if read.is_err() || self.file.metadata().is_ok_and(|now| now.len() < self.len) {
            self.cut_short = true;
            return false;
        }
        self.block = block;
        self.from = from;
        true
    }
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
