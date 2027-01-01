//! What a key is to a question that replaces files: a yes only from hands that were still.
//!
//! The question comes up when a count ends, under whatever the user types in the list, where
//! `y` is a key too. A `y`, an `Enter` or a key that only moves the cursor may be meant for
//! the list when it comes soon after another key, or soon after the question's first frame.
//! It answers nothing, and the wait begins again. Any other key is a no at once: a no loses
//! nothing, and the user goes elsewhere, where a `y` of theirs mustn't be a yes. [`answers`]
//! is the whole of that rule.
//!
//! Once the hands were still, the user has seen the question, and a no does nothing more. But
//! one that begins something longer goes on with it: a prompt, any chord or a count. So what
//! follows a `:`, a `'` or a `^a` isn't read as keys of the list's, where a `z` empties the
//! inventory.
//!
//! Until then the user is still at what they were typing in the list, and a no does its own
//! work there too. If it is the second key of a chord, whose first was typed in the list or
//! left out here, it does what the chord does. But it never takes something of the user's away
//! ([`Does::ThrowsAway`]): what they had picked was put back, and may not be what they meant.
//! [`OnceStill::goes_on`] is that rule.

use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};

use crate::app::View;
use crate::app::util::is_spyc_meta_when_pane_focused;
use crate::keymap::{Action, BoundAction, Resolver, ResolverOutcome, UserKeymap};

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

/// What a key does where the question came up, as far as a no goes on with it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Does {
    /// It opens a prompt of the list's, begins a chord or a count, or detaches.
    BeginsMore,
    /// The same for what may take the picks put back, or an entry: `M`'s prompt, the first `d`
    /// of a `dd`, and the graveyard's own chords. Only once the question was read.
    OnceRead,
    /// It removes, purges, empties or moves, or may.
    ThrowsAway,
    Else,
}

/// What `action` does.
const fn does_action(action: &Action) -> Does {
    match action {
        Action::CommandPrompt
        | Action::SearchPrompt
        | Action::LimitPrompt
        | Action::ShellCapturedPrompt
        | Action::ShellForegroundPrompt
        | Action::CopyPrompt
        | Action::JumpPrompt
        | Action::FindFile
        | Action::PickPatternPrompt
        | Action::MakeDirPrompt
        | Action::NewFilePrompt
        | Action::Detach => Does::BeginsMore,
        Action::MovePrompt => Does::OnceRead,
        action if action.throws_away() => Does::ThrowsAway,
        _ => Does::Else,
    }
}

