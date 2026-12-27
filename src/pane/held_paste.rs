//! A paste that would run by itself, held until the program asks for paste
//! marks or the user says how it goes (#2635); and what a tab drops while it
//! starts, said.
//!
//! A shell that has asked for pastes to be marked takes one as text to edit.
//! One that hasn't runs each line as it comes, and a shell still reading its
//! startup file hasn't asked *yet*: the terminal keeps the lines for it, so
//! the marks can't be added once it asks. No answer from a program says that
//! it never will ask, and no wait proves it, so nothing here goes by a clock:
//! the lines go marked once the program asks, or as they are once the user
//! says so by a chord (`app::held_lines`), and until then they wait, with all
//! that is typed or pasted after them.
//!
//! One line with its line end is held as well. A terminal would run it at
//! once, but so would the shell that is up a second later put it on its
//! prompt: held, it does the same whenever it comes, and never runs unread. A
//! paste with no line end runs nothing and goes at once.
//!
//! Only a program that runs what it reads is waited for
//! ([`runs_its_input`]): `cat` never asks and gets its paste at once. Once the
//! program has asked, its pastes go by its mode, on or off, as in any
//! terminal: what a shell runs turns the marks off and reads its own input.
//! What a program in front of the shell asked for says nothing of the shell
//! ([`super::who_asked`]).
//!
//! That is for a paste to come. Lines that wait already go in only while the
//! marks are on: a shell's first asking can be over as spyc sees it, turned
//! off for a command typed ahead, and lines sent then would be read at the
//! next prompt as typed.
//!
//! Who asked, and that the user let the tab's pastes in, goes on to the pane
//! that takes the tab back ([`Knew`]).

use std::fmt;

use super::Pane;
use super::pty_host::ProgramEnd;
use super::runs_input::runs_its_input;
use super::send::Held;
use super::who_asked::WhoAsked;

/// What a tab still starting says of what is typed at it.
const DROPPED: &str =
    "the tab is still starting: what was typed or pasted didn't reach its program";
/// The same, once it has started: the start's own line covered the first.
const DROPPED_BEFORE: &str =
    "the tab has started: what was typed or pasted before that didn't reach its program";
const ENDED: &str = "not pasted: the program ended before it asked for pastes to be marked";

/// What a pane knows of its program's pastes that the pane taking its place
/// can't read for itself: its jar's snapshot says the mode, not whose it is.
#[derive(Clone, Debug, Default)]
pub(super) struct Knew {
    /// Who has asked for marks.
    who: WhoAsked,
    /// The user has said to send its pastes as they are.
    allowed: bool,
}

/// What a pane knows of the pastes it may hold.
#[derive(Default)]
pub(super) struct Pastes {
    /// The program runs what it reads.
    guarded: bool,
    knew: Knew,
    /// The count of askings at the last look ([`super::modes`]).
    asks_seen: u8,
    /// What the user is to be told ([`Pane::take_input_notes`]).
    notes: Vec<String>,
}

/// What a pane holds from a program that would run it: the lines pasted, and
/// the keys typed after them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LinesHeld {
    pub lines: usize,
    pub keys: usize,
}

impl LinesHeld {
    /// Whether it is one line and nothing else.
    pub const fn is_one(self) -> bool {
        self.lines == 1 && self.keys == 0
    }

    fn count(&mut self, held: &Held) {
        use crossterm::event::KeyEventKind;
        match held {
            Held::Key(key) => self.keys += usize::from(key.kind != KeyEventKind::Release),
            Held::Paste(text) | Held::Lines(text) => self.lines += lines_of(text.as_bytes()),
            Held::Bytes(bytes) | Held::Pipe(bytes) => {
                // A key sent as its byte, or what a file or a chord sends.
                if bytes.len() > 1 && bytes.contains(&b'\n') {
                    self.lines += lines_of(bytes);
                } else {
                    self.keys += 1;
                }
            }
            Held::Dropped => {}
        }
    }
}

impl fmt::Display for LinesHeld {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let s = |n: usize| if n == 1 { "" } else { "s" };
        write!(f, "{} line{}", self.lines, s(self.lines))?;
        if self.keys > 0 {
            write!(f, " and {} key{}", self.keys, s(self.keys))?;
        }
        Ok(())
    }
}

