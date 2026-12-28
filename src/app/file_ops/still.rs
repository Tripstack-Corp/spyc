//! What a key is to a question that replaces files: a yes only from hands that were still.
//!
//! The question comes up when a count ends, under whatever the user types in the list, where
//! `y` is a key too. A `y`, an `Enter` or a key that only moves the cursor may be meant for
//! the list when it comes soon after another key, or soon after the question's first frame.
//! It answers nothing, and the wait begins again. Any other key is a no at once: a no loses
//! nothing, and the user goes elsewhere, where a `y` of theirs mustn't be a yes. [`answers`]
//! is the whole of that rule.
//!
//! A no that isn't only an answer then does its own work, so that what follows a `:` or a
//! `^a` isn't read as keys of the list's. If it is the second key of a chord, whose first was
//! typed in the list or left out here, it does what the chord does ([`OnceStill::goes_on`]).

use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};

use crate::keymap::{Action, Resolver, ResolverOutcome, UserKeymap};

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

/// Whether `key` has no modifier but `Shift`, which a capital may come with.
const fn is_bare(key: &KeyEvent) -> bool {
    key.modifiers.difference(KeyModifiers::SHIFT).is_empty()
}

pub const fn is_yes(key: &KeyEvent) -> bool {
    matches!(key.code, KeyCode::Char('y' | 'Y')) && is_bare(key)
}

/// `Esc`, `n`, `^c` and `Enter`, the `N` of `[y/N]`: they do nothing but answer.
fn only_answers(key: &KeyEvent) -> bool {
    match key.code {
        KeyCode::Esc | KeyCode::Enter => true,
        KeyCode::Char('n' | 'N') => is_bare(key),
        KeyCode::Char('c') => key.modifiers == KeyModifiers::CONTROL,
        _ => false,
    }
}

/// Whether `key` only moves the list's cursor. `g` is the first of `gg`.
fn moves_the_cursor(key: &KeyEvent) -> bool {
    match key.code {
        KeyCode::Char('h' | 'j' | 'k' | 'l' | 'g')
        | KeyCode::Left
        | KeyCode::Down
        | KeyCode::Up
        | KeyCode::Right
        | KeyCode::PageUp
        | KeyCode::PageDown => key.modifiers.is_empty(),
        KeyCode::Char('G') => is_bare(key),
        KeyCode::Char('f' | 'b' | 'u') => key.modifiers == KeyModifiers::CONTROL,
        _ => false,
    }
}

/// Whether what is typed after `key` is typed at a prompt.
const fn opens_a_prompt(key: &KeyEvent) -> bool {
    matches!(key.code, KeyCode::Char(':' | '/' | '=')) && is_bare(key)
}

/// Whether `key` ends or goes on with `chord`, and not as the second `g` of `gg`.
fn is_of_chord(key: &KeyEvent, chord: &Resolver, keymap: &UserKeymap) -> bool {
    chord.is_pending()
        && !matches!(
            chord.clone().feed(*key, keymap),
            ResolverOutcome::Ignored | ResolverOutcome::Action(Action::GotoFirst)
        )
}

/// From when on a key answers a question first shown at `first_frame`, with `last` the last
/// key typed. `None` before that frame.
fn answered_from(first_frame: Option<Instant>, last: Option<TypedKey>) -> Option<Instant> {
    let shown = first_frame? + HANDS_STILL;
    let still = last.map(|last| {
        let wait = if matches!(last.code, KeyCode::Char('y' | 'Y')) {
            NO_FIRST_REPEAT
        } else {
            HANDS_STILL
        };
        last.at + wait
    });
    Some(still.map_or(shown, |still| still.max(shown)))
}

/// Whether `key` answers the question. `still` says that the hands were still before it, and
/// `of_chord` that it is the second key of a chord ([`is_of_chord`]).
fn answers(key: &KeyEvent, still: bool, of_chord: bool) -> bool {
    let is_moving = moves_the_cursor(key) && !of_chord;
    let may_be_the_lists = is_yes(key) || key.code == KeyCode::Enter || is_moving;
    !may_be_the_lists || (still && key.kind != KeyEventKind::Repeat)
}

