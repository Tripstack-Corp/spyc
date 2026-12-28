//! When a question that replaces files takes a key: a yes only from hands that were still.
//!
//! The question comes up when a count ends, under whatever the user types in the list, where
//! `y` is a key too. A key that comes soon after another, or soon after the question's first
//! frame, may be meant for the list. It answers nothing, and the wait begins again.
//! [`answers`] is the whole of the rule.

use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};

/// How long no key may have come before one is an answer. Someone who types on sends the next
/// key sooner, and it is about what it takes to see the question and read it.
const HANDS_STILL: Duration = Duration::from_millis(500);

/// The same after a `y`, which may be held down. Its first repeat comes last, after 660 ms at
/// most by the defaults of macOS and Linux.
const NO_FIRST_REPEAT: Duration = Duration::from_millis(700);

/// A key that was typed, and when the loop took it.
#[derive(Clone, Copy, Debug)]
pub struct TypedKey {
    pub code: KeyCode,
    pub at: Instant,
}

/// The last key typed and the one before it.
#[derive(Clone, Copy, Debug, Default)]
pub struct LastKeys {
    pub last: Option<TypedKey>,
    pub before: Option<TypedKey>,
}

impl LastKeys {
    pub const fn note(&mut self, code: KeyCode, at: Instant) {
        self.before = self.last;
        self.last = Some(TypedKey { code, at });
    }
}

pub const fn is_yes(code: KeyCode) -> bool {
    matches!(code, KeyCode::Char('y' | 'Y'))
}

/// `Esc`, `n` and `^c`.
fn is_no(key: &KeyEvent) -> bool {
    match key.code {
        KeyCode::Esc => true,
        KeyCode::Char('n' | 'N') => key.modifiers.difference(KeyModifiers::SHIFT).is_empty(),
        KeyCode::Char('c') => key.modifiers == KeyModifiers::CONTROL,
        _ => false,
    }
}

/// From when on a key answers a question first shown at `first_frame`, with `last` the last
/// key typed. `None` before that frame.
fn answered_from(first_frame: Option<Instant>, last: Option<TypedKey>) -> Option<Instant> {
    let shown = first_frame? + HANDS_STILL;
    let still = last.map(|last| {
        let wait = if is_yes(last.code) {
            NO_FIRST_REPEAT
        } else {
            HANDS_STILL
        };
        last.at + wait
    });
    Some(still.map_or(shown, |still| still.max(shown)))
}

/// Whether `key` answers the question. It is known to have been typed after `typed_after`,
/// and `before` is the key before it. A no loses nothing, so it always does.
fn answers(
    key: &KeyEvent,
    typed_after: Option<Instant>,
    first_frame: Option<Instant>,
    before: Option<TypedKey>,
) -> bool {
    let still = || {
        let from = answered_from(first_frame, before)?;
        Some(typed_after? >= from)
    };
    is_no(key) || (key.kind != KeyEventKind::Repeat && still() == Some(true))
}

/// What a question that replaces files knows of the wait.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OnceStill {
    first_frame: Option<Instant>,
    /// When the loop saw that the wait was over, and how many inputs the reader had sent by
    /// then. One sent later was typed later, however late the loop comes to it.
    over: Option<(Instant, u64)>,
}

impl OnceStill {
    pub const UNDRAWN: Self = Self {
        first_frame: None,
        over: None,
    };

    pub fn note_drawn(&mut self, now: Instant) {
        self.first_frame.get_or_insert(now);
    }

    /// It is `now`, the reader has sent `inputs_read`, and `last` was the last key typed.
    /// Until when the question still waits.
    pub fn wait_ends(
        &mut self,
        now: Instant,
        inputs_read: u64,
        last: Option<TypedKey>,
    ) -> Option<Instant> {
        let from = answered_from(self.first_frame, last)?;
        if self.over.is_some_and(|(seen, _)| seen >= from) {
            return None;
        }
        if now < from {
            return Some(from);
        }
        self.over = Some((now, inputs_read));
        None
    }

