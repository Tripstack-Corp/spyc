//! What a program has asked of its terminal, readable without the engine's
//! lock.
//!
//! The parser worker holds that lock for as long as it parses, and a wake
//! looks at every tab of every project, so a look at a mode must not wait for
//! a busy tab. The engine publishes its modes here at the end of each change,
//! with its lock still held: whoever has seen output on the screen, which
//! takes the lock, has the modes set before that output, and a key typed at
//! it is encoded by them.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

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

/// That marks were asked for (DECSET 2004), so many times in a row.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Asking {
    /// The process group in front as the output that asks was read, if known.
    pub group: Option<u32>,
    pub times: u32,
}

/// The most askings kept for a pane that never looks at them.
const ASKINGS: usize = 16;

/// The marks asked for since the pane last looked.
#[derive(Debug, Default)]
struct Asked {
    /// The group in front of what is parsed now.
    front: Option<u32>,
    askings: Vec<Asking>,
}

#[derive(Debug, Default)]
struct Shared {
    word: AtomicU32,
    /// Askings noted during the current `process` call, folded into `asked` at
    /// [`SharedModes::publish`]. Atomic so `publish` can skip locking `asked`
    /// when neither the packed mode bits nor `noted` changed.
    noted: AtomicU32,
    /// Held as the word is written when askings are recorded or drained.
    asked: Mutex<Asked>,
}

/// An engine's [`Modes`] as it last published them, shared with the pane that
/// hosts it.
#[derive(Clone, Debug, Default)]
pub struct SharedModes(Arc<Shared>);

impl SharedModes {
    pub fn get(&self) -> Modes {
        Modes::unpack(self.0.word.load(Ordering::Acquire))
    }

    fn asked(&self) -> MutexGuard<'_, Asked> {
        (self.0.asked.lock()).unwrap_or_else(PoisonError::into_inner)
    }

    /// Who has asked for pastes to be marked since this was last taken, the
    /// earliest first, and whether they are to be now, as of one moment.
    pub fn take_askings(&self) -> (Vec<Asking>, bool) {
        let mut asked = self.asked();
        let on = self.get().bracketed_paste;
        (std::mem::take(&mut asked.askings), on)
    }

    /// `group` was in front as the output parsed next was read.
    pub fn read_with_in_front(&self, group: Option<u32>) {
        self.asked().front = group;
    }

    /// The output being parsed asks for pastes to be marked, as the modes at
    /// its end may not show. For the engine alone, with its lock held.
    pub fn note_asked(&self) {
        self.0.noted.fetch_add(1, Ordering::Relaxed);
    }

    /// For the engine alone, with its lock held.
    pub fn publish(&self, modes: Modes) {
        let packed = modes.pack();
        let prev = self.0.word.load(Ordering::Relaxed);
        // Fast path: nothing in the packed modes or paste-ask counter changed,
        // so skip the `asked` mutex on ordinary plain-text output chunks.
        if packed == prev && self.0.noted.load(Ordering::Relaxed) == 0 {
            return;
        }
        let mut asked = self.asked();
        let noted = self.0.noted.swap(0, Ordering::Relaxed);
        let turned_on = modes.bracketed_paste && (prev & BRACKETED_PASTE == 0);
        let times = noted.max(u32::from(turned_on));
        if times > 0 {
            let group = asked.front;
            match asked.askings.last_mut() {
                Some(last) if last.group == group => last.times += times,
                _ => {
                    if asked.askings.len() == ASKINGS {
                        asked.askings.remove(0);
                    }
                    asked.askings.push(Asking { group, times });
                }
            }
        }
        self.0.word.store(packed, Ordering::Release);
        drop(asked);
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

    fn publish(shared: &SharedModes, bracketed_paste: bool) {
        shared.publish(Modes {
            bracketed_paste,
            ..Modes::default()
        });
    }

    /// Each time the marks go on counts once, noted within the output or not,
    /// and is told once, by the group in front.
    #[test]
    fn each_asking_for_marks_is_told_once_by_who_was_in_front() {
        let shared = SharedModes::default();
        publish(&shared, false);
        assert_eq!(shared.take_askings(), (vec![], false));
        for (group, noted, on) in [
            (Some(1), 0, true),
            (Some(1), 1, true),
            (Some(1), 2, false),
            (Some(2), 1, true),
            (Some(2), 0, true),
        ] {
            shared.read_with_in_front(group);
            for _ in 0..noted {
                shared.note_asked();
            }
            assert!(!shared.asked().askings.iter().any(|a| a.group > group));
            publish(&shared, on);
        }
        let asking = |group, times| Asking {
            group: Some(group),
            times,
        };
        let told = vec![asking(1, 4), asking(2, 1)];
        assert_eq!(shared.take_askings(), (told, true));
        assert_eq!(shared.take_askings(), (vec![], true));
    }

    /// Askings nobody looks at don't pile up; the latest stay.
    #[test]
    fn the_askings_of_a_pane_never_looked_at_stay_few() {
        let shared = SharedModes::default();
        for group in 1..100 {
            shared.read_with_in_front(Some(group));
            publish(&shared, true);
            publish(&shared, false);
        }
        let (askings, _) = shared.take_askings();
        assert_eq!(askings.len(), ASKINGS);
        assert_eq!(askings.last().unwrap().group, Some(99));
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
