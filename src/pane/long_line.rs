//! A line longer than a terminal takes by the line. While its program reads so,
//! as a shell does till it is at its prompt, the terminal drops the rest of such
//! a line, its Enter too, and what is left stands there as a whole command would.
//!
//! So text that long, sent to a shell or another program that runs what it reads
//! ([`super::held_paste`]), waits until that has its terminal raw. A shell like
//! `dash` never does, so the tab says what waits, and the same two chords settle
//! it. Any other program gets it at once, as in any terminal, and it is said that
//! the terminal may have cut it.
//!
//! What a job in front reads key by key, as a pager does, is on no line that the
//! shell gets.
//!
//! Keys typed as the tab started count as one line with all else typed then. Too
//! long a one waits longer for its program, shell or not, to set its terminal
//! ([`super::early`]), and it is said if it goes by the line after all.
//!
//! The terminal is asked only while such a line is held or sent, or something is
//! sent to a job, never for a frame: what it said last ([`At`]) is kept for that.

use super::Pane;
use super::send::Held;

/// The most of a line that any terminal takes: macOS cuts it at 1024 bytes and
/// Linux at 4096, what stands on the line already included.
const MOST: usize = if cfg!(target_os = "macos") {
    1000
} else {
    4000
};

/// Where a long line would arrive, as last looked.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum At {
    /// The tab's program, which takes it.
    #[default]
    Taken,
    /// The tab's program, which reads by the line.
    Cut,
    /// What that runs.
    Another,
}

/// What a pane knows of the line its program is being sent.
#[derive(Default)]
pub(super) struct Line {
    at: At,
    /// How much of it went.
    so_far: usize,
    /// What was typed as the tab started has a line that its terminal, as last
    /// looked, would cut.
    cuts_early: bool,
}

impl Line {
    pub(super) const fn cuts_early(&self) -> bool {
        self.cuts_early
    }
}

/// The longest line in `text`, the first one behind `so_far` bytes.
fn longest(text: &[u8], so_far: usize) -> usize {
    let mut lines = text.split(|b| matches!(b, b'\n' | b'\r')).map(<[u8]>::len);
    let first = lines.next().unwrap_or(0) + so_far;
    lines.fold(first, usize::max)
}

/// Whether `bytes` are text for a line, not a key's or a mouse's sequence, nor a
/// marked paste, which only a program with its terminal raw asks for.
fn is_text(bytes: &[u8]) -> bool {
    bytes.first() != Some(&0x1b)
}

impl Pane {
    /// Note `bytes`, about to be sent.
    pub(super) fn note_line(&mut self, bytes: &[u8]) {
        if !is_text(bytes) || self.a_job_reads_by_the_key() {
            return;
        }
        // An Enter, `^c` and `^u` leave none of the line.
        let ends = |b: &u8| matches!(b, b'\n' | b'\r' | 0x03 | 0x15);
        let line = &mut self.line;
        line.so_far = match bytes.iter().rposition(ends) {
            Some(at) => bytes.len() - at - 1,
            None => line.so_far.saturating_add(bytes.len()),
        };
    }

    /// Whether a job of the tab's shell is in front and takes each key as it
    /// comes. On another host that can't be told.
    fn a_job_reads_by_the_key(&self) -> bool {
        let known = self.foreground_pgrp().zip(self.host.program_group());
        known.is_some_and(|(front, own)| front != own)
            && !self.host.runs_far()
            && !self.host.reads_by_the_line()
    }

    fn is_long(&self, text: &[u8]) -> bool {
        longest(text, self.line.so_far) > MOST
    }

    /// Say that `text`, about to be sent, may be cut, if it may.
    pub(super) fn say_if_cut(&mut self, text: &[u8]) {
        if is_text(text) && self.is_long(text) && self.host.reads_by_the_line() {
            self.say_cut();
        }
    }

    fn say_cut(&mut self) {
        self.note_input(format!(
            "the tab's program reads by the line: its terminal may have cut what was sent, a \
             line of over {MOST} bytes, and lost its Enter"
        ));
    }

    /// Say, once, that the line `held` is a key of may be cut, if it may: other
    /// text is looked at as it goes.
    pub(super) fn say_if_cuts_early(&mut self, held: &Held) {
        if matches!(held, Held::Key(_)) && std::mem::take(&mut self.line.cuts_early) {
            self.say_cut();
        }
    }

    /// Whether what is held from before the program ran has a long line, what
    /// went of it included.
    fn early_line_is_long(&self) -> bool {
        if self.starting || !self.holds_early() {
            return false;
        }
        let mut line = self.line.so_far;
        self.held_input.held.iter().any(|held| {
            let key;
            let text = match held {
                Held::Key(k) => {
                    key = super::input::encode_key(*k, false);
                    &key[..]
                }
                Held::Bytes(bytes) | Held::Pipe(bytes) => bytes,
                Held::Paste(text, _) | Held::Lines(text, _) => text.as_bytes(),
            };
            let long = longest(text, line) > MOST;
            let end = text.iter().rposition(|b| matches!(b, b'\n' | b'\r'));
            line = end.map_or(line + text.len(), |at| text.len() - at - 1);
            long
        })
    }

    /// Look where a long line would arrive, if `held` or what waits has one.
    pub(super) fn look_at_the_line(&mut self, held: Option<&Held>) {
        self.line.cuts_early = self.early_line_is_long() && self.host.reads_by_the_line();
        let long = |held: &Held| self.long_text(held).is_some();
        if !held.is_some_and(long) && !self.held_input.held.iter().any(long) {
            return;
        }
        let other = |front| Some(front) != self.host.program_group();
        self.line.at = if self.foreground_pgrp().is_some_and(other) {
            At::Another
        } else if self.host.reads_by_the_line() {
            At::Cut
        } else {
            At::Taken
        };
    }

    /// The text of `held`, if a line of it is long. A key and a confirmed pipe
    /// aren't text put on a prompt.
    fn long_text<'a>(&self, held: &'a Held) -> Option<&'a [u8]> {
        let text = match held {
            Held::Bytes(bytes) if is_text(bytes) => bytes,
            Held::Paste(text, _) | Held::Lines(text, _) => text.as_bytes(),
            Held::Key(_) | Held::Bytes(_) | Held::Pipe(_) => return None,
        };
        self.is_long(text).then_some(text)
    }

    /// Whether `held` waits until the tab's shell takes a line that long, as
    /// last looked: not one sent to what the shell runs.
    pub(super) fn waits_for_the_line(&self, held: &Held) -> bool {
        if !self.holds_what_runs() || self.line.at == At::Taken || self.long_text(held).is_none() {
            return false;
        }
        match held {
            Held::Paste(_, at) => self.is_for_the_shell(*at),
            _ => self.line.at == At::Cut || self.shell_still_starts(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_longest_line_counts_what_stands_before_it() {
        for (text, so_far, most) in [
            ("abc", 0, 3),
            ("abc", 4, 7),
            ("a\nlonger\rb", 4, 6),
            ("a\nlonger", 9, 10),
            ("", 2, 2),
        ] {
            assert_eq!(longest(text.as_bytes(), so_far), most, "{text:?}, {so_far}");
        }
    }
}