/// The lines in `text`, however they end; the last may have no end.
fn lines_of(text: &[u8]) -> usize {
    let ends = |(at, byte): (usize, &u8)| match byte {
        b'\n' => true,
        b'\r' => text.get(at + 1) != Some(&b'\n'),
        _ => false,
    };
    let ended = text.iter().enumerate().filter(|line| ends(*line)).count();
    ended + usize::from(!matches!(text.last(), None | Some(b'\n' | b'\r')))
}

impl Pane {
    /// Note what `command`, just started here or taken back, does with a paste.
    pub(super) fn guard_pastes(&mut self, command: &str) {
        self.pastes.guarded = runs_its_input(command);
    }

    /// Whether the paste `text` would run by itself, as things are: the marks
    /// are off, who is in front hasn't asked for them, and the user hasn't
    /// said to send it.
    pub(super) fn would_run(&self, text: &str) -> bool {
        self.pastes.guarded
            && !self.user_lets_in()
            && !self.bracketed_paste_enabled()
            && !self.pastes.knew.who.lets_in()
            && text.contains(['\n', '\r'])
    }

    /// Whether the user has said to send this program's pastes as they are.
    pub(super) const fn user_lets_in(&self) -> bool {
        self.pastes.knew.allowed
    }

    /// Note who is in front and what was asked for since the last look. Not
    /// before the replay is read: it is told of now, not of what is replayed.
    pub(super) fn look_who_asked(&mut self) {
        if !self.pastes.guarded || self.starting || !self.host.replay_ended() {
            return;
        }
        // The marks first: the jar names who is in front ahead of what that
        // program printed, so what is read next is as new as they are.
        let (asks, on) = self.modes.marks_asked();
        let front = self.foreground_pgrp();
        let program = self.process_id();
        let pastes = &mut self.pastes;
        let asked = asks != pastes.asks_seen;
        if pastes.knew.who.look(program, front, asked, on) {
            pastes.asks_seen = asks;
        }
    }

    /// Something is about to be sent: with the marks on, it says who asked.
    pub(super) fn settle_who_asked(&mut self) {
        if self.pastes.knew.who.unsettled() && self.bracketed_paste_enabled() {
            let front = self.foreground_pgrp();
            self.pastes.knew.who.sent_with_marks_on(front);
        }
    }

    /// What this pane knows for the pane that takes its place.
    pub(super) fn knew(&mut self) -> Knew {
        self.look_who_asked();
        self.pastes.knew.clone()
    }

    /// Take over what the pane this one replaces knew: the program is the same.
    pub(super) fn know(&mut self, earlier: Knew) {
        self.pastes.knew.who.take_over(earlier.who);
        self.pastes.knew.allowed |= earlier.allowed;
    }

    /// Whether `held` is a paste that waits for marks.
    pub(super) fn waits_for_marks(&self, held: &Held) -> bool {
        match held {
            Held::Paste(text) => self.would_run(text),
            Held::Lines(_) => !self.user_lets_in() && !self.bracketed_paste_enabled(),
            _ => false,
        }
    }

    /// Have each paste held for another reason that would run now wait for the
    /// marks to be on, whoever asks for them meanwhile.
    pub(super) fn keep_what_would_run(&mut self) {
        let mut all = std::mem::take(&mut self.held_input.0);
        for held in &mut all {
            if let Held::Paste(text) = held
                && self.would_run(text)
            {
                *held = Held::Lines(std::mem::take(text));
            }
        }
        self.held_input.0 = all;
    }

    /// Hold `held` behind what is held already.
    pub(super) fn hold(&mut self, held: Held) {
        self.held_input.0.push(held);
    }

    /// Whether what is sent now goes nowhere: a stand-in's program is still to
    /// start, and keys held for it would answer a prompt they weren't typed
    /// for.
    pub(super) const fn drops_input(&self) -> bool {
        self.starting && !self.holds_input
    }

