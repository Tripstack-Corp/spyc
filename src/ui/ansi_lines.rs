//! A program's output turned into styled lines as it comes, each piece at its
//! own cost ([`IncrementalAnsiLines`]).
//!
//! The lines are those `app::util::buffer_to_lines` gives for all of the
//! output at once, wherever the pieces were cut: `ansi-to-tui` still says what
//! an SGR code does to a style, and what it makes of the rest is kept, down to
//! a line that isn't UTF-8 losing its text from there on.

use std::collections::VecDeque;

use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};

const ESC: u8 = 0x1b;

/// A control byte neither a line end, a tab nor an escape's start, which a
/// pager doesn't show.
pub const fn is_dropped_control(b: u8) -> bool {
    matches!(
        b,
        0x00..=0x08 | 0x0b..=0x0c | 0x0e..=0x1a | 0x1c..=0x1f | 0x7f
    )
}

/// Where the output has got to: all that the next byte's meaning depends on.
/// The lines are its caller's.
#[derive(Default)]
pub struct IncrementalAnsiLines {
    /// The style in force where the line started, which a `\r` that overwrites
    /// the line goes back to.
    line_start: Style,
    style: Style,
    /// The style in force before the last escape.
    before: Style,
    /// The start of an escape or a character whose rest is still to come.
    held: Vec<u8>,
    /// The last line has text or an escape, and no end yet.
    open: bool,
    /// The next text goes on in the line's last span.
    in_text: bool,
    /// The line had bytes that aren't UTF-8: the rest of it isn't shown.
    cut_short: bool,
    after_cr: bool,
    /// The bytes of the last line so far, shown or not.
    pub line_bytes: usize,
}

impl IncrementalAnsiLines {
    /// Read `bytes`, which follow what was read before, into `lines`, whose
    /// last one goes on if it had no end yet. `ended` gets the bytes each line
    /// that ends took.
    pub fn push_bytes(
        &mut self,
        mut bytes: &[u8],
        lines: &mut VecDeque<Line<'static>>,
        mut ended: impl FnMut(usize),
    ) {
        while let Some(&first) = bytes.first() {
            let mut taken = 1;
            match first {
                b'\r' => self.after_cr = true,
                b'\n' => {
                    self.end_line(lines);
                    ended(std::mem::take(&mut self.line_bytes) + 1);
                    bytes = &bytes[1..];
                    continue;
                }
                _ => {
                    if std::mem::take(&mut self.after_cr) {
                        self.overwrite_line(lines);
                    }
                    let is_text = |b: &u8| !matches!(b, b'\r' | b'\n') && !is_dropped_control(*b);
                    let text = bytes.iter().take_while(|b| is_text(b)).count();
                    if text > 0 {
                        self.read(&bytes[..text], lines);
                        taken = text;
                    }
                }
            }
            self.line_bytes += taken;
            bytes = &bytes[taken..];
        }
    }

    /// The output is over: show what was held for more to come.
    pub fn finish(&mut self, lines: &mut VecDeque<Line<'static>>) {
        let held = std::mem::take(&mut self.held);
        let Some(line) = lines.back_mut().filter(|_| !held.is_empty()) else {
            return;
        };
        if held[0] != ESC {
            self.cut_short(line);
        } else if matches!(held.get(1), Some(0x20..=0x2f)) {
            // An escape's intermediate bytes with no last one are text.
            self.before = self.style;
            self.in_text = false;
            self.say(&String::from_utf8_lossy(&held[1..]), line);
        }
    }

    /// Whether the last line has text or an escape, and no end yet.
    pub const fn has_an_open_line(&self) -> bool {
        self.open
    }

    /// The memory of what is held for the rest of an escape or a character.
    pub const fn held_bytes(&self) -> usize {
        self.held.capacity()
    }

    fn end_line(&mut self, lines: &mut VecDeque<Line<'static>>) {
        if self.open {
            self.finish(lines);
            if let Some(line) = lines.back_mut() {
                line.spans.shrink_to_fit();
            }
        } else {
            lines.push_back(Line::default());
        }
        self.line_start = self.style;
        self.start_line();
        self.after_cr = false;
    }

