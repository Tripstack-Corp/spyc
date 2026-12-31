//! A pager over a program's output, a `!` capture's or a background task's,
//! that reads what is new in it at that cost alone ([`PagerView::read_output`]).
//!
//! It shows the lines of the last [`TASK_BUFFER_CAP`] bytes. A capture's lines
//! above those are kept aside, up to a limit, and put in place as the program
//! ends ([`PagerView::finish_output`]): they were parsed as they came, so
//! nothing is read again, and a finished capture is never without its start. A
//! task's are dropped.

use std::collections::VecDeque;

use ratatui::text::Line;

use super::{DisplayOnly, PagerView};
use crate::pane::output_tail::{OutputTail, ReadTo, TASK_BUFFER_CAP};
use crate::ui::ansi_lines::IncrementalAnsiLines;

/// What a view knows of the output it shows, while more may come.
pub struct Output {
    parser: IncrementalAnsiLines,
    read: ReadTo,
    /// The bytes that each of the view's lines took, but for one with no end
    /// yet, and what they are together.
    ended: VecDeque<usize>,
    ended_bytes: usize,
    /// The bytes whose lines the view shows.
    shows: usize,
    start: Start,
}

/// What becomes of the lines above those shown.
enum Start {
    Dropped,
    /// Kept, from the first on, while `room` more bytes may come and `lines`
    /// are no more than `most`.
    Kept {
        lines: Vec<Line<'static>>,
        room: usize,
        most: usize,
    },
    /// The limit was reached: these are all the lines before it.
    Full(Vec<Line<'static>>),
}

impl Default for Output {
    fn default() -> Self {
        Self {
            parser: IncrementalAnsiLines::default(),
            read: ReadTo::default(),
            ended: VecDeque::new(),
            ended_bytes: 0,
            shows: TASK_BUFFER_CAP,
            start: Start::Dropped,
        }
    }
}

impl Output {
    /// Output whose lines are all kept, those of its first `limit` bytes, or
    /// fewer once more than `most` of them are above those shown.
    pub fn kept_up_to(limit: usize, most: usize) -> Self {
        Self {
            start: Start::Kept {
                lines: Vec::new(),
                room: limit,
                most,
            },
            ..Self::default()
        }
    }

    /// Have the view show the lines of the last `bytes` alone.
    #[cfg(test)]
    pub const fn showing(mut self, bytes: usize) -> Self {
        self.shows = bytes;
        self
    }

    /// The lines kept from above those shown.
    pub(super) fn start_kept(&self) -> &[Line<'static>] {
        match &self.start {
            Start::Dropped => &[],
            Start::Kept { lines, .. } | Start::Full(lines) => lines,
        }
    }

    /// The memory of an escape whose end is still to come.
    pub(super) const fn escape_held(&self) -> usize {
        self.parser.held_bytes()
    }

    fn push(&mut self, bytes: &[u8], lines: &mut VecDeque<Line<'static>>) {
        let Start::Kept {
            lines: above,
            room,
            most,
        } = &mut self.start
        else {
            return self.show(bytes, lines);
        };
        if above.len() > *most {
            *room = 0;
        }
        let (fits, past) = bytes.split_at(bytes.len().min(*room));
        *room -= fits.len();
        let full = !past.is_empty();
        self.show(fits, lines);
        if let Start::Kept { lines: above, .. } = &mut self.start
            && full
        {
            above.extend(lines.iter().cloned());
            self.start = Start::Full(std::mem::take(above));
            self.show(past, lines);
        }
    }

    fn show(&mut self, bytes: &[u8], lines: &mut VecDeque<Line<'static>>) {
        let (ended, ended_bytes) = (&mut self.ended, &mut self.ended_bytes);
        self.parser.push_bytes(bytes, lines, |took| {
            ended.push_back(took);
            *ended_bytes += took;
        });
        // A line with any of its bytes among the last ones stays, whole.
        while let Some(&first) = self.ended.front()
            && self.ended_bytes - first + self.parser.line_bytes >= self.shows
        {
            self.ended.pop_front();
            self.ended_bytes -= first;
            let line = lines.pop_front();
            if let Start::Kept { lines: above, .. } = &mut self.start {
                above.extend(line);
            }
        }
        // One with no end is cut at twice the length, so that cutting it costs
        // no more than what came.
        let kept = matches!(self.start, Start::Kept { .. });
        if self.parser.line_bytes > 2 * self.shows && !kept {
            if let Some(line) = lines.back_mut() {
                keep_end(line, self.shows);
            }
            self.parser.let_go_of_an_escape_over(self.shows);
            self.parser.line_bytes = self.shows;
        }
    }
}

/// Cut the start off `line` but for its last `bytes`.
fn keep_end(line: &mut Line<'static>, bytes: usize) {
    let mut kept = 0;
    let from_end = line.spans.iter().rev().position(|span| {
        kept += span.content.len();
        kept >= bytes
    });
    let Some(from_end) = from_end else { return };
    line.spans.drain(..line.spans.len() - 1 - from_end);
    let text = line.spans[0].content.to_mut();
    let cut = text.ceil_char_boundary(kept - bytes);
    text.drain(..cut);
}

impl PagerView {
    /// Show what is new in `tail`, or all of it in place of the lines there
    /// are if what this view has read isn't what comes before.
    pub fn read_output(&mut self, tail: &OutputTail) {
        let read = self.output.as_ref().and_then(|o| tail.since(o.read));
        let new = read.unwrap_or_else(|| {
            self.output = None;
            self.lines.clear();
            self.holds_hidden = false;
            tail
        });
        let output = self.output.get_or_insert_default();
        output.push(new, &mut self.lines);
        output.read = tail.end();
        // What is new is in the last lines, the one it went on with among them,
        // however many the cap took from the front. A line with no end yet is
        // left till it has one: a `\r` may write over it, or the rest of an
        // emoji be on its way.
        let unended = usize::from(output.parser.has_an_open_line());
        let pieces = new.split(|b| *b == b'\n').count();
        let len = self.lines.len();
        self.note_hidden_in(len.saturating_sub(pieces)..len.saturating_sub(unended));
    }

    /// Note whether the lines at `at` hold a character to mark.
    fn note_hidden_in(&mut self, at: std::ops::Range<usize>) {
        let at = at.start.min(at.end)..at.end;
        self.holds_hidden =
            self.holds_hidden || crate::ui::hidden::any_marked(self.lines.range(at));
    }

    /// The output is over: put the lines kept from its start above, where they
    /// move nothing the reader sees, has selected or has searched for. True if
    /// there was more output than is kept: the view then has the start of it,
    /// and not the lines it had.
    pub fn finish_output(&mut self) -> bool {
        let Some(mut output) = self.output.take() else {
            return false;
        };
        let changed = self.lines.len().saturating_sub(1);
        output.parser.finish(&mut self.lines);
        self.note_hidden_in(changed..self.lines.len());
        let is_cut = matches!(output.start, Start::Full(_));
        match output.start {
            Start::Kept { lines, .. } if !lines.is_empty() => {
                self.prepend(lines, DisplayOnly::default(), Vec::new());
            }
            Start::Full(lines) => {
                self.lines = lines.into();
                self.holds_hidden = false;
                self.note_hidden_in(0..self.lines.len());
                self.clamp_state_to_lines();
            }
            Start::Dropped | Start::Kept { .. } => {}
        }
        if self.lines.is_empty() {
            // As text with nothing in it has: one line, empty.
            self.lines.push_back(Line::default());
        }
        is_cut
    }
}
