//! What a program has asked of its terminal, readable without the engine's
//! lock.
//!
//! The parser worker holds that lock for as long as it parses, and a wake
//! looks at every tab of every project, so a look at a mode must not wait for
//! a busy tab. The engine publishes its modes here at the end of each change,
//! with its lock still held: whoever has seen output on the screen, which
//! takes the lock, has the modes set before that output, and a key typed at
//! it is encoded by them.

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use super::engine::{MouseEncoding, MouseMode};

/// The modes, all as of one moment.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Modes {
    /// The kitty keyboard flags in force on the screen showing.
    pub kitty_flags: u8,
    /// Cursor keys in application mode (DECCKM).
    pub application_cursor: bool,
    /// Pastes in brackets (DECSET 2004).
    pub bracketed_paste: bool,
    /// The alternate screen is showing.
    pub alternate_screen: bool,
    /// The mouse reports asked for, and in which encoding.
    pub mouse: (MouseMode, MouseEncoding),
    /// The program said something about itself that nobody has taken yet
    /// ([`super::engine::Engine::take_program_events`]).
    pub program_events: bool,
}

const APPLICATION_CURSOR: u32 = 1 << 8;
const BRACKETED_PASTE: u32 = 1 << 9;
const ALTERNATE_SCREEN: u32 = 1 << 10;
const PROGRAM_EVENTS: u32 = 1 << 11;
const MOUSE_MODE: u32 = 12;
const MOUSE_ENCODING: u32 = 16;
/// Not a mode of the moment: how often marks were asked for, in the top byte.
const ASKS: u32 = 24;

const MOUSE_MODES: [MouseMode; 5] = [
    MouseMode::None,
    MouseMode::Press,
    MouseMode::PressRelease,
    MouseMode::ButtonMotion,
    MouseMode::AnyMotion,
];
const MOUSE_ENCODINGS: [MouseEncoding; 3] = [
    MouseEncoding::Default,
    MouseEncoding::Utf8,
    MouseEncoding::Sgr,
];

impl Modes {
    /// In one word, so no reader sees half of a change.
    fn pack(self) -> u32 {
        let flag = |on: bool, bit: u32| if on { bit } else { 0 };
        u32::from(self.kitty_flags)
            | flag(self.application_cursor, APPLICATION_CURSOR)
            | flag(self.bracketed_paste, BRACKETED_PASTE)
            | flag(self.alternate_screen, ALTERNATE_SCREEN)
            | flag(self.program_events, PROGRAM_EVENTS)
            | (self.mouse.0 as u32) << MOUSE_MODE
            | (self.mouse.1 as u32) << MOUSE_ENCODING
    }

    fn unpack(word: u32) -> Self {
        let at = |shift: u32| (word >> shift & 0xf) as usize;
        Self {
            kitty_flags: word as u8,
            application_cursor: word & APPLICATION_CURSOR != 0,
            bracketed_paste: word & BRACKETED_PASTE != 0,
            alternate_screen: word & ALTERNATE_SCREEN != 0,
            program_events: word & PROGRAM_EVENTS != 0,
            mouse: (
                MOUSE_MODES.get(at(MOUSE_MODE)).copied().unwrap_or_default(),
                MOUSE_ENCODINGS
                    .get(at(MOUSE_ENCODING))
                    .copied()
                    .unwrap_or_default(),
            ),
        }
    }
}

/// An engine's [`Modes`] as it last published them, shared with the pane that
/// hosts it.
#[derive(Clone, Debug, Default)]
pub struct SharedModes(Arc<AtomicU32>);

impl SharedModes {
    pub fn get(&self) -> Modes {
        Modes::unpack(self.0.load(Ordering::Acquire))
    }

    /// How often a program has asked for pastes to be marked, and whether they
    /// are to be now, both as of one moment. The count tells two looks apart
    /// and no more: it starts at 0, never comes back to it, and wraps.
    pub fn marks_asked(&self) -> (u8, bool) {
        let word = self.0.load(Ordering::Acquire);
        ((word >> ASKS) as u8, word & BRACKETED_PASTE != 0)
    }

    /// Whether any program has ever asked for pastes to be marked.
    pub fn asked_for_marks(&self) -> bool {
        self.marks_asked().0 != 0
    }

    /// A program has asked for pastes to be marked, though the next publish
    /// may not show it. For the engine alone, with its lock held.
    pub fn note_asked(&self) {
        let word = self.0.load(Ordering::Acquire);
        self.0.store(one_more_ask(word), Ordering::Release);
    }

    /// For the engine alone, with its lock held.
    pub fn publish(&self, modes: Modes) {
        let mut word = self.0.load(Ordering::Acquire);
        if modes.bracketed_paste && word & BRACKETED_PASTE == 0 {
            word = one_more_ask(word);
        }
        let asks = word >> ASKS << ASKS;
        self.0.store(modes.pack() | asks, Ordering::Release);
    }
}

fn one_more_ask(word: u32) -> u32 {
    let asks = ((word >> ASKS) as u8).checked_add(1).unwrap_or(1);
    word & !(0xff << ASKS) | u32::from(asks) << ASKS
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A program that turned the marks off again has still asked for them.
    #[test]
    fn marks_once_asked_for_stay_asked_for() {
        let shared = SharedModes::default();
        shared.publish(Modes::default());
        assert!(!shared.asked_for_marks());
        for bracketed_paste in [true, false] {
            shared.publish(Modes {
                bracketed_paste,
                ..Modes::default()
            });
            assert!(shared.asked_for_marks());
            assert_eq!(shared.get().bracketed_paste, bracketed_paste);
        }
    }

    /// Each time the marks go on counts, and none leaves the count at 0.
    #[test]
    fn each_asking_for_marks_changes_the_count() {
        let shared = SharedModes::default();
        for _ in 0..300 {
            let (before, _) = shared.marks_asked();
            for bracketed_paste in [true, true, false] {
                shared.publish(Modes {
                    bracketed_paste,
                    ..Modes::default()
                });
                let (asks, on) = shared.marks_asked();
                assert_eq!(on, bracketed_paste);
                assert_eq!(asks, before.checked_add(1).unwrap_or(1));
            }
        }
    }

    /// Every mode comes back as it went in, and alone.
    #[test]
    fn each_mode_survives_the_word_it_is_kept_in() {
        let mut all = vec![Modes::default()];
        all.extend((0..=u8::MAX).map(|kitty_flags| Modes {
            kitty_flags,
            ..Modes::default()
        }));
        for mode in MOUSE_MODES {
            all.extend(MOUSE_ENCODINGS.map(|encoding| Modes {
                mouse: (mode, encoding),
                ..Modes::default()
            }));
        }
        let set: [fn(&mut Modes); 4] = [
            |m| m.application_cursor = true,
            |m| m.bracketed_paste = true,
            |m| m.alternate_screen = true,
            |m| m.program_events = true,
        ];
        all.extend(set.map(|set| {
            let mut modes = Modes::default();
            set(&mut modes);
            modes
        }));
        let shared = SharedModes::default();
        for modes in all {
            shared.publish(modes);
            assert_eq!(shared.get(), modes);
        }
    }
}
