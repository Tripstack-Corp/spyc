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

    /// For the engine alone, with its lock held.
    pub fn publish(&self, modes: Modes) {
        self.0.store(modes.pack(), Ordering::Release);
    }
}

/// What the program asked for, as the pane's callers ask it.
impl super::Pane {
    /// True when the child has switched to the xterm alternate screen
    /// (`\e[?1049h` or `\e[?47h`). Full-screen TUIs (codex, claude
    /// post-startup, vim, htop, lazygit) live there. Content drawn in
    /// alt-screen never enters main-screen scrollback, so spyc's
    /// `^a v` scroll-back has nothing to show in that mode — callers
    /// can flash a hint pointing the user at the app's own history
    /// viewer instead.
    pub fn is_alternate_screen(&self) -> bool {
        self.modes.get().alternate_screen
    }

    /// Has the child enabled bracketed-paste mode (DECSET 2004)? Gates paste
    /// wrapping: claude/codex/a shell with the mode on want the `\e[200~`…`\e[201~`
    /// markers; a plain shell that never turned it on (e.g. a remote `/bin/sh`
    /// over ssh) would take those bytes as literal input.
    pub fn bracketed_paste_enabled(&self) -> bool {
        self.modes.get().bracketed_paste
    }

    /// Has the child asked for mouse reporting, and in which protocol/encoding?
    ///
    /// The gate on forwarding: when the mode is `None` the child never opted in,
    /// and the escape bytes would land as literal input at its prompt — the same
    /// failure [`Self::bracketed_paste_enabled`] exists to prevent (#170).
    pub fn mouse_protocol(&self) -> (MouseMode, MouseEncoding) {
        self.modes.get().mouse
    }

    /// True when the child requested any mouse reporting.
    pub fn wants_mouse(&self) -> bool {
        self.mouse_protocol().0 != MouseMode::None
    }

    /// Has the child switched its cursor keys to application mode (DECCKM,
    /// `\e[?1h`)? Selects the SS3 arrow form in [`super::input::encode_key`] — a strict
    /// child in this mode drops the CSI form, which presents as a pane whose
    /// arrows do nothing while bare control bytes (`^C`) still land.
    pub fn application_cursor(&self) -> bool {
        self.modes.get().application_cursor
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