    /// Forget the line so far, escapes and all: text after a `\r` takes its
    /// place.
    fn overwrite_line(&mut self, lines: &mut VecDeque<Line<'static>>) {
        if self.open {
            lines.pop_back();
        }
        self.style = self.line_start;
        self.start_line();
    }

    fn start_line(&mut self) {
        self.before = self.style;
        self.held.clear();
        self.open = false;
        self.in_text = false;
        self.cut_short = false;
    }

    /// Read `bytes` of the last line: escapes and text.
    fn read(&mut self, bytes: &[u8], lines: &mut VecDeque<Line<'static>>) {
        if !std::mem::replace(&mut self.open, true) {
            lines.push_back(Line::default());
        }
        let Some(line) = lines.back_mut().filter(|_| !self.cut_short) else {
            return;
        };
        if self.held.is_empty() {
            self.read_in(bytes, line);
        } else {
            let read = self.held.len();
            let mut held = std::mem::take(&mut self.held);
            held.extend_from_slice(bytes);
            if held[0] == ESC && !is_string(&held) && escape_len(&held, read).is_none() {
                #[cfg(test)]
                parsed_in_tests::add(bytes.len());
                self.held = held;
            } else {
                self.read_in(&held, line);
            }
        }
    }

    /// Forget an escape with no end yet that has taken more than `bytes`: what
    /// comes next is read as text.
    pub fn let_go_of_an_escape_over(&mut self, bytes: usize) {
        if self.held.len() > bytes {
            self.held = Vec::new();
        }
    }

    fn read_in(&mut self, mut bytes: &[u8], line: &mut Line<'static>) {
        #[cfg(test)]
        parsed_in_tests::add(bytes.len());
        while let Some(&first) = bytes.first() {
            if first == ESC {
                let Some(len) = escape_len(bytes, 1) else {
                    // A string's text is never shown, so its start will do.
                    let len = if is_string(bytes) { 2 } else { bytes.len() };
                    self.held = bytes[..len].to_vec();
                    return;
                };
                let (escape, after) = bytes.split_at(len);
                self.before = self.style;
                self.style = style_after(self.style, escape);
                self.in_text = false;
                bytes = after;
            }
            let end = bytes.iter().position(|&b| b == ESC);
            let (text, after) = bytes.split_at(end.unwrap_or(bytes.len()));
            match std::str::from_utf8(text) {
                Ok(text) => self.say(text, line),
                Err(e) if after.is_empty() && e.error_len().is_none() => {
                    let (text, rest) = text.split_at(e.valid_up_to());
                    self.say(&String::from_utf8_lossy(text), line);
                    self.held = rest.to_vec();
                }
                Err(_) => return self.cut_short(line),
            }
            bytes = after;
        }
    }

    fn say(&mut self, text: &str, line: &mut Line<'static>) {
        if text.is_empty() {
            return;
        }
        match line.spans.last_mut().filter(|_| self.in_text) {
            Some(span) => span.content.to_mut().push_str(text),
            None => line.spans.push(Span::styled(text.to_owned(), self.style)),
        }
        self.in_text = true;
    }

    /// The text since the last escape isn't UTF-8: neither it nor the rest of
    /// the line is shown, nor does that escape count.
    fn cut_short(&mut self, line: &mut Line<'static>) {
        if self.in_text {
            line.spans.pop();
        }
        self.style = self.before;
        self.held.clear();
        self.cut_short = true;
    }
}

/// Whether `bytes`, an escape, start a string: a title, a link and the like.
fn is_string(bytes: &[u8]) -> bool {
    matches!(bytes.get(1), Some(b']' | b'P' | b'X' | b'^' | b'_'))
}

