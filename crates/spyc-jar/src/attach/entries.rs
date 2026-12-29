//! What the program has on the stacks of the client's terminal: the kitty keyboard's,
//! one for each screen, and the window title's. What gives the terminal back as the
//! client ends, its reset or a signal's handler ([`left`]), takes off what the program
//! left there and no more. One more is the shell's own, which a spyc that quit or
//! detached took nothing of (#1847).

use std::sync::atomic::{AtomicU32, Ordering};

/// The longest start of a sequence kept for the rest of it.
const LONGEST: usize = 16;

/// The entries left by the output shown so far.
#[derive(Debug, Default)]
pub(super) struct Entries {
    /// On the main screen and on the alternate one.
    keyboard: [usize; 2],
    alternate: bool,
    /// Of the terminal, and of the one that tmux, being it, is in.
    titles: [usize; 2],
    /// A sequence's start, that the output so far ended in.
    begun: Vec<u8>,
    /// Its escape came doubled, as in what tmux passes on.
    doubled: bool,
    /// The terminal is the shell's again.
    given_back: bool,
}

/// What a signal's handler is to take off, each number at most 255.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Left {
    /// On the screen that is shown.
    pub keyboard: u8,
    /// On the main screen, once the alternate one is left.
    pub keyboard_below: u8,
    pub title: u8,
    /// On the terminal that tmux is in.
    pub title_around_tmux: u8,
}

/// [`Left`], a byte each.
static LEFT: AtomicU32 = AtomicU32::new(0);

/// What the program has on the terminal's stacks now. A signal's handler may ask.
pub fn left() -> Left {
    let [keyboard, keyboard_below, title, title_around_tmux] =
        LEFT.load(Ordering::SeqCst).to_le_bytes();
    Left {
        keyboard,
        keyboard_below,
        title,
        title_around_tmux,
    }
}

impl Entries {
    /// The terminal is the shell's again, with nothing of the program's on it.
    pub(super) fn give_back(&mut self) {
        *self = Self {
            given_back: true,
            ..Self::default()
        };
    }

    /// Whether it is, so that nothing more is shown.
    pub(super) const fn given_back(&self) -> bool {
        self.given_back
    }

