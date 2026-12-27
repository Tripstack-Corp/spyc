//! A transcript handed to its view in parts, the newest first, so `^a v` can
//! show the end of a long conversation before the rest of it is read:
//! [`RecordsFromEnd`] reads a JSONL file backwards, an agent's [`Renderer`]
//! turns records into lines, and [`send_parts`] cuts the parts, as much in
//! each as [`Sizes`] says.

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
fn too_long(bytes: usize) -> String {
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

/// How much of the start of a line too long to keep is kept for `skip`: enough
/// for what each agent's records say they are.
const OPENING_BYTES: usize = 256;

/// A JSONL file's lines, the last first. The file is read as it was when
/// opened: what is written after its end then isn't looked at, and once it is
/// shorter or starts with something else no more of it is read. A line `skip`
/// rejects from its bytes, of which it may get only the first
/// [`OPENING_BYTES`], is passed over without being decoded.
pub struct RecordsFromEnd {
    file: File,
    /// Where reading began: the file's length when it was opened, or less.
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
        Self::of(file, u64::MAX, block_bytes, max_record_bytes, skip)
    }

    /// The records in the first `end` bytes of `file`. `None` when it can't be
    /// read.
    pub fn of(
        file: File,
        end: u64,
        block_bytes: usize,
        max_record_bytes: usize,
        skip: fn(&[u8]) -> bool,
    ) -> Option<Self> {
        let len = file.metadata().ok()?.len().min(end);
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

    /// Where what has been read begins.
    pub const fn position(&self) -> u64 {
        self.from
    }

    /// Whether every line of the file has been handed on.
    pub const fn ended(&self) -> bool {
        self.from == 0 && self.block.is_empty() && self.tail.is_empty()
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

/// Where [`send_parts`] gets its records, the newest first.
pub trait Records {
    /// The record above the last one handed on. `None` at the conversation's
    /// start, where no more can be read ([`Self::stopped`]), once `open` says
    /// nobody is waiting, and at a pause ([`Self::pause_after`]).
    fn next(&mut self, open: &dyn Fn() -> bool) -> Option<Record>;
    /// Read `bytes` more, and pause.
    fn pause_after(&mut self, bytes: u64);
    /// Whether reading has paused, with more above.
    fn paused(&self) -> bool;
    /// What to say if the start couldn't be reached.
    fn stopped(&self) -> Option<&'static str>;
}

impl Records for RecordsFromEnd {
    fn next(&mut self, open: &dyn Fn() -> bool) -> Option<Record> {
        Self::next(self, open)
    }
    fn pause_after(&mut self, bytes: u64) {
        Self::pause_after(self, bytes);
    }
    fn paused(&self) -> bool {
        Self::paused(self)
    }
    fn stopped(&self) -> Option<&'static str> {
        Self::stopped(self)
    }
}

/// What is known of what comes above the records to render.
#[derive(Clone, Copy)]
pub enum Above<'a> {
    /// Nothing does: they are the conversation's first.
    Nothing,
    /// Something does that hasn't been read. The first of them shows its time
    /// and its date, though it may share them with the one before it.
    Unread,
    /// This record does.
    Record(&'a Record),
}

/// Records as lines, and what the lines below them need to know.
#[derive(Default)]
pub struct Rendered {
    pub doc: TranscriptDoc,
    /// The last line shown is blank.
    pub ends_blank: bool,
    /// Of an agent whose calls are set apart from the reply above them: the
    /// last record shown is a reply.
    pub ends_with_reply: bool,
    /// Of the same, below what is [`Above::Unread`]: the first line is a call.
    pub opens_with_call: bool,
}

/// The blank line that goes above the lines handed on last, once it is known
/// what is above them.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Owed {
    Nothing,
    Blank,
    BlankBelowReply,
}

/// How an agent's records become lines.
pub trait Renderer {
    /// Whether the records below `record` show the same whatever is above it:
    /// it shows a time, which settles the blank line, the time and the date
    /// line of the next one.
    fn settles(&mut self, record: &Record) -> bool;
    /// `records`, the newest first, as they show below what is `above` them,
    /// whose own lines aren't given. Asked for the newest ones first.
    fn render(&mut self, above: Above<'_>, records: &[Record]) -> Rendered;
}

/// Render the conversation in `records` and hand it to `send` in parts, the
/// newest messages first and each part in chronological order. The parts one
/// above the other are what one read from the start would show, the newest
/// [`Sizes::most`] lines of it, but that where little of what is read shows, a
/// message can have a time and a date line though it shares them with the one
/// above. The first part is empty when nothing shows in the end that was read
/// for it. Sends nothing when there is nothing to show, and ends once `open`
/// says the view has closed.
pub fn send_parts(
    records: impl Records,
    renderer: impl Renderer,
    theme: &Theme,
    sizes: Sizes,
    open: &dyn Fn() -> bool,
    send: &mut dyn FnMut(TranscriptPart),
) {
    let mut batches = Batches {
        records,
        renderer,
        sizes,
        held: Vec::new(),
        held_bytes: 0,
        owed: Owed::Nothing,
        ended: false,
    };
    let mut room = sizes.most;
    // Nothing to show has been sent yet, and that has been said.
    let (mut first, mut said) = (true, false);
    loop {
        // One part: batches until it has its lines, the newest first.
        let mut docs = Vec::new();
        let (mut lines, mut timed) = (0, false);
        let want = if first { sizes.newest } else { sizes.part };
        batches.records.pause_after(sizes.read_most);
        loop {
            let batch = batches.next(open);
            let paused = batch.is_none();
            // The first part has the time gutter if the view is to have one,
            // which would move the text if it came later.
            let doc = match batch {
                None if first && (lines == 0 || !timed) => batches.render(Above::Unread),
                batch => batch.unwrap_or_default(),
            };
            lines += doc.lines.len();
            timed |= doc.display_only.has_times();
            docs.push(doc);
            if batches.ended || paused || (lines >= want.min(room) && (!first || timed)) {
                break;
            }
        }
        if !open() {
            return;
        }
        let more = !batches.ended;
        if lines == 0 && (first || more) {
            if !more {
                return;
            }
            if first && !std::mem::replace(&mut said, true) {
                let doc = TranscriptDoc::default();
                send(TranscriptPart { doc, above: None });
            }
            continue;
        }
        let mut doc = TranscriptDoc::default();
        for newer in docs.into_iter().rev() {
            doc.append_doc(newer);
        }
        let full = lines > room;
        doc.drop_oldest(lines.saturating_sub(room));
        room -= doc.lines.len();
        if full {
            say_at_the_top(&mut doc, LEFT_OUT, theme);
        } else if let Some(why) = batches.records.stopped() {
            say_at_the_top(&mut doc, why, theme);
        }
        let above = (full || !more).then_some(0);
        send(TranscriptPart { doc, above });
        if above.is_some() {
            return;
        }
        first = false;
    }
}

/// A conversation's records rendered some at a time, from its end.
struct Batches<R, V> {
    records: R,
    renderer: V,
    sizes: Sizes,
    /// The records read and not rendered yet, the newest first, and their size.
    held: Vec<Record>,
    held_bytes: usize,
    owed: Owed,
    /// Everything has been handed on.
    ended: bool,
}

impl<R: Records, V: Renderer> Batches<R, V> {
    /// The next records up, rendered as they show below those above them.
    /// `None` at a pause in the reading, where what was read is held.
    ///
    /// Whether a message has a blank line, a time and a date line above it
    /// depends on the messages before it. So a batch is cut below a record
    /// that settles all of that and is rendered after it; that record opens
    /// the next batch.
    fn next(&mut self, open: &dyn Fn() -> bool) -> Option<TranscriptDoc> {
        while let Some(record) = self.records.next(open) {
            let cut = self.held_bytes >= self.sizes.batch
                && (self.held_bytes >= self.sizes.batch_most || self.renderer.settles(&record));
            let doc = cut.then(|| self.render(Above::Record(&record)));
            self.held_bytes += record.held_bytes();
            self.held.push(record);
            if doc.is_some() {
                return doc;
            }
        }
        if self.records.paused() {
            return None;
        }
        self.ended = true;
        Some(self.render(Above::Nothing))
    }

    /// The records that are held, rendered below what is `above`.
    fn render(&mut self, above: Above<'_>) -> TranscriptDoc {
        let held = std::mem::take(&mut self.held);
        self.held_bytes = 0;
        let rendered = self.renderer.render(above, &held);
        let mut doc = rendered.doc;
        if !doc.is_empty() {
            let owed = match std::mem::replace(&mut self.owed, Owed::Nothing) {
                Owed::Nothing => false,
                Owed::Blank => true,
                Owed::BlankBelowReply => rendered.ends_with_reply,
            };
            if owed && !rendered.ends_blank {
                doc.lines.push(Line::from(""));
            }
        }
        if matches!(above, Above::Unread) {
            let blank = |line: &Line<'_>| line.spans.iter().all(|s| s.content.is_empty());
            if doc.lines.first().is_some_and(blank) {
                doc.drop_oldest(1);
                self.owed = Owed::Blank;
            } else if rendered.opens_with_call {
                self.owed = Owed::BlankBelowReply;
            }
        }
        doc
    }
}

/// Put a line that a record of `bytes` is too long to show in the record's
/// place, which copies leave out.
pub fn say_too_long(doc: &mut TranscriptDoc, bytes: usize, style: Style) {
    doc.display_only.add_line(doc.lines.len());
    let said = Span::styled(too_long(bytes), style);
    doc.lines.push(Line::from(said));
}

/// Put the line `why` at the top of `doc`, which says why no older messages are
/// above it and which copies leave out.
fn say_at_the_top(doc: &mut TranscriptDoc, why: &str, theme: &Theme) {
    let style = Style::default().fg(theme.status_suffix);
    let said = Line::from(Span::styled(why.to_owned(), style));
    doc.insert_lines(0, vec![said, Line::from("")]);
    doc.display_only.add_line(0);
    doc.display_only.add_line(1);
}

/// The whole of a conversation, as the parts that `render` sends add up to it.
#[cfg(test)]
pub fn joined(render: impl FnOnce(&mut dyn FnMut(TranscriptPart))) -> TranscriptDoc {
    let mut whole = TranscriptDoc::default();
    render(&mut |part| {
        let newer = std::mem::replace(&mut whole, part.doc);
        whole.append_doc(newer);
    });
    whole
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