/// What a question that replaces files knows of the wait, and of what was typed before it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OnceStill {
    first_frame: Option<Instant>,
    /// When the loop saw that the wait was over, and how many inputs the reader had sent by
    /// then. One sent later was typed later, however late the loop comes to it.
    over: Option<(Instant, u64)>,
    /// The chord half typed, in the list before the question came or in keys it left out.
    chord: Resolver,
    /// The question left a key out, so `chord` is of such keys.
    left_out: bool,
}

impl OnceStill {
    /// For a question no frame has shown, that `chord` was dropped for.
    pub fn undrawn(chord: Resolver) -> Self {
        Self {
            chord,
            ..Self::default()
        }
    }

    /// The question is to be drawn anew before it takes a yes.
    pub const fn hold_until_drawn(&mut self) {
        self.first_frame = None;
        self.over = None;
    }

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

    /// Whether the hands were still before the loop's `handled`th input. `before` is the key
    /// typed before it.
    fn were_still(&self, handled: u64, before: Option<TypedKey>) -> bool {
        let over = self.over.filter(|(_, sent)| handled > *sent);
        let from = answered_from(self.first_frame, before);
        over.zip(from).is_some_and(|((seen, _), from)| seen >= from)
    }

    /// Whether `key`, the loop's `handled`th input, answers. `before` is the key before it.
    pub fn takes(
        &self,
        key: &KeyEvent,
        handled: u64,
        before: Option<TypedKey>,
        keymap: &UserKeymap,
    ) -> bool {
        let of_chord = is_of_chord(key, &self.chord, keymap);
        answers(key, self.were_still(handled, before), of_chord)
    }

    /// `key` is left out. It may still be the first of a chord.
    pub fn leave_out(&mut self, key: &KeyEvent, keymap: &UserKeymap) {
        self.chord.feed(*key, keymap);
        self.left_out = true;
    }

    /// `key`, taken for a no, does its own work now: with which chord half typed before it.
    /// `None` when it is only an answer.
    ///
    /// Once the hands were still, a key that was left out begins no chord: a `y` among them
    /// may have been meant for a yes. Nor does a key that no chord goes on with end one.
    pub fn goes_on(
        &self,
        key: &KeyEvent,
        handled: u64,
        before: Option<TypedKey>,
        keymap: &UserKeymap,
    ) -> Option<Resolver> {
        let still = self.were_still(handled, before);
        let mut chord = self.chord.clone();
        if still && self.left_out {
            chord.cancel();
        }
        let of_chord = is_of_chord(key, &chord, keymap);
        if only_answers(key) {
            return (of_chord && !still).then_some(chord);
        }
        if !of_chord && (still || opens_a_prompt(key)) {
            chord.cancel();
        }
        Some(chord)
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

    fn ctrl(c: char) -> KeyEvent {
        KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL)
    }

