//! What a pane holds, in the order it came, with what is asked of it for each key
//! and frame kept as it changes: a key typed behind 100,000 costs what the first
//! did.
//!
//! What isn't a key is found by its place ([`HeldQueue::others`]), as only that
//! waits for a shell. The line in front is measured from there to its end, each
//! piece once: what comes behind adds to it, and what goes takes its part off.

use std::collections::VecDeque;

use super::input::encode_key;
use super::send::Held;
use crossterm::event::{KeyEvent, KeyEventKind};

#[derive(Default)]
pub struct HeldQueue {
    held: VecDeque<Held>,
    /// How much was typed, a key as one byte.
    bytes: usize,
    /// How many went, and the presses among them: a place counted from there stays
    /// as what is in front goes. Both wrap.
    gone: usize,
    presses_gone: usize,
    /// The presses that went or are held; wraps too.
    presses: usize,
    others: VecDeque<Other>,
    line: FrontLine,
}

/// Something held that isn't a key.
struct Other {
    /// Its place, and the presses before it, counted as [`HeldQueue`] does.
    at: usize,
    presses: usize,
}

/// The line in front, as far as it was measured.
#[derive(Default)]
struct FrontLine {
    /// How many of what is held are on it.
    of: usize,
    len: usize,
    end: Option<End>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum End {
    /// Its program gets it.
    Goes,
    /// A `^c` or a `^u` takes it back.
    Dropped,
}

#[cfg(test)]
thread_local! {
    /// How many of what is held were looked at, for a test of what a key costs.
    pub static LOOKED_AT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
fn look() {
    LOOKED_AT.with(|n| n.set(n.get() + 1));
}

#[cfg(not(test))]
const fn look() {}

const fn is_press(held: &Held) -> bool {
    matches!(held, Held::Key(key) if !matches!(key.kind, KeyEventKind::Release))
}

/// How much of `key` stands on a line that its terminal reads, and whether it ends
/// that.
fn key_on_a_line(key: KeyEvent) -> (usize, Option<End>) {
    let bytes = encode_key(key, false);
    let end = match bytes[..] {
        // A `^d` hands over what stands there.
        [b'\r' | b'\n' | 0x04] => Some(End::Goes),
        [0x03 | 0x15] => Some(End::Dropped),
        _ => None,
    };
    (if end.is_some() { 0 } else { bytes.len() }, end)
}

/// The same of `held`, up to its first line end.
fn on_a_line(held: &Held) -> (usize, Option<End>) {
    look();
    let bytes = match held {
        Held::Key(key) => return key_on_a_line(*key),
        Held::Bytes(bytes) | Held::Pipe(bytes) => bytes,
        Held::Paste(text, _) | Held::Lines(text, _) => text.as_bytes(),
    };
    let end = bytes.iter().position(|b| matches!(b, b'\n' | b'\r'));
    (end.unwrap_or(bytes.len()), end.map(|_| End::Goes))
}

/// A paste's text, measured once: it may be long and is asked about for each key
/// typed behind it.
#[derive(Default)]
pub struct Text {
    whole: String,
    lines: usize,
    ends: bool,
    first: usize,
    longest_later: usize,
}

impl Text {
    /// Its lines, however they end.
    pub(super) const fn lines(&self) -> usize {
        self.lines
    }

    /// Whether it ends a line, which a program that runs its input would run.
    pub(super) const fn ends_a_line(&self) -> bool {
        self.ends
    }

    /// Its longest line, the first one behind `so_far` bytes.
    pub(super) fn longest(&self, so_far: usize) -> usize {
        self.longest_later.max(self.first + so_far)
    }
}

impl From<String> for Text {
    fn from(text: String) -> Self {
        let (first, longest_later) = first_and_longest_later(text.as_bytes());
        Self {
            lines: lines_of(text.as_bytes()),
            ends: ends_a_line(&text),
            first,
            longest_later,
            whole: text,
        }
    }
}

impl From<&str> for Text {
    fn from(text: &str) -> Self {
        text.to_owned().into()
    }
}

impl std::ops::Deref for Text {
    type Target = str;

    fn deref(&self) -> &str {
        &self.whole
    }
}

/// Whether a program that runs its input would run a line of `text`.
pub(super) fn ends_a_line(text: &str) -> bool {
    text.contains(['\n', '\r'])
}

/// How long the first line of `text` is, and the longest behind that.
fn first_and_longest_later(text: &[u8]) -> (usize, usize) {
    let mut lines = text.split(|b| matches!(b, b'\n' | b'\r')).map(<[u8]>::len);
    let first = lines.next().unwrap_or(0);
    (first, lines.max().unwrap_or(0))
}

/// The longest line in `text`, the first one behind `so_far` bytes.
pub(super) fn longest(text: &[u8], so_far: usize) -> usize {
    let (first, later) = first_and_longest_later(text);
    later.max(first + so_far)
}

/// The lines in `text`, however they end; the last may have no end.
pub(super) fn lines_of(text: &[u8]) -> usize {
    let ends = |(at, byte): (usize, &u8)| match byte {
        b'\n' => true,
        b'\r' => text.get(at + 1) != Some(&b'\n'),
        _ => false,
    };
    let ended = text.iter().enumerate().filter(|line| ends(*line)).count();
    ended + usize::from(!matches!(text.last(), None | Some(b'\n' | b'\r')))
}

impl HeldQueue {
    pub(super) fn is_empty(&self) -> bool {
        self.held.is_empty()
    }

    #[cfg(test)]
    pub(super) fn len(&self) -> usize {
        self.held.len()
    }

    /// How much was typed, a key as one byte.
    pub(super) const fn bytes(&self) -> usize {
        self.bytes
    }

    pub(super) fn front(&self) -> Option<&Held> {
        self.held.front()
    }

    pub(super) fn push_back(&mut self, held: Held) {
        self.bytes += held.len();
        if is_press(&held) {
            self.presses = self.presses.wrapping_add(1);
        } else if !matches!(held, Held::Key(_)) {
            self.others.push_back(Other {
                at: self.gone.wrapping_add(self.held.len()),
                presses: self.presses,
            });
        }
        self.held.push_back(held);
    }

    /// Put `held` back in front.
    pub(super) fn push_front(&mut self, held: Held) {
        self.bytes += held.len();
        self.gone = self.gone.wrapping_sub(1);
        if !matches!(held, Held::Key(_)) {
            self.others.push_front(Other {
                at: self.gone,
                presses: self.presses_gone,
            });
        } else if is_press(&held) {
            self.presses_gone = self.presses_gone.wrapping_sub(1);
        }
        self.held.push_front(held);
        self.line = FrontLine::default();
    }

    pub(super) fn pop_front(&mut self) -> Option<Held> {
        let held = self.held.pop_front()?;
        self.bytes -= held.len();
        if self.others.front().is_some_and(|o| o.at == self.gone) {
            self.others.pop_front();
        } else if is_press(&held) {
            self.presses_gone = self.presses_gone.wrapping_add(1);
        }
        self.gone = self.gone.wrapping_add(1);
        if self.line.of > 1 {
            self.line.of -= 1;
            self.line.len -= on_a_line(&held).0;
        } else {
            self.line = FrontLine::default();
        }
        Some(held)
    }

    /// Drop all but the first `len`.
    pub(super) fn truncate(&mut self, len: usize) {
        while self.held.len() > len
            && let Some(held) = self.held.pop_back()
        {
            self.bytes -= held.len();
            if is_press(&held) {
                self.presses = self.presses.wrapping_sub(1);
            } else if !matches!(held, Held::Key(_)) {
                self.others.pop_back();
            }
        }
        self.line = FrontLine::default();
    }

    /// Hold `later` behind all this holds.
    pub(super) fn append(&mut self, later: Self) {
        for held in later.held {
            self.push_back(held);
        }
    }

    /// What isn't a key, and its index.
    pub(super) fn others(&self) -> impl Iterator<Item = (usize, &Held)> {
        self.others.iter().map(|other| {
            look();
            let index = other.at.wrapping_sub(self.gone);
            (index, &self.held[index])
        })
    }

    /// The presses held behind the first `index`, one that [`Self::others`] gave.
    pub(super) fn presses_from(&self, index: usize) -> usize {
        let at = self.gone.wrapping_add(index);
        let other = self.others.iter().find(|other| other.at == at);
        other.map_or(0, |other| self.presses.wrapping_sub(other.presses))
    }

    /// Hold the paste at `index` as lines that wait for marks.
    pub(super) fn hold_as_lines(&mut self, index: usize) {
        if let Some(held) = self.held.get_mut(index)
            && let Held::Paste(text, at) = held
        {
            *held = Held::Lines(std::mem::take(text), *at);
        }
    }

    /// Whether the line in front, `so_far` bytes of it gone, is longer than `most`,
    /// or one in a paste that is in front. Not one that a `^c` or a `^u` takes back:
    /// a terminal that dropped the rest of it still does that.
    pub(super) fn front_is_long(&mut self, so_far: usize, most: usize) -> bool {
        let front = match self.held.front() {
            None => return false,
            Some(Held::Key(_)) => 0,
            Some(Held::Bytes(bytes) | Held::Pipe(bytes)) => longest(bytes, so_far),
            Some(Held::Paste(text, _) | Held::Lines(text, _)) => text.longest(so_far),
        };
        while self.line.end.is_none()
            && let Some(held) = self.held.get(self.line.of)
        {
            let (len, end) = on_a_line(held);
            self.line.of += 1;
            self.line.len += len;
            self.line.end = end;
        }
        let dropped = self.line.end == Some(End::Dropped);
        front > most || (!dropped && so_far + self.line.len > most)
    }

    /// Whether what is in front starts a line, so far as is known.
    pub(super) const fn starts_a_line(&self) -> bool {
        self.line.of == 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::{KeyCode, KeyModifiers};

    fn key(c: char) -> Held {
        let (code, mods) = match c {
            '\r' => (KeyCode::Enter, KeyModifiers::NONE),
            '\x03' => (KeyCode::Char('c'), KeyModifiers::CONTROL),
            '\x15' => (KeyCode::Char('u'), KeyModifiers::CONTROL),
            c => (KeyCode::Char(c), KeyModifiers::NONE),
        };
        Held::Key(KeyEvent::new(code, mods))
    }

    /// What `held` says of itself, each part counted afresh.
    fn counted(held: &HeldQueue, so_far: usize, most: usize) -> (usize, Vec<(usize, usize)>, bool) {
        let bytes = held.held.iter().map(Held::len).sum();
        let mut others = Vec::new();
        for (index, one) in held.held.iter().enumerate() {
            if !matches!(one, Held::Key(_)) {
                let behind = held.held.iter().skip(index).filter(|h| is_press(h));
                others.push((index, behind.count()));
            }
        }
        let (mut len, mut long) = (so_far, false);
        for (n, one) in held.held.iter().enumerate() {
            let (more, end) = on_a_line(one);
            len += more;
            long |= n == 0
                && match one {
                    Held::Paste(text, _) | Held::Lines(text, _) => {
                        longest(text.as_bytes(), so_far) > most
                    }
                    Held::Bytes(bytes) | Held::Pipe(bytes) => longest(bytes, so_far) > most,
                    Held::Key(_) => false,
                };
            if end.is_some() || n + 1 == held.held.len() {
                long |= end != Some(End::Dropped) && len > most;
                break;
            }
        }
        (bytes, others, long)
    }

    /// However it changes, what is kept is what a count of all that is held says.
    #[test]
    fn what_is_kept_is_what_a_count_says() {
        let mut held = HeldQueue::default();
        let mut seed = 1_u64;
        let mut roll = |n: u64| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed % n
        };
        let some = |n| match n {
            0 => key('\r'),
            1 => key('\x03'),
            2 => key('\x15'),
            3 => Held::Paste("one\ntwo and more\r\n".into(), None),
            4 => Held::Paste("text".into(), None),
            5 => Held::Bytes(b"\x1b[Mabc\n".to_vec()),
            6 => {
                let mut up = KeyEvent::from(KeyCode::Char('u'));
                up.kind = KeyEventKind::Release;
                Held::Key(up)
            }
            7 => Held::Key(KeyEvent::from(KeyCode::Up)),
            _ => key('k'),
        };
        let mut went = 0;
        for step in 0..20_000 {
            match roll(20) {
                0..9 => held.push_back(some(roll(16))),
                9 => held.push_front(some(roll(16))),
                10..18 => went += usize::from(held.pop_front().is_some()),
                18 if held.len() > 40 => {
                    let to = held.len() - 3;
                    held.truncate(to);
                }
                18 => {
                    let mut later = HeldQueue::default();
                    later.push_back(some(roll(16)));
                    later.push_back(some(roll(16)));
                    held.append(later);
                }
                _ => {
                    let first = held.others().next().map(|(index, _)| index);
                    if let Some(index) = first {
                        held.hold_as_lines(index);
                    }
                }
            }
            let so_far = usize::try_from(roll(6)).unwrap();
            let others = (held.others())
                .map(|(index, _)| (index, held.presses_from(index)))
                .collect();
            let kept = (held.bytes(), others, held.front_is_long(so_far, 9));
            assert_eq!(kept, counted(&held, so_far, 9), "step {step}");
        }
        assert!(went > 1000, "premise: {went} went");
    }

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
            assert_eq!(Text::from(text).longest(so_far), most, "{text:?}, {so_far}");
        }
    }

    #[test]
    fn lines_are_counted_however_they_end() {
        for (text, lines) in [
            ("ls\n", 1),
            ("one\ntwo", 2),
            ("one\r\ntwo\r\n", 2),
            ("one\rtwo\r", 2),
            ("one\n\ntwo", 3),
            ("", 0),
        ] {
            assert_eq!(lines_of(text.as_bytes()), lines, "{text:?}");
        }
    }
}