    /// `bytes` of the program's output are shown.
    pub(super) fn shown(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            if byte == 0x1b {
                self.doubled = self.begun == [0x1b];
                self.begun.clear();
                self.begun.push(byte);
            } else if !self.begun.is_empty() {
                self.begun.push(byte);
                match self.begun[1..] {
                    [b'['] | [b'[', .., b'0'..=b'?'] if self.begun.len() < LONGEST => {}
                    _ => {
                        self.count();
                        self.begun.clear();
                    }
                }
            }
        }
    }

    /// Count the sequence that has ended.
    fn count(&mut self) {
        let keyboard = &mut self.keyboard[usize::from(self.alternate)];
        let titles = &mut self.titles[usize::from(self.doubled)];
        match &self.begun[1..] {
            b"[?1049h" => self.alternate = true,
            b"[?1049l" => self.alternate = false,
            [b'[', b'>', .., b'u'] => *keyboard += 1,
            [b'[', b'<', many @ .., b'u'] => {
                let many = std::str::from_utf8(many).ok().and_then(|n| n.parse().ok());
                *keyboard = keyboard.saturating_sub(many.unwrap_or(1));
            }
            b"[22;0t" => *titles += 1,
            b"[23;0t" => *titles = titles.saturating_sub(1),
            _ => {}
        }
    }

    /// The keyboard's entries on the screen shown, and on the main one below it.
    const fn keyboards(&self) -> (usize, usize) {
        let [main, alternate] = self.keyboard;
        if self.alternate {
            (alternate, main)
        } else {
            (main, 0)
        }
    }

    /// Say what is left to a signal's handler ([`left`]).
    pub(super) fn tell(&self) {
        let byte = |many: usize| u8::try_from(many).unwrap_or(u8::MAX);
        let (keyboard, below) = self.keyboards();
        let [title, around_tmux] = self.titles.map(byte);
        let left = [byte(keyboard), byte(below), title, around_tmux];
        LEFT.store(u32::from_le_bytes(left), Ordering::SeqCst);
    }

    /// `reset`, which takes one entry off each stack, for what is there.
    pub(super) fn taken_off_by(&self, reset: &str) -> String {
        const LEAVE: &str = "\x1b[?1049l";
        let pop = |many: usize| match many {
            0 => String::new(),
            many => format!("\x1b[<{many}u"),
        };
        let (keyboard, below) = self.keyboards();
        let [title, around_tmux] = self.titles;
        let titles =
            "\x1b[23;0t".repeat(title) + &"\x1bPtmux;\x1b\x1b[23;0t\x1b\\".repeat(around_tmux);
        reset
            .replace("\x1b[<1u", &pop(keyboard))
            .replace(LEAVE, &format!("{LEAVE}{}", pop(below)))
            .replace("\x1b[23;0t", &titles)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RESET: &str = "a\x1b[<1ub\x1b[23;0tc";

    /// The reset after `output`, however it is cut in two.
    fn reset_after(output: &str) -> String {
        let resets: Vec<String> = (0..=output.len())
            .map(|cut| {
                let mut entries = Entries::default();
                entries.shown(&output.as_bytes()[..cut]);
                entries.shown(&output.as_bytes()[cut..]);
                entries.taken_off_by(RESET)
            })
            .collect();
        assert!(resets.iter().all(|r| *r == resets[0]), "{resets:?}");
        resets[0].clone()
    }

    #[test]
    fn only_what_the_program_left_is_taken_off() {
        for (output, reset) in [
            ("no entry \x1b[1;1H\x1b[0m", "abc"),
            ("\x1b[>1u\x1b[22;0tdrawn", RESET),
            (
                "\x1b[>1u\x1b[22;0tdrawn\x1b[<1u\x1b[?1049l\x1b[23;0tsaved",
                "abc",
            ),
            ("\x1b[>1u\x1b[22;0t$ \x1b[<1u", "ab\x1b[23;0tc"),
            // An editor's own, by the shorter form, and by a number.
            ("\x1b[>1u\x1b[>3u\x1b[<u", "a\x1b[<1ubc"),
            ("\x1b[>1u\x1b[>3u\x1b[<2u", "abc"),
            // A pop of what isn't there owes nothing.
            ("\x1b[<1u\x1b[>1u", "a\x1b[<1ubc"),
            // Wrapped for tmux.
            (
                "\x1bPtmux;\x1b\x1b[22;0t\x1b\\",
                "ab\x1bPtmux;\x1b\x1b[23;0t\x1b\\c",
            ),
            // Not a push: a question and a change of the top entry's flags.
            ("\x1b[?u\x1b[=3;1u", "abc"),
        ] {
            assert_eq!(reset_after(output), reset, "{output:?}");
        }
    }

    /// Each screen has a keyboard stack of its own, more than one entry may be left,
    /// and tmux keeps titles apart from the terminal's around it.
    #[test]
    fn what_is_left_is_taken_off_where_it_is() {
        const LEAVE: &str = "\x1b[<1u\x1b[?1049l\x1b[23;0t";
        for (output, reset) in [
            // Set up again as its client came back.
            (
                "\x1b[?1049h\x1b[>1u\x1b[22;0t\x1b[?1049h\x1b[<1u\x1b[>1u\x1b[22;0t",
                "\x1b[<1u\x1b[?1049l\x1b[23;0t\x1b[23;0t",
            ),
            // A program's, on the main screen, then on both.
            ("\x1b[>1u\x1b[>5u", "\x1b[<2u\x1b[?1049l"),
            ("\x1b[>5u\x1b[?1049h\x1b[>1u", "\x1b[<1u\x1b[?1049l\x1b[<1u"),
            // One that ended on the alternate screen, which has been left.
            ("\x1b[?1049h\x1b[>1u\x1b[?1049l", "\x1b[?1049l"),
            // A pop on the one takes nothing off the other.
            ("\x1b[>5u\x1b[?1049h\x1b[<1u", "\x1b[?1049l\x1b[<1u"),
            (
                "\x1bPtmux;\x1b\x1b[22;0t\x1b\\",
                "\x1b[?1049l\x1bPtmux;\x1b\x1b[23;0t\x1b\\",
            ),
            // One on each of the two terminals.
            (
                "\x1bPtmux;\x1b\x1b[22;0t\x1b\\\x1b[22;0t",
                "\x1b[?1049l\x1b[23;0t\x1bPtmux;\x1b\x1b[23;0t\x1b\\",
            ),
            (
                "\x1bPtmux;\x1b\x1b[22;0t\x1b\\\x1b[22;0t\x1b[23;0t",
                "\x1b[?1049l\x1bPtmux;\x1b\x1b[23;0t\x1b\\",
            ),
            (
                "\x1b[22;0t\x1bPtmux;\x1b\x1b[23;0t\x1b\\",
                "\x1b[?1049l\x1b[23;0t",
            ),
        ] {
            let mut entries = Entries::default();
            entries.shown(output.as_bytes());
            assert_eq!(entries.taken_off_by(LEAVE), reset, "{output:?}");
        }
    }
}