/// The bytes of the escape `bytes` start with, or `None` if it isn't all there.
/// The first `read` of them, one or more, are known not to have its end. A
/// string goes on to the next escape, as its closing BEL is a control byte
/// already dropped.
fn escape_len(bytes: &[u8], read: usize) -> Option<usize> {
    let find = |from: usize, is_end: fn(&u8) -> bool| {
        let end = bytes[from..].iter().position(is_end);
        end.map(|i| from + i)
    };
    if is_string(bytes) {
        return find(read, |&b| b == ESC);
    }
    if *bytes.get(1)? == b'[' {
        return find(read.max(2), u8::is_ascii_alphabetic).map(|last| last + 1);
    }
    let last = find(read, |b| !matches!(b, 0x20..=0x2f))?;
    Some(match bytes[last] {
        0x30..=0x7e => last + 1,
        _ => 1,
    })
}

/// `style` once `escape` has been read.
fn style_after(style: Style, escape: &[u8]) -> Style {
    use ansi_to_tui::IntoText as _;
    if !(escape.starts_with(b"\x1b[") && escape.ends_with(b"m")) {
        return style;
    }
    let mut bytes = sgr(style).into_bytes();
    bytes.extend_from_slice(escape);
    bytes.push(b'x');
    let text = bytes.into_text().unwrap_or_default();
    let span = text.lines.first().and_then(|line| line.spans.last());
    span.map_or(style, |span| span.style)
}

/// The colours SGR 30 to 37 and 90 to 97 set, in order.
const NAMED: [Color; 16] = [
    Color::Black,
    Color::Red,
    Color::Green,
    Color::Yellow,
    Color::Blue,
    Color::Magenta,
    Color::Cyan,
    Color::Gray,
    Color::DarkGray,
    Color::LightRed,
    Color::LightGreen,
    Color::LightYellow,
    Color::LightBlue,
    Color::LightMagenta,
    Color::LightCyan,
    Color::White,
];

/// The SGR code that sets `style`, one that [`style_after`] gave.
fn sgr(style: Style) -> String {
    use std::fmt::Write as _;
    let mut code = String::from("\x1b[0");
    for (colour, base) in [(style.fg, 30), (style.bg, 40)] {
        // Writing to a String can't fail.
        let _ = match colour {
            Some(Color::Rgb(r, g, b)) => write!(code, ";{};2;{r};{g};{b}", base + 8),
            Some(Color::Indexed(n)) => write!(code, ";{};5;{n}", base + 8),
            Some(named) => match NAMED.iter().position(|&c| c == named) {
                Some(n @ 0..=7) => write!(code, ";{}", base + n),
                Some(n) => write!(code, ";{}", base + 60 + n - 8),
                None => Ok(()),
            },
            None => Ok(()),
        };
    }
    // SGR 1 to 9 set the modifiers in the order of their bits.
    for bit in 0..Modifier::all().bits().count_ones() {
        if style.add_modifier.bits() & (1 << bit) != 0 {
            let _ = write!(code, ";{}", bit + 1);
        }
    }
    code + "m"
}

/// The bytes tests have had parsed, on their own thread.
#[cfg(test)]
pub mod parsed_in_tests {
    thread_local! {
        static BYTES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }

    pub fn add(n: usize) {
        BYTES.set(BYTES.get() + n);
    }

    pub fn during(f: impl FnOnce()) -> usize {
        BYTES.set(0);
        f();
        BYTES.get()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each style an escape can set comes back from the code written for it.
    #[test]
    fn a_style_survives_the_code_that_sets_it() {
        let modifiers =
            (0..9).map(|bit| Style::new().add_modifier(Modifier::from_bits_retain(1 << bit)));
        let others = [
            Color::Indexed(3),
            Color::Indexed(208),
            Color::Rgb(0, 10, 255),
        ];
        let colours = NAMED.into_iter().chain(others);
        let coloured = colours.flat_map(|c| [Style::new().fg(c), Style::new().bg(c)]);
        let all = Style::new()
            .fg(Color::LightRed)
            .bg(Color::Rgb(1, 2, 3))
            .add_modifier(Modifier::all());
        for style in modifiers.chain(coloured).chain([Style::new(), all]) {
            // From another style, which the code must clear.
            let other = Style::new().bg(Color::Blue).add_modifier(Modifier::BOLD);
            assert_eq!(style_after(other, sgr(style).as_bytes()), style);
        }
    }
}
