//! What was typed into a tab before its program ran, once the tab's pane has
//! landed: when it goes.
//!
//! It is held as events, not bytes. How a key is encoded and whether a paste
//! is marked are the program's to say, and it says so only once it runs: bytes
//! made earlier would give an agent the newline of a legacy Shift+Enter, and a
//! shell a paste whose lines it runs. A tab lands before its program has drawn
//! anything, so landing isn't the moment either. A terminal whose program
//! hasn't set it up yet would also change what it is given: an Enter becomes a
//! newline, which an agent doesn't take for one.
//!
//! So what is held waits, each for what it needs and behind what came before
//! it, until the program asks for something of its input ([`asked`]). Lines
//! pasted at a shell or an agent then go by [`super::held_paste`]'s rule, never
//! by this wait's end. Many never ask, `cat` for one, and nothing tells those from a
//! slow one, so the wait has an end, after which what is held goes by what the
//! program has asked for by then, as what is typed at that moment would.

use std::time::Duration;

use super::modes::Modes;
use super::send::Held;

/// How long a program that has asked for nothing is waited for.
const PLAIN: Duration = Duration::from_secs(1);
/// The same for an agent, which always asks, and for input that a program that
/// hasn't asked yet could take for something else or lose ([`Needs`]). A test's is
/// long: no slow machine ends it before the program asks.
const SURE: Duration = Duration::from_secs(if cfg!(test) { 120 } else { 10 });
/// How soon a program's full input queue is tried again, and how seldom at the
/// least ([`try_again_in`]).
const TRY_AGAIN: Duration = Duration::from_millis(20);
const SELDOM: Duration = Duration::from_secs(5);

/// What the program must have asked for before what is held means the same to
/// it as it did to the user.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Needs {
    /// Pastes marked: a shell runs the lines of one that isn't.
    marks: bool,
    /// The kitty keyboard flags: a key is held that the legacy encoding
    /// gives as another.
    kitty: bool,
    /// That other key does nearly the same.
    near: bool,
    /// Its terminal raw: what was typed is longer than a line it takes
    /// ([`super::long_line`]).
    raw: bool,
}

impl Needs {
    pub(super) fn of(held: &Held) -> Self {
        Self {
            marks: matches!(held, Held::Paste(text, _) | Held::Lines(text, _) if text.ends_a_line()),
            kitty: matches!(held, Held::Key(key) if only_kitty_tells(*key)),
            near: matches!(held, Held::Key(key) if near_its_plain_form(*key)),
            raw: false,
        }
    }

    /// These, and the terminal raw if `raw`.
    pub(super) const fn and_raw(self, raw: bool) -> Self {
        Self { raw, ..self }
    }

    /// Whether a program that asks for nothing would do something else with it,
    /// or never get it whole.
    const fn differs(self) -> bool {
        self.marks || self.raw || (self.kitty && !self.near)
    }
}

/// Whether the legacy encoding gives `key` as another key, or without its
/// modifiers.
fn only_kitty_tells(key: crossterm::event::KeyEvent) -> bool {
    use crossterm::event::{KeyCode, KeyModifiers};
    let more = !(key.modifiers - KeyModifiers::ALT).is_empty();
    match key.code {
        KeyCode::Enter | KeyCode::Tab | KeyCode::Backspace | KeyCode::Esc => more,
        KeyCode::Char(_) => {
            key.modifiers.contains(KeyModifiers::CONTROL)
                && key
                    .modifiers
                    .intersects(KeyModifiers::SHIFT | KeyModifiers::SUPER)
        }
        _ => false,
    }
}

/// Whether `key` does nearly what it does without its modifiers: a shell, which
/// may never ask for kitty keys, would hold up what follows it for nothing.
fn near_its_plain_form(key: crossterm::event::KeyEvent) -> bool {
    use crossterm::event::{KeyCode, KeyModifiers};
    match key.modifiers - KeyModifiers::ALT {
        KeyModifiers::SHIFT => {
            matches!(key.code, KeyCode::Enter | KeyCode::Backspace | KeyCode::Esc)
        }
        // It erases, a letter or a word of them.
        KeyModifiers::CONTROL => key.code == KeyCode::Backspace,
        _ => false,
    }
}

/// Whether a program in `modes` has asked for something of its input, and for
/// all that `needs` names.
pub(super) const fn asked(modes: Modes, needs: Needs) -> bool {
    let kitty = modes.kitty_flags != 0;
    let any = kitty || modes.bracketed_paste || modes.application_cursor;
    any && (modes.bracketed_paste || !needs.marks) && (kitty || !needs.kitty)
}

/// The wait of what a landed pane holds from before its program ran.
#[derive(Clone, Copy, Debug)]
pub(super) struct Early {
    /// The program is an agent, which will ask.
    agent: bool,
    /// It was taken back, running: its modes are known.
    pub(super) taken_back: bool,
    /// Its `/resume` is still to be typed, which goes first: after it, what
    /// is held would be part of its line.
    pub(super) resuming: bool,
}

/// What a landed tab's program is, for [`Early`].
#[derive(Clone, Copy, Debug)]
pub struct Landed {
    pub agent: bool,
    pub resuming: bool,
}

impl Early {
    pub(super) const fn new(of: Landed, taken_back: bool) -> Self {
        Self {
            agent: of.agent,
            taken_back,
            resuming: of.resuming,
        }
    }

    /// How long after its tab landed what is held waits at most, whatever the
    /// program has asked for; `None` while a `/resume` goes first, which has
    /// its own times.
    pub(super) const fn at_most(self, needs: Needs) -> Option<Duration> {
        if self.resuming {
            return None;
        }
        Some(if self.taken_back {
            Duration::ZERO
        } else if self.agent || needs.differs() {
            SURE
        } else {
            PLAIN
        })
    }