/// What `key` does in `view` after `chord`. As in `App::view_key`, the inventory and the
/// graveyard take their own keys first, but no key of a chord.
fn does(key: &KeyEvent, view: View, chord: &Resolver, keymap: &UserKeymap) -> Does {
    let is_the_views = !is_spyc_meta_when_pane_focused(*key, chord.is_pending(), true);
    let is_bare = !(key.modifiers).intersects(KeyModifiers::CONTROL | KeyModifiers::ALT);
    match (view, key.code) {
        (View::Graveyard, KeyCode::Char('?') | KeyCode::F(1)) if is_the_views => {
            return Does::Else;
        }
        // The first of its `dd` and `gg`.
        (View::Graveyard, KeyCode::Char('d' | 'g')) if is_the_views && is_bare => {
            return Does::OnceRead;
        }
        // Any other that can be a no restores, purges or does nothing.
        (View::Graveyard, _) if is_the_views => return Does::ThrowsAway,
        (View::Inventory, KeyCode::Char('x' | 'd' | 'p')) if is_the_views && is_bare => {
            return Does::ThrowsAway;
        }
        // They tag.
        (View::Inventory, KeyCode::Char(' ' | 't')) if is_the_views && is_bare => {
            return Does::Else;
        }
        _ => {}
    }
    let mut chord = chord.clone();
    match chord.feed(*key, keymap) {
        // It opens only over the list.
        ResolverOutcome::Action(Action::PickPatternPrompt)
        | ResolverOutcome::User(BoundAction::Plain(Action::PickPatternPrompt))
            if view != View::Dir =>
        {
            Does::Else
        }
        ResolverOutcome::Action(action) | ResolverOutcome::User(BoundAction::Plain(action)) => {
            does_action(&action)
        }
        ResolverOutcome::User(bound) if bound.may_throw_away() => Does::ThrowsAway,
        // The `d` of a `dd` with no count, which goes by the picks.
        ResolverOutcome::Pending if chord.removal_begun() == Some(None) => Does::OnceRead,
        ResolverOutcome::Pending => Does::BeginsMore,
        _ => Does::Else,
    }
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
    pub fn were_still(&self, handled: u64, before: Option<TypedKey>) -> bool {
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
    }

    /// `key`, taken for a no in `view`, does its own work now: with which chord half typed
    /// before it. `None` when it is only an answer.
    pub fn goes_on(
        &self,
        key: &KeyEvent,
        handled: u64,
        before: Option<TypedKey>,
        view: View,
        keymap: &UserKeymap,
    ) -> Option<Resolver> {
        if self.were_still(handled, before) {
            // A chord half typed before the question was read has ended.
            let anew = Resolver::new();
            let does = does(key, view, &anew, keymap);
            let begins = matches!(does, Does::BeginsMore | Does::OnceRead);
            return (begins && !only_answers(key)).then_some(anew);
        }
        let mut chord = self.chord.clone();
        let of_chord = is_of_chord(key, &chord, keymap);
        if !of_chord && opens_a_prompt(key) {
            chord.cancel();
        }
        let is_more = of_chord || !only_answers(key);
        let does = does(key, view, &chord, keymap);
        let is_kept = matches!(does, Does::ThrowsAway | Does::OnceRead);
        (is_more && !is_kept).then_some(chord)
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
    /// still, when it has ended. `None` where the key does nothing more.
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
            // `^a n` is the next tab, and once the question is read both are only a no.
            (Some(ctrl('a')), None, c('j'), Some(Some("^a-")), None),
            (Some(ctrl('a')), None, c('n'), Some(Some("^a-")), None),
            (Some(ctrl('a')), None, c(':'), Some(None), Some(None)),
            // `dp` does nothing, and `p` alone puts files down.
            (Some(c('d')), None, c('p'), Some(Some("d-")), None),
            (None, Some(c('y')), c('p'), Some(Some("y-")), None),
            (None, Some(c('y')), c(':'), Some(None), Some(None)),
            (None, Some(c('g')), c('d'), Some(Some("g-")), Some(None)),
            // The key left out ended the chord.
            (Some(c('g')), Some(c('g')), c('t'), Some(None), None),
            // `dd` removes the picks, and `3dd` goes by the cursor. `^a x` closes a tab, and
            // `z` empties the inventory.
            (Some(c('d')), None, c('d'), None, Some(None)),
            (None, None, c('d'), None, Some(None)),
            (Some(c('3')), None, c('d'), Some(Some("3")), Some(None)),
            (None, None, c('!'), Some(None), Some(None)),
            (None, None, c('M'), None, Some(None)),
            (Some(ctrl('a')), None, c('x'), None, None),
            (None, None, c('z'), None, None),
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
                let goes_on = question.goes_on(&key, 2, None, View::Dir, &keymap);
                let shown = goes_on.map(|chord| chord.pending_display());
                let expected = expected.map(|chord: Option<&str>| chord.map(str::to_owned));
                assert_eq!(shown, expected, "{how}");
            }
        }
    }

    /// The keys that do `what` in `view` after `ahead`, of every key a terminal sends, bare
    /// and with `Ctrl`, but those that are only answers.
    fn that(what: Does, view: View, ahead: Option<KeyEvent>) -> String {
        let keymap = UserKeymap::default();
        let mut chord = Resolver::new();
        if let Some(ahead) = ahead {
            chord.feed(ahead, &keymap);
        }
        let named = [
            KeyCode::Tab,
            KeyCode::BackTab,
            KeyCode::Backspace,
            KeyCode::Delete,
            KeyCode::Insert,
            KeyCode::Home,
            KeyCode::End,
        ];
        let bare = (' '..='~').map(KeyCode::Char).chain(named);
        let bare = bare.chain((1..=12).map(KeyCode::F)).map(plain);
        let every = bare.chain(('a'..='z').chain(['\\']).map(ctrl));
        let keys = every.filter(|key| !only_answers(key));
        keys.filter(|key| does(key, view, &chord, &keymap) == what)
            .map(|key| match (key.code, key.modifiers.is_empty()) {
                (KeyCode::Char(c), true) => c.to_string(),
                (KeyCode::Char(c), false) => format!("^{c}"),
                (code, _) => format!("{code:?}"),
            })
            .collect::<Vec<_>>()
            .join(" ")
    }

    /// Over the whole default keymap: what a no never does, and what it goes on with though
    /// the question was read.
    #[test]
    fn what_each_key_of_a_view_does_to_a_no() {
        let (list, inventory, graveyard) = (View::Dir, View::Inventory, View::Graveyard);
        for (what, view, expected) in [
            (Does::ThrowsAway, list, "R Y p z"),
            (Does::ThrowsAway, inventory, "R Y d p x z"),
            (Does::OnceRead, list, "M d"),
            (Does::OnceRead, inventory, "M"),
            (Does::OnceRead, graveyard, "d g"),
            // The first is `Space`.
            (
                Does::BeginsMore,
                list,
                "  ! ' + / 1 2 3 4 5 6 7 8 9 : ; = F H J O T W Z [ ] c g m y ^a ^d ^s ^w",
            ),
            (
                Does::BeginsMore,
                inventory,
                "! ' + / 1 2 3 4 5 6 7 8 9 : ; = F H J O W Z [ ] c g m y ^a ^d ^s ^w",
            ),
            (Does::BeginsMore, graveyard, "^a ^w"),
            // All else there throws away, or does nothing.
            (Does::Else, graveyard, "? F(1) F(10) ^\\"),
        ] {
            assert_eq!(that(what, view, None), expected, "{what:?}, {view:?}");
        }
        let c = |c| plain(KeyCode::Char(c));
        for view in [list, inventory, graveyard] {
            for (ahead, expected) in [
                (ctrl('a'), "K R X x Backspace Delete ^x"),
                (c(' '), "x ^x"),
                (c('d'), "d"),
                (c('W'), "D d"),
                (c('H'), "X x"),
                (ctrl('s'), "X x ^x"),
                (c('m'), "a b c d e f g h i j k l m o p q r s t u v w x y z"),
                (c('g'), ""),
                (c('y'), ""),
            ] {
                let shown = that(Does::ThrowsAway, view, Some(ahead));
                assert_eq!(shown, expected, "{view:?} after {ahead:?}");
            }
        }
    }
}