    /// Whether `key`, the loop's `handled`th input, answers. `before` is the key before it.
    pub fn takes(self, key: &KeyEvent, handled: u64, before: Option<TypedKey>) -> bool {
        let over = self.over.filter(|(_, sent)| handled > *sent);
        answers(key, over.map(|(seen, _)| seen), self.first_frame, before)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const Y: KeyCode = KeyCode::Char('y');
    const J: KeyCode = KeyCode::Char('j');

    /// A time to count from: which it is changes nothing.
    fn some_time() -> Instant {
        crate::app::RunCtx::for_test().last_refresh
    }

    fn plain(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    /// Each row: the first frame and the key before, in ms, when the key was typed, and
    /// whether a `y`, and as much any key but a no, answers.
    #[test]
    fn a_yes_takes_half_a_second_without_a_key() {
        let start = some_time();
        let at = |ms| start + Duration::from_millis(ms);
        for (first_frame, before, typed, expected) in [
            // Not drawn, however still the hands were.
            (None, None, 9000, false),
            (None, Some((J, 0)), 9000, false),
            // The first frame, with no key since.
            (Some(1000), None, 1000, false),
            (Some(1000), None, 1499, false),
            (Some(1000), None, 1500, true),
            (Some(1000), Some((J, 900)), 1030, false),
            (Some(1000), Some((J, 900)), 1499, false),
            (Some(1000), Some((J, 900)), 1500, true),
            // The last key came after it.
            (Some(1000), Some((J, 1400)), 1530, false),
            (Some(1000), Some((J, 1400)), 1899, false),
            (Some(1000), Some((J, 1400)), 1900, true),
            (Some(1000), Some((KeyCode::Enter, 990)), 1500, true),
            // A `y` may still be held.
            (Some(1000), Some((Y, 990)), 1650, false),
            (Some(1000), Some((Y, 990)), 1690, true),
            (Some(1000), Some((Y, 1400)), 2060, false),
            (Some(1000), Some((Y, 1400)), 2100, true),
            (Some(1000), Some((Y, 100)), 1500, true),
        ] {
            let before = before.map(|(code, ms)| TypedKey { code, at: at(ms) });
            let first_frame = first_frame.map(at);
            for code in [Y, KeyCode::Char('Y'), J, KeyCode::Enter] {
                let taken = answers(&plain(code), Some(at(typed)), first_frame, before);
                assert_eq!(taken, expected, "{code:?} at {typed}, {before:?}");
                let unknown = answers(&plain(code), None, first_frame, before);
                assert!(!unknown, "{code:?}: it may have been typed at any time");
            }
        }
    }

    #[test]
    fn a_no_answers_at_any_time() {
        let now = some_time();
        let before = Some(TypedKey { code: Y, at: now });
        let ctrl = |c| KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL);
        for first_frame in [None, Some(now)] {
            for key in [plain(KeyCode::Esc), plain(KeyCode::Char('n')), ctrl('c')] {
                assert!(answers(&key, None, first_frame, before), "{key:?}");
            }
            for key in [plain(KeyCode::Char('c')), ctrl('n'), ctrl('y'), ctrl('d')] {
                assert!(!answers(&key, Some(now), first_frame, before), "{key:?}");
            }
        }
    }

    /// The terminal says that it is a repeat, however slow the first is set to come.
    #[test]
    fn a_repeat_is_no_yes() {
        let start = some_time();
        let late = Some(start + Duration::from_secs(9));
        let kind = KeyEventKind::Repeat;
        let repeat = |code| KeyEvent::new_with_kind(code, KeyModifiers::NONE, kind);
        assert!(!answers(&repeat(Y), late, Some(start), None));
        assert!(answers(&plain(Y), late, Some(start), None));
        assert!(answers(&repeat(KeyCode::Esc), None, None, None));
    }

    /// What was sent before the loop saw the wait end is left out, however late it comes to
    /// it, and the loop has one time to wake at, then none.
    #[test]
    fn the_wait_ends_once_and_a_key_begins_it_again() {
        let start = some_time();
        let at = |ms| start + Duration::from_millis(ms);
        let mut question = OnceStill::UNDRAWN;
        assert_eq!(question.wait_ends(at(0), 1, None), None, "a frame wakes it");
        question.note_drawn(at(0));
        question.note_drawn(at(400));
        assert_eq!(question.wait_ends(at(10), 1, None), Some(at(500)));
        // The loop was busy: the reader's third input came at some time before this.
        assert_eq!(question.wait_ends(at(2000), 3, None), None);
        assert_eq!(question.wait_ends(at(2010), 3, None), None);
        assert!(!question.takes(&plain(Y), 3, None));
        assert!(question.takes(&plain(Y), 4, None));

        let last = Some(TypedKey {
            code: J,
            at: at(2020),
        });
        assert!(!question.takes(&plain(Y), 4, last), "the wait began again");
        assert_eq!(question.wait_ends(at(2030), 3, last), Some(at(2520)));
        assert_eq!(question.wait_ends(at(2520), 3, last), None);
        assert!(question.takes(&plain(Y), 4, last));
    }
}