    /// Say that input was dropped, once here and once by the pane that takes
    /// this one's place.
    pub(super) fn note_dropped(&mut self) {
        let noted = |held: &Held| matches!(held, Held::Dropped);
        if !self.held_input.0.iter().any(noted) {
            self.held_input.0.push(Held::Dropped);
            self.pastes.notes.push(DROPPED.into());
        }
    }

    /// The pane that took a stand-in's place says what that dropped.
    pub(super) fn say_dropped_before(&mut self) {
        self.pastes.notes.push(DROPPED_BEFORE.into());
    }

    /// Say that input held couldn't be sent, `e` saying why.
    pub(super) fn say_not_sent(&mut self, e: &anyhow::Error) {
        let said = format!("what was held for the program wasn't sent: {e:#}");
        self.pastes.notes.push(said);
    }

    /// Where the first paste that waits for marks alone is among what is held.
    fn first_waiting(&self) -> Option<usize> {
        if self.starting || self.host.closed || !self.host.replay_ended() {
            return None;
        }
        (self.held_input.0.iter()).position(|h| self.waits_for_marks(h))
    }

    /// The lines held until the program asks for marks, and all that is held
    /// behind them.
    pub fn lines_held(&self) -> Option<LinesHeld> {
        let from = self.first_waiting()?;
        let mut all = LinesHeld { lines: 0, keys: 0 };
        for held in &self.held_input.0[from..] {
            all.count(held);
        }
        Some(all)
    }

    /// Whether this pane holds a paste its program hasn't been sent.
    pub fn holds_a_paste(&self) -> bool {
        (self.held_input.0.iter()).any(|held| matches!(held, Held::Paste(_) | Held::Lines(_)))
    }

    /// Send the lines held as they are, and this program's pastes from now on:
    /// what was sent, if any were held.
    pub fn send_held_lines(&mut self) -> Option<LinesHeld> {
        let held = self.lines_held()?;
        self.pastes.knew.allowed = true;
        self.settle_kitty_answer();
        Some(held)
    }

    /// Forget the lines held, and what was typed after them: what was dropped,
    /// if any were held.
    pub fn drop_held_lines(&mut self) -> Option<LinesHeld> {
        let held = self.lines_held()?;
        let from = self.first_waiting()?;
        self.held_input.0.truncate(from);
        Some(held)
    }

    /// A paste whose program has ended goes nowhere: say so.
    pub(super) fn drop_pastes_of_the_ended(&mut self) {
        let ended = (self.exit_status())
            .is_some_and(|status| !matches!(ProgramEnd::of(status), ProgramEnd::Lost(_)));
        let from = (self.held_input.0.iter()).position(|h| self.waits_for_marks(h));
        if let Some(from) = from.filter(|_| ended) {
            self.held_input.0.truncate(from);
            self.pastes.notes.push(ENDED.into());
        }
    }

    /// What became of input that never reached the program, since last asked:
    /// each a sentence for the user.
    pub fn take_input_notes(&mut self) -> Vec<String> {
        std::mem::take(&mut self.pastes.notes)
    }
}

#[cfg(test)]
mod tests {
    use super::{Held, LinesHeld, lines_of};
    use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};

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

    /// A key counts once, pressed and let go; what a file sends counts by its
    /// lines.
    #[test]
    fn what_is_held_is_counted_as_the_user_made_it() {
        let key = |kind| {
            Held::Key(KeyEvent::new_with_kind(
                KeyCode::Char('k'),
                KeyModifiers::NONE,
                kind,
            ))
        };
        let mut all = LinesHeld { lines: 0, keys: 0 };
        for held in [
            Held::Paste("one\ntwo\n".into()),
            key(KeyEventKind::Press),
            key(KeyEventKind::Release),
            Held::Bytes(b"\n".to_vec()),
            Held::Bytes(b"a file\nof two lines".to_vec()),
            Held::Dropped,
        ] {
            all.count(&held);
        }
        assert_eq!(all.to_string(), "4 lines and 2 keys");
        assert_eq!(LinesHeld { lines: 1, keys: 0 }.to_string(), "1 line");
        assert_eq!(
            LinesHeld { lines: 1, keys: 1 }.to_string(),
            "1 line and 1 key"
        );
    }
}