    /// Each row: the first frame and the key before, in ms, when the loop saw the wait end,
    /// and whether a `y`, and as much a key that moves or `Enter`, answers after that.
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
            let question = OnceStill {
                first_frame: first_frame.map(at),
                over: Some((at(typed), 3)),
                ..OnceStill::default()
            };
            let takes = |code, handled| {
                question.takes(&plain(code), handled, before, &UserKeymap::default())
            };
            for code in [Y, KeyCode::Char('Y'), J, KeyCode::Enter] {
                assert_eq!(takes(code, 4), expected, "{code:?} at {typed}, {before:?}");
                assert!(!takes(code, 3), "{code:?}: it may have been typed before");
            }
        }
    }

    /// Any key but `y`, `Enter` and those that move, before a frame shows the question too.
    #[test]
    fn every_other_key_is_a_no_at_any_time() {
        let named = [KeyCode::Esc, KeyCode::Tab, KeyCode::Home, KeyCode::F(1)];
        let letters = "ncdq:/=t3 HJ!".chars().map(KeyCode::Char);
        let with_ctrl = "acdwnyj".chars().map(ctrl);
        for key in letters.chain(named).map(plain).chain(with_ctrl) {
            assert!(answers(&key, false, false), "{key:?}");
        }
    }

    /// The terminal says that it is a repeat, however slow the first is set to come.
    #[test]
    fn a_repeat_is_no_yes() {
        let none = KeyModifiers::NONE;
        let repeat = |code| KeyEvent::new_with_kind(code, none, KeyEventKind::Repeat);
        assert!(!answers(&repeat(Y), true, false));
        assert!(answers(&plain(Y), true, false));
        assert!(answers(&repeat(KeyCode::Esc), false, false));
    }

    /// What was sent before the loop saw the wait end is left out, however late it comes to
    /// it, and the loop has one time to wake at, then none.
    #[test]
    fn the_wait_ends_once_and_a_key_begins_it_again() {
        let start = some_time();
        let at = |ms| start + Duration::from_millis(ms);
        let mut question = OnceStill::default();
        let takes = |question: &OnceStill, handled, last| {
            question.takes(&plain(Y), handled, last, &UserKeymap::default())
        };
        assert_eq!(question.wait_ends(at(0), 1, None), None, "a frame wakes it");
        question.note_drawn(at(0));
        question.note_drawn(at(400));
        assert_eq!(question.wait_ends(at(10), 1, None), Some(at(500)));
        // The loop was busy: the reader's third input came at some time before this.
        assert_eq!(question.wait_ends(at(2000), 3, None), None);
        assert_eq!(question.wait_ends(at(2010), 3, None), None);
        assert!(!takes(&question, 3, None));
        assert!(takes(&question, 4, None));

        let last = Some(TypedKey {
            code: J,
            at: at(2020),
        });
        assert!(!takes(&question, 4, last), "the wait began again");
        assert_eq!(question.wait_ends(at(2030), 3, last), Some(at(2520)));
        assert_eq!(question.wait_ends(at(2520), 3, last), None);
        assert!(takes(&question, 4, last));
    }

    /// Each row: the key typed in the list before the question, the one it left out, the key
    /// that is a no, and the chord that one goes on with, at once and once the hands were
    /// still. `None` where it does nothing more.
    #[test]
    fn a_no_goes_on_with_the_chord_before_it() {
        let keymap = UserKeymap::default();
        let c = |c| plain(KeyCode::Char(c));
        let start = some_time();
        for (ahead, left_out, key, at_once, later) in [
            (None, None, c(':'), Some(None), Some(None)),
            (None, None, ctrl('a'), Some(None), Some(None)),
            (None, None, c('n'), None, None),
            (None, None, plain(KeyCode::Esc), None, None),
            (
                Some(ctrl('a')),
                None,
                c('j'),
                Some(Some("^a-")),
                Some(Some("^a-")),
            ),
            // `^a n` is the next tab, and an `n` once the question is read a no.
            (Some(ctrl('a')), None, c('n'), Some(Some("^a-")), None),
            (Some(ctrl('a')), None, c(':'), Some(None), Some(None)),
            // `dp` does nothing, and `p` alone puts files down.
            (Some(c('d')), None, c('p'), Some(Some("d-")), Some(None)),
            (None, Some(c('y')), c('p'), Some(Some("y-")), Some(None)),
            (None, Some(c('y')), c(':'), Some(None), Some(None)),
            (None, Some(c('g')), c('d'), Some(Some("g-")), Some(None)),
            // The key left out ended the chord.
            (Some(c('g')), Some(c('g')), c('d'), Some(None), Some(None)),
        ] {
            for (is_still, expected) in [(false, at_once), (true, later)] {
                let mut chord = Resolver::new();
                if let Some(ahead) = ahead {
                    chord.feed(ahead, &keymap);
                }
                let mut question = OnceStill::undrawn(chord);
                if let Some(key) = left_out {
                    assert!(!question.takes(&key, 1, None, &keymap), "premise: {key:?}");
                    question.leave_out(&key, &keymap);
                }
                if is_still {
                    question.first_frame = Some(start);
                    question.over = Some((start + HANDS_STILL, 1));
                }
                let how = format!("{ahead:?}, {left_out:?}, {key:?}, still: {is_still}");
                assert!(question.takes(&key, 2, None, &keymap), "{how}");
                let goes_on = question.goes_on(&key, 2, None, &keymap);
                let shown = goes_on.map(|chord| chord.pending_display());
                let expected = expected.map(|chord: Option<&str>| chord.map(str::to_owned));
                assert_eq!(shown, expected, "{how}");
            }
        }
    }
}