    /// When to look again whether what is held still waits, its tab having
    /// `landed` that long ago: as its wait ends, and sooner while only a terminal
    /// set raw would end it, as nothing says that to spyc. Then ever less often.
    pub(super) fn looks_again(self, needs: Needs, landed: Duration) -> Option<Duration> {
        let (end, plain) = (self.at_most(needs)?, self.at_most(needs.and_raw(false))?);
        if landed < plain {
            return Some(plain);
        }
        Some(end.min(landed + try_again_in(landed)))
    }

    /// Whether what is held still waits, its tab having `landed` that long ago.
    pub(super) fn waits(self, modes: Modes, needs: Needs, landed: Duration) -> bool {
        self.at_most(needs)
            .is_none_or(|most| landed < most && !asked(modes, needs))
    }
}

/// When to try a program's full input queue again, it having taken nothing for
/// `stuck`: soon at first, then ever less often, as it may never read again.
pub(super) fn try_again_in(stuck: Duration) -> Duration {
    stuck.clamp(TRY_AGAIN, SELDOM)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    fn key(code: KeyCode, mods: KeyModifiers) -> Held {
        Held::Key(KeyEvent::new(code, mods))
    }

    const MARKS: Modes = Modes {
        bracketed_paste: true,
        ..NONE
    };
    const KITTY: Modes = Modes {
        kitty_flags: 1,
        ..NONE
    };
    const NONE: Modes = Modes {
        kitty_flags: 0,
        application_cursor: false,
        bracketed_paste: false,
        alternate_screen: false,
        mouse: (
            super::super::engine::MouseMode::None,
            super::super::engine::MouseEncoding::Default,
        ),
        program_events: false,
    };

    /// Each kind of input waits for the program to ask for what it needs, and
    /// one that needs nothing more for its asking for anything.
    #[test]
    fn what_is_held_waits_for_what_it_needs() {
        let (none, shift) = (KeyModifiers::NONE, KeyModifiers::SHIFT);
        let both = Modes {
            kitty_flags: 1,
            ..MARKS
        };
        for (held, marks, kitty) in [
            (key(KeyCode::Char('a'), none), true, true),
            (key(KeyCode::Up, none), true, true),
            (key(KeyCode::Enter, none), true, true),
            (key(KeyCode::Enter, shift), false, true),
            (key(KeyCode::Char('c'), KeyModifiers::CONTROL), true, true),
            (Held::Paste("one line".into(), None), true, true),
            (Held::Paste("a\nb".into(), None), true, false),
        ] {
            let needs = Needs::of(&held);
            assert!(!asked(NONE, needs), "{needs:?}: nothing asked for yet");
            assert_eq!(asked(MARKS, needs), marks, "{needs:?}, pastes marked");
            assert_eq!(asked(KITTY, needs), kitty, "{needs:?}, kitty flags on");
            assert!(asked(both, needs), "{needs:?}, both");
        }
    }

    /// The wait ends by itself: soon for plain keys, later for an agent and
    /// for a paste of lines, and not while a `/resume` goes first.
    #[test]
    fn the_wait_ends_by_itself_unless_a_resume_goes_first() {
        let early = |agent, resuming, back| Early::new(Landed { agent, resuming }, back);
        let plain = Needs::default();
        let lines = Needs::of(&Held::Paste("a\nb".into(), None));
        let waits = |early: Early, needs, after| early.waits(NONE, needs, after);
        assert!(waits(early(false, false, false), plain, Duration::ZERO));
        assert!(!waits(early(false, false, false), plain, PLAIN));
        assert!(waits(early(false, false, false), lines, PLAIN));
        assert!(!waits(early(false, false, false), lines, SURE));
        assert!(waits(early(true, false, false), plain, PLAIN));
        assert!(!waits(early(true, false, false), plain, SURE));
        assert!(!waits(early(true, false, true), lines, Duration::ZERO));
        assert!(waits(early(true, true, false), plain, SURE));
        assert!(early(true, true, false).waits(MARKS, plain, SURE));
    }

    /// A key whose plain form does nearly the same holds up what follows it no
    /// longer than any key does. One whose plain form is another key does.
    #[test]
    fn a_key_with_a_near_plain_meaning_has_the_short_wait() {
        let (shift, ctrl) = (KeyModifiers::SHIFT, KeyModifiers::CONTROL);
        for (code, mods, most) in [
            (KeyCode::Enter, shift, PLAIN),
            (KeyCode::Backspace, shift, PLAIN),
            (KeyCode::Esc, shift, PLAIN),
            (KeyCode::Backspace, ctrl, PLAIN),
            (KeyCode::Enter, ctrl, SURE),
            (KeyCode::Tab, ctrl, SURE),
            (KeyCode::Char('C'), ctrl | shift, SURE),
        ] {
            let needs = Needs::of(&key(code, mods));
            assert!(!asked(MARKS, needs), "{code:?}: waits for the kitty flags");
            let of = |agent, resuming| Early::new(Landed { agent, resuming }, false);
            assert_eq!(of(false, false).at_most(needs), Some(most), "{code:?}");
            assert_eq!(of(true, false).at_most(needs), Some(SURE), "{code:?}");
        }
    }

    /// A queue that stays full is looked at ever less often.
    #[test]
    fn a_queue_that_stays_full_is_tried_ever_less_often() {
        assert_eq!(try_again_in(Duration::ZERO), TRY_AGAIN);
        let some = Duration::from_millis(300);
        assert_eq!(try_again_in(some), some);
        assert_eq!(try_again_in(Duration::from_secs(3600)), SELDOM);
    }
}
