//! A terminal's reply strings, kept from the keys the input reader passes on
//! (#2208).
//!
//! spyc's startup questions are answered with DCS strings (`ESC P … ESC \`:
//! DECRQSS, XTGETTCAP) and an APC string (`ESC _ G … ESC \`: kitty
//! graphics). One that comes after the startup probe stopped reading (a reply
//! more than 2 s late, or spyc stalled just after asking) reaches crossterm,
//! which reads `ESC P` as Alt+Shift+P and the rest as typed characters: an
//! XTGETTCAP `1+` opened the new-directory prompt, a DECRQSS `1$` a shell.
//! [`ReplyStrings`] sits between crossterm and the loop and drops the whole
//! string instead.
//!
//! crossterm owns the bytes, so this reads its events. A string opens with
//! Alt+`P` or Alt+`_` (`ESC` and the next byte in one read), or `Esc` then
//! `P` or `_` (a read ending between them); its body is plain characters;
//! it ends with Alt+`\` or `Esc` then `\`. Only a string that ends is
//! dropped.
//!
//! How long a key may be held depends on whether a reply is due:
//!
//! - **A string is due**: the probe stopped before its last answer (DA1),
//!   owed strings it asked for ([`post_owed`]). Until the reader has dropped
//!   that many, or ended the wait after [`LATE_WAIT`], a lone `Esc`, a
//!   string's start and body, and an `Esc` read alone then `[` and a CSI
//!   answer's parameters are held for what comes next, however long it
//!   takes: a busy machine's reads can split a reply's parts hundreds of
//!   milliseconds apart (#2310), so no clock can tell its late part from no
//!   reply. What comes next settles it by the reply's grammar: the string's
//!   end (or the CSI answer's `t`, `u` or `c`) drops it whole, and a key that
//!   can't continue it lets it go. A user's `Esc` typed meanwhile waits for
//!   the next key, or for the wait to end.
//! - **Only CSI answers are due** ([`Da1`]): every string has come, or none
//!   was asked for. crossterm keeps a CSI answer read whole to itself, so
//!   nothing says that DA1's has come, and some terminals never give it:
//!   holding each `Esc` until [`LATE_WAIT`] took a user's own for seconds.
//!   So a lone `Esc` goes at once, and when it was an answer's, the rest of
//!   that answer, which comes in one read, is dropped after it. Only where
//!   the probe itself got every string, so DA1's answer is the next thing
//!   the terminal says, is an `Esc` held, for [`DA1_WAIT`]. One that nothing
//!   follows in that time is a user's, and no other is held after it; one
//!   that a key follows sooner goes with that key, and the next is held.
//! - **A string may be due** ([`Owed::doubtful`]): it was asked for through a
//!   tmux, which drops a question without a word when it passes nothing on.
//!   A lone `Esc` goes at once, as for DA1's answer: tmux hands a string's
//!   start on as one key, Alt+`_`. That is held for the `Gi=31` of a kitty
//!   graphics answer, and the answer for the rest of it, each key for
//!   [`TMUX_WAIT`] at most. Any other key lets go of what was typed at once.
//! - **Not due**: nothing is held for a key still to come, so a typed `Esc`,
//!   Alt+Shift+P or Alt+_ goes at once, in its own write, as it would with no
//!   filter. Only a string that has already come with its start (in the same
//!   read, or in reads already waiting) is read on: `ESC P` followed by a
//!   reply's own opening (`1$r`, `0$r`, `1+r`, `0+r`, `>|`), or `ESC _` by
//!   `G`. No hand types those within one read. A reply split across reads
//!   before its opening is whole goes through as keys, as it did before.
//!
//! Whatever is held goes out as the keys it was, in order, as soon as what
//! follows can't be part of a string, or, with no reply due, when nothing
//! follows within [`ESC_WAIT`] of a lone `Esc` or [`STRING_WAIT`] of a
//! string's last character. A string that opened as a reply's does (`ESC P`
//! then `1$r`, `ESC _` then `G`, …) is a terminal's, so it is dropped
//! instead: a reply that never ends types nothing, and the characters typed
//! into its body while it was held go with it.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use crossterm::event::{Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};

/// How long a lone `Esc` or a string's start is held, with no reply due,
/// for what makes it a reply's opening: a read can end between the bytes.
/// neovim's `ttimeoutlen`.
pub const ESC_WAIT: Duration = Duration::from_millis(50);

/// How long a string's body is held for its next character with no reply
/// due, as when the wait for replies ended inside it.
pub const STRING_WAIT: Duration = Duration::from_millis(250);

/// How long replies the probe is owed stay due once the input reader hears of
/// them ([`ReplyStrings::owe_replies`] with none then): it ends the wait for
/// them, never decides what a string was.
pub const LATE_WAIT: Duration = Duration::from_secs(10);

/// How long a lone `Esc` is held for the rest of DA1's answer where that is
/// [`Da1::Next`]: past the ~450 ms a busy Mac put between a reply's parts.
pub const DA1_WAIT: Duration = Duration::from_secs(1);

/// How long an Alt+`_`, or a string's body, is held for what comes next
/// where the string is only [`Owed::doubtful`]: that same pause, since an
/// Alt+`_` may be a user's.
pub const TMUX_WAIT: Duration = DA1_WAIT;

/// The most events one string holds; past it, it isn't a reply.
const MAX_HELD: usize = 4096;

/// What a DCS reply opens with after `ESC P`: DECRQSS (`1$r`, and `0$r` for
/// a request it doesn't know), XTGETTCAP (`1+r`, `0+r`), XTVERSION (`>|`).
const DCS_OPENINGS: [&str; 5] = ["1$r", "0$r", "1+r", "0+r", ">|"];

/// What a kitty graphics reply opens with after `ESC _`.
const APC_OPENINGS: [&str; 1] = ["G"];

/// What kitty's answer to the probe's question opens with after `ESC _`: the
/// probe asks with the id 31 (`image_probe`). Asked for where a string may
/// never come: a hand types `G` after an Alt+`_`, never this (#2555).
const KITTY_ANSWER: &str = "Gi=31";

/// Where DA1's answer stands, the last a terminal gives.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum Da1 {
    /// It came, or the wait for it ended.
    #[default]
    Done,
    /// It may still come, after the strings owed if any are.
    Late,
    /// It may still come, and nothing before it: the probe got every string
    /// it asked for.
    Next,
}

/// The answers a probe asked for and didn't get.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Owed {
    /// The DCS and APC strings.
    pub strings: usize,
    /// The strings may never come: a tmux may have dropped the questions.
    pub doubtful: bool,
    /// DA1's, and with it those of the CSI questions before it.
    pub da1: Da1,
}

impl Owed {
    /// What a probe that stopped before DA1's answer is owed, of the strings
    /// it `asked` for and `got`.
    pub const fn before_da1(asked: usize, got: usize) -> Self {
        let strings = asked.saturating_sub(got);
        let da1 = if asked > 0 && strings == 0 {
            Da1::Next
        } else {
            Da1::Late
        };
        Self {
            strings,
            doubtful: false,
            da1,
        }
    }

    /// A string will come, from a terminal that answers.
    const fn sure(self) -> bool {
        self.strings > 0 && !self.doubtful
    }

    /// A string may come.
    const fn unsure(self) -> bool {
        self.strings > 0 && self.doubtful
    }
}

/// What the latest probe is owed.
static OWED: Mutex<Owed> = Mutex::new(Owed {
    strings: 0,
    doubtful: false,
    da1: Da1::Done,
});

/// How many times [`OWED`] was set: the reader takes each setting once.
static POSTED: AtomicU64 = AtomicU64::new(0);

/// A string came to the input reader since the latest probe stopped.
static CAME_LATE: AtomicBool = AtomicBool::new(false);

/// The input reader dropped a terminal's string, and nothing has followed it:
/// the terminal reads, and answers.
pub fn came_late() {
    CAME_LATE.store(true, Ordering::Release);
}

/// Whether one [`came_late`] since the latest probe.
pub fn has_come_late() -> bool {
    CAME_LATE.load(Ordering::Acquire)
}

/// The probe stopped reading: what it is `owed` may still come to the input
/// reader. The default: nothing is due.
pub fn post_owed(owed: Owed) {
    // The input reader is parked, or not yet started.
    CAME_LATE.store(false, Ordering::Release);
    *OWED.lock().unwrap_or_else(PoisonError::into_inner) = owed;
    POSTED.fetch_add(1, Ordering::AcqRel);
}

/// What the probe posted since `seen` (the reader's count of posts), once.
pub fn newly_owed(seen: &mut u64) -> Option<Owed> {
    let posted = POSTED.load(Ordering::Acquire);
    if posted == *seen {
        return None;
    }
    *seen = posted;
    Some(*OWED.lock().unwrap_or_else(PoisonError::into_inner))
}

/// The input reader's wait for the replies owed: from when it hears of them,
/// for [`LATE_WAIT`].
#[derive(Debug, Default)]
pub struct Wait {
    until: Option<Duration>,
}

impl Wait {
    /// Tell `strings` what is `newly` owed ([`newly_owed`]), or, once the
    /// wait is over, that nothing is. `now` counts from when the reader began.
    pub fn settle(&mut self, strings: &mut ReplyStrings, newly: Option<Owed>, now: Duration) {
        if let Some(owed) = newly {
            strings.owe_replies(owed);
            self.until = Some(now + LATE_WAIT);
        } else if self.until.is_some_and(|t| now >= t) {
            strings.owe_replies(Owed::default());
            self.until = None;
        }
    }

    /// How long the wait has still to go at `now`; `None` with none on.
    pub fn remaining(&self, now: Duration) -> Option<Duration> {
        self.until.map(|t| t.saturating_sub(now))
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum State {
    /// Nothing held.
    #[default]
    Plain,
    /// A lone `Esc`, held.
    Esc,
    /// With no reply due for certain, a string's start (`P` or `_`) and the
    /// characters after it that a reply's opening begins with, held only while
    /// more has come, or for [`TMUX_WAIT`] where a string may be due.
    Opening(char),
    /// In a string's body.
    Body,
    /// In a string's body, after an `Esc`.
    BodyEsc,
    /// While a reply is due, an `Esc` read alone, then `[` and parameters:
    /// a CSI answer (the cell size's, the keyboard flags', DA1's) whose
    /// `ESC [` crossterm got apart, so it reads the rest as typed characters.
    /// The `Esc` is held with the rest, or went before it.
    Csi,
}

/// What an event can be to a string.
enum Class {
    Esc,
    /// `P` or `_` with Alt: `ESC P` or `ESC _` in one read.
    AltIntro(char),
    /// `P` or `_` alone, after a lone `Esc`.
    Intro(char),
    /// `\` with Alt: `ESC \` in one read.
    AltEnd,
    /// `\` alone, after an `Esc` in a body.
    End,
    /// Any other plain character.
    Char(char),
    Other,
}

fn class(ev: &Event) -> Class {
    let Event::Key(KeyEvent {
        code,
        modifiers,
        kind: KeyEventKind::Press,
        ..
    }) = ev
    else {
        return Class::Other;
    };
    let alt = modifiers.contains(KeyModifiers::ALT);
    if !(KeyModifiers::ALT | KeyModifiers::SHIFT).contains(*modifiers) {
        return Class::Other;
    }
    match (code, alt) {
        (KeyCode::Esc, false) => Class::Esc,
        (KeyCode::Char(c @ ('P' | '_')), true) => Class::AltIntro(*c),
        (KeyCode::Char(c @ ('P' | '_')), false) => Class::Intro(*c),
        (KeyCode::Char('\\'), true) => Class::AltEnd,
        (KeyCode::Char('\\'), false) => Class::End,
        (KeyCode::Char(c), false) if !c.is_control() => Class::Char(*c),
        _ => Class::Other,
    }
}

/// Where `after`, the characters after a string's `intro`, stands against
/// the openings of a reply: `Some(true)` once it is one, `Some(false)` while
/// it begins one.
fn opening(intro: char, after: &str) -> Option<bool> {
    let openings: &[&str] = if intro == 'P' {
        &DCS_OPENINGS
    } else {
        &APC_OPENINGS
    };
    one_of(openings, after)
}

/// [`opening`], against `openings`.
fn one_of(openings: &[&str], after: &str) -> Option<bool> {
    if openings.contains(&after) {
        Some(true)
    } else {
        openings
            .iter()
            .any(|o| o.starts_with(after))
            .then_some(false)
    }
}

/// The input reader's filter: each event in, the events to pass on out.
#[derive(Debug, Default)]
pub struct ReplyStrings {
    state: State,
    held: Vec<Event>,
    /// In [`State::Opening`], the characters after the string's start.
    after: String,
    /// The answers still owed: while any are, a reply is due.
    owed: Owed,
    /// The last event passed on was a lone `Esc`.
    esc_went: bool,
    /// A whole string was dropped since [`Self::took_one`] last said so.
    dropped: bool,
}

impl ReplyStrings {
    /// `owed` is owed ([`post_owed`]); the default ends the wait, as [`Wait`]
    /// does after [`LATE_WAIT`].
    pub const fn owe_replies(&mut self, owed: Owed) {
        self.owed = owed;
    }

    /// Whether a whole string was dropped since this last said so, with
    /// nothing held now.
    pub fn took_one(&mut self) -> bool {
        self.state == State::Plain && std::mem::take(&mut self.dropped)
    }

    /// How long to wait for the next event before what is held goes
    /// ([`Self::quiet`]); `None` with nothing held, or while a string is due
    /// for certain: then only what comes next, or the wait for replies ending,
    /// lets it go.
    // SPYC-TRAP(late-reply-held-by-grammar): no clock lets go of what is held
    // while a string is due; a busy Mac reads a reply's parts ~450 ms apart.
    pub const fn hold_for(&self) -> Option<Duration> {
        if self.owed.sure() {
            return None;
        }
        match self.state {
            State::Plain => None,
            State::Esc | State::Csi if matches!(self.owed.da1, Da1::Next) => Some(DA1_WAIT),
            State::Opening('_') | State::Body | State::BodyEsc if self.owed.unsure() => {
                Some(TMUX_WAIT)
            }
            State::Esc | State::Opening(_) => Some(ESC_WAIT),
            State::Body | State::BodyEsc | State::Csi => Some(STRING_WAIT),
        }
    }

    /// Take one event, `more` when another has come already: the events to
    /// pass on now, in the order they came.
    pub fn sift(&mut self, ev: Event, more: bool) -> Vec<Event> {
        let due = self.owed.sure();
        let mut out = Vec::new();
        self.step(ev, more, due, &mut out);
        out
    }

    /// Nothing came within [`Self::hold_for`]: what is held goes out as keys.
    /// A lone `Esc` that was held for DA1's answer was a user's, so the next
    /// isn't held.
    pub fn quiet(&mut self) -> Vec<Event> {
        if self.state == State::Esc && self.owed.da1 == Da1::Next {
            self.owed.da1 = Da1::Late;
        }
        let mut out = Vec::new();
        self.release(&mut out);
        out
    }

    /// Forget what is held, as the reader drops what it read before a
    /// foreground program takes the terminal.
    pub fn forget_held(&mut self) {
        self.held = Vec::new();
        self.state = State::Plain;
        self.esc_went = false;
    }

    /// `due`: a string is, for certain.
    fn step(&mut self, ev: Event, more: bool, due: bool, out: &mut Vec<Event>) {
        let da1 = self.owed.da1;
        // Kitty's is the one string asked for through a tmux.
        let unsure = self.owed.unsure();
        let maybe = |intro| unsure && intro == '_';
        let next = match (self.state, class(&ev)) {
            // SPYC-TRAP(esc-not-held-for-da1): with no string due, no lone
            // Esc waits for DA1's answer unless it is the next to come: one
            // read whole is never seen, so the wait outlasts the answer.
            (State::Plain, Class::Esc) if due || more || da1 == Da1::Next => Some(State::Esc),
            // The rest of an answer whose `Esc` went before it.
            (State::Plain, Class::Char('[')) if self.esc_went && more && da1 != Da1::Done => {
                Some(State::Csi)
            }
            (State::Plain, Class::Intro(intro)) if self.esc_went && more && da1 != Da1::Done => {
                self.after = String::new();
                Some(State::Opening(intro))
            }
            (State::Plain, Class::AltIntro(_)) | (State::Esc, Class::Intro(_)) if due => {
                Some(State::Body)
            }
            (State::Plain, Class::AltIntro(intro)) | (State::Esc, Class::Intro(intro))
                if more || maybe(intro) =>
            {
                self.after = String::new();
                Some(State::Opening(intro))
            }
            (State::Opening(intro), Class::Char(c)) => {
                self.after.push(c);
                let opened = if maybe(intro) {
                    one_of(&[KITTY_ANSWER], &self.after)
                } else {
                    opening(intro, &self.after)
                };
                match opened {
                    Some(true) => Some(State::Body),
                    Some(false) if more || maybe(intro) => Some(State::Opening(intro)),
                    _ => None,
                }
            }
            (State::Body, Class::Esc) => Some(State::BodyEsc),
            (State::Body, Class::Char(_) | Class::Intro(_) | Class::End)
                if self.held.len() < MAX_HELD =>
            {
                Some(State::Body)
            }
            (State::Body, Class::AltEnd) | (State::BodyEsc, Class::End) => {
                // The string's end: it, and all it held, go.
                self.forget_held();
                self.paid_one();
                return;
            }
            (State::Esc, Class::Char('[')) if due || da1 != Da1::Done => Some(State::Csi),
            (State::Csi, Class::Char('0'..='?')) => Some(State::Csi),
            (State::Csi, Class::Char('t')) => {
                // The cell size's end: it goes whole, no string paid.
                self.forget_held();
                return;
            }
            (State::Csi, Class::Char(end @ ('u' | 'c'))) if self.private_csi() => {
                // The keyboard flags' end, or DA1's, the last answer of all.
                self.forget_held();
                if end == 'c' {
                    self.owed = Owed::default();
                }
                return;
            }
            (State::Plain, class) => {
                self.esc_went = matches!(class, Class::Esc);
                out.push(ev);
                return;
            }
            _ => None,
        };
        if let Some(state) = next {
            self.held.push(ev);
            self.state = state;
            self.esc_went = false;
        } else {
            self.release(out);
            self.step(ev, more, due, out);
        }
    }

    /// What is held is `Esc`, unless it went before, then `[`, `?` and what
    /// followed: an answer of the keyboard flags' or DA1's shape.
    fn private_csi(&self) -> bool {
        let mut held = self.held.iter().map(class).peekable();
        held.next_if(|c| matches!(c, Class::Esc));
        matches!(held.nth(1), Some(Class::Char('?')))
    }

    /// A string was dropped: one fewer is owed.
    const fn paid_one(&mut self) {
        self.dropped = true;
        self.owed.strings = self.owed.strings.saturating_sub(1);
    }

    /// Let go of what is held: as the keys it was, or dropped when it is a
    /// string that opened as a reply's, within [`MAX_HELD`].
    fn release(&mut self, out: &mut Vec<Event>) {
        if self.held.len() < MAX_HELD && self.opened_as_reply() {
            self.forget_held();
            return;
        }
        self.esc_went = self.state == State::Esc;
        out.append(&mut self.held);
        self.state = State::Plain;
    }

    /// What is held is a string whose start a reply's opening follows
    /// (`ESC P` then `1$r`, `ESC _` then `G`, …), which no hand types.
    fn opened_as_reply(&self) -> bool {
        if matches!(self.state, State::Opening(_)) {
            return false;
        }
        let mut classes = self.held.iter().map(class);
        let intro = match classes.next() {
            Some(Class::AltIntro(intro) | Class::Intro(intro)) => intro,
            Some(Class::Esc) => match classes.next() {
                Some(Class::Intro(intro)) => intro,
                _ => return false,
            },
            _ => return false,
        };
        let mut after = String::new();
        for c in classes {
            let Class::Char(c) = c else { return false };
            after.push(c);
            match opening(intro, &after) {
                Some(true) => return true,
                Some(false) => {}
                None => return false,
            }
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(code: KeyCode, modifiers: KeyModifiers) -> Event {
        Event::Key(KeyEvent::new(code, modifiers))
    }

    fn esc() -> Event {
        key(KeyCode::Esc, KeyModifiers::NONE)
    }

    /// What crossterm makes of `bytes` read in one go: `ESC x` is Alt+x,
    /// a lone `ESC` is `Esc`, an upper-case letter carries Shift.
    fn read(bytes: &str) -> Vec<Event> {
        let mut out = Vec::new();
        let mut chars = bytes.chars();
        while let Some(c) = chars.next() {
            let (c, alt) = if c != '\x1b' {
                (c, false)
            } else if let Some(n) = chars.next() {
                (n, true)
            } else {
                out.push(esc());
                continue;
            };
            let mut mods = if c.is_uppercase() {
                KeyModifiers::SHIFT
            } else {
                KeyModifiers::NONE
            };
            if alt {
                mods |= KeyModifiers::ALT;
            }
            let code = match c {
                '\r' => KeyCode::Enter,
                c => KeyCode::Char(c),
            };
            out.push(key(code, mods));
        }
        out
    }

    /// That many strings owed, DA1's answer after them.
    const fn strings_due(strings: usize) -> Owed {
        Owed {
            strings,
            doubtful: false,
            da1: Da1::Late,
        }
    }

    /// Kitty's answer asked for through a tmux, none come.
    const IN_TMUX: Owed = Owed {
        doubtful: true,
        ..strings_due(1)
    };

    /// A filter, with a string due when `due`.
    fn filter(due: bool) -> ReplyStrings {
        let mut f = ReplyStrings::default();
        if due {
            f.owe_replies(strings_due(usize::MAX));
        }
        f
    }

    /// One read's events through `f`: within a read, the next event has
    /// always come already.
    fn sift_read(f: &mut ReplyStrings, bytes: &str) -> Vec<Event> {
        let events = read(bytes);
        let n = events.len();
        let mut out = Vec::new();
        for (i, ev) in events.into_iter().enumerate() {
            out.extend(f.sift(ev, i + 1 < n));
        }
        out
    }

    /// Each read's events through one filter, with replies due or not, and
    /// what it passed on, with anything still held let go as a quiet spell
    /// would.
    fn through_with(due: bool, reads: &[&str]) -> Vec<Event> {
        let mut f = filter(due);
        let mut out = Vec::new();
        for r in reads {
            out.extend(sift_read(&mut f, r));
        }
        out.extend(f.quiet());
        out
    }

    /// [`through_with`], replies due.
    fn through(reads: &[&str]) -> Vec<Event> {
        through_with(true, reads)
    }

    const DECRQSS: &str = "\x1bP1$r0;38:2::1:2:3m\x1b\\";
    const XTGETTCAP: &str = "\x1bP1+r524742=382F382F38\x1b\\";
    const KITTY: &str = "\x1b_Gi=31;OK\x1b\\";

    #[test]
    fn a_whole_reply_types_nothing() {
        for due in [true, false] {
            for reply in [
                DECRQSS,
                XTGETTCAP,
                KITTY,
                "\x1bP0$r\x1b\\",
                "\x1bP0+r5463\x1b\\",
                "\x1bP>|xterm(390)\x1b\\",
            ] {
                assert_eq!(
                    through_with(due, &[reply]),
                    Vec::<Event>::new(),
                    "{reply:?} due {due}"
                );
            }
            let all = format!("{KITTY}{XTGETTCAP}{DECRQSS}");
            assert_eq!(through_with(due, &[&all]), Vec::<Event>::new(), "due {due}");
        }
    }

    /// #2212: a whole string says that the terminal answers, once, and only
    /// with nothing held behind it; a key says nothing.
    #[test]
    fn a_whole_string_says_that_the_terminal_answers() {
        let mut f = filter(true);
        sift_read(&mut f, "j");
        assert!(!f.took_one(), "a key");
        sift_read(&mut f, "\x1b_Gi=31;O");
        assert!(!f.took_one(), "half a string");
        sift_read(&mut f, "K\x1b\\\x1b");
        assert!(!f.took_one(), "the next answer has begun");
        sift_read(&mut f, "[6;16;8t");
        assert!(f.took_one());
        assert!(!f.took_one(), "said twice");
    }

    /// However the reply is split across reads, a byte a read included.
    #[test]
    fn a_reply_split_across_reads_types_nothing_while_one_is_due() {
        for reply in [DECRQSS, XTGETTCAP, KITTY] {
            let bytes: Vec<String> = reply.chars().map(String::from).collect();
            let each: Vec<&str> = bytes.iter().map(String::as_str).collect();
            assert_eq!(
                through(&each),
                Vec::<Event>::new(),
                "{reply:?} a byte a read"
            );
            for at in 1..reply.len() {
                let (a, b) = reply.split_at(at);
                assert_eq!(through(&[a, b]), Vec::<Event>::new(), "{a:?} | {b:?}");
            }
        }
    }

    /// With no reply due, a reply split after its opening is dropped: the
    /// opening came whole with its start.
    #[test]
    fn a_reply_split_after_its_opening_types_nothing_when_none_is_due() {
        for (reply, opening) in [(DECRQSS, 5), (XTGETTCAP, 5), (KITTY, 3)] {
            for at in opening..reply.len() {
                let (a, b) = reply.split_at(at);
                assert_eq!(
                    through_with(false, &[a, b]),
                    Vec::<Event>::new(),
                    "{a:?} | {b:?}"
                );
            }
        }
    }

    #[test]
    fn keys_after_a_reply_still_go() {
        for due in [true, false] {
            let typed = through_with(due, &[DECRQSS, "j"]);
            assert_eq!(typed, read("j"), "due {due}");
            let typed = through_with(due, &[&format!("{KITTY}j{DECRQSS}k")]);
            assert_eq!(typed, read("jk"), "due {due}");
        }
    }

    /// While a reply is due, a lone `Esc` waits with no clock on it; once
    /// the wait for replies ends, it goes after [`ESC_WAIT`].
    #[test]
    fn esc_typed_alone_while_a_reply_is_due_goes_once_the_wait_ends() {
        let mut f = filter(true);
        assert_eq!(f.sift(esc(), false), Vec::<Event>::new());
        assert_eq!(f.hold_for(), None);
        f.owe_replies(Owed::default());
        assert_eq!(f.hold_for(), Some(ESC_WAIT));
        assert_eq!(f.quiet(), vec![esc()]);
        assert_eq!(f.hold_for(), None);
    }

    /// While a reply is due, nothing held has a clock on it, so a reply
    /// split however far apart is dropped whole (#2310).
    #[test]
    fn while_a_reply_is_due_nothing_held_has_a_clock_on_it() {
        for reply in [DECRQSS, XTGETTCAP, KITTY] {
            for at in 1..reply.len() {
                let (a, b) = reply.split_at(at);
                let mut f = filter(true);
                assert_eq!(sift_read(&mut f, a), Vec::<Event>::new(), "{a:?}");
                assert_eq!(f.hold_for(), None, "{a:?} | {b:?}");
                assert_eq!(sift_read(&mut f, b), Vec::<Event>::new(), "{b:?}");
            }
        }
    }

    /// A string that opened as a reply's and never ends is dropped, not
    /// typed, once the wait lets go of it, or a key can't continue it.
    #[test]
    fn a_reply_that_never_ends_types_nothing() {
        let enter = key(KeyCode::Enter, KeyModifiers::NONE);
        for start in ["\x1bP1+r5463", "\x1b_Gi=31", "\x1bP>|"] {
            assert_eq!(
                through(&["\x1b", &start[1..]]),
                Vec::<Event>::new(),
                "{start:?}"
            );
            let mut f = filter(true);
            assert_eq!(sift_read(&mut f, start), Vec::<Event>::new(), "{start:?}");
            f.owe_replies(Owed::default());
            assert_eq!(f.hold_for(), Some(STRING_WAIT), "{start:?}");
            assert_eq!(f.quiet(), Vec::<Event>::new(), "{start:?}");
            let mut f = filter(true);
            assert_eq!(sift_read(&mut f, start), Vec::<Event>::new(), "{start:?}");
            assert_eq!(f.sift(enter.clone(), false), vec![enter.clone()]);
        }
        // Short of a reply's opening, what was held goes as typed.
        let mut f = filter(true);
        assert_eq!(sift_read(&mut f, "\x1bP1$"), Vec::<Event>::new());
        let mut want = read("\x1bP1$");
        want.push(enter.clone());
        assert_eq!(f.sift(enter, false), want);
    }

    /// While a reply is due, a CSI answer (the cell size's, the keyboard
    /// flags', DA1's) whose `Esc` came in a read of its own is dropped;
    /// `Esc [` then a key no such answer has goes as typed.
    #[test]
    fn a_csi_answer_split_after_its_esc_types_nothing_while_one_is_due() {
        for reply in ["[6;16;8t", "[?0u", "[?31u", "[?62;22c"] {
            assert_eq!(through(&["\x1b", reply]), Vec::<Event>::new(), "{reply:?}");
        }
        for typed in ["[u", "[c", "[3u"] {
            let mut want = vec![esc()];
            want.extend(read(typed));
            assert_eq!(through(&["\x1b", typed]), want, "{typed:?}");
        }
        let mut want = vec![esc()];
        want.extend(read("[1j"));
        assert_eq!(through(&["\x1b", "[1j"]), want);
        let mut want = vec![esc()];
        want.extend(read("[6t"));
        assert_eq!(through_with(false, &["\x1b", "[6t"]), want);
    }

    #[test]
    fn esc_then_a_key_while_a_reply_is_due_goes_at_once_in_order() {
        let mut f = filter(true);
        let j = key(KeyCode::Char('j'), KeyModifiers::NONE);
        assert_eq!(f.sift(esc(), false), Vec::<Event>::new());
        assert_eq!(f.sift(j.clone(), false), vec![esc(), j]);
        assert_eq!(f.hold_for(), None);
        // Two in a row: the first goes as the second comes.
        assert_eq!(f.sift(esc(), false), Vec::<Event>::new());
        assert_eq!(f.sift(esc(), false), vec![esc()]);
        assert_eq!(f.quiet(), vec![esc()]);
    }

    /// With no reply due (none is owed), a lone `Esc` goes the moment it
    /// comes: held for what may follow, `Esc` and the key typed after it
    /// left spyc in one write, which a program in the pane reads as Alt+key.
    #[test]
    fn with_no_reply_due_esc_goes_at_once() {
        let mut f = ReplyStrings::default();
        let esc = key(KeyCode::Esc, KeyModifiers::NONE);
        assert_eq!(f.sift(esc.clone(), false), vec![esc]);
        assert_eq!(f.hold_for(), None);
        let j = key(KeyCode::Char('j'), KeyModifiers::NONE);
        assert_eq!(f.sift(j.clone(), false), vec![j]);
    }

    /// With no reply due, Alt+Shift+P, Alt+_, and `Esc` then `P` or `_`, each
    /// a read of its own, go the moment they come: held, vi's `Esc P` waited
    /// a quarter of a second.
    #[test]
    fn with_no_reply_due_a_string_start_goes_at_once() {
        let mut f = ReplyStrings::default();
        for typed in [
            "\x1bP", "j", "\x1b_", "j", "\x1b", "P", "j", "\x1b", "_", "j",
        ] {
            for ev in read(typed) {
                assert_eq!(f.sift(ev.clone(), false), vec![ev], "{typed:?}");
            }
            assert_eq!(f.hold_for(), None, "{typed:?}");
        }
    }

    /// With no reply due, a string's start and what came with it go as typed
    /// once they aren't a reply's opening, and at the read's end at the
    /// latest.
    #[test]
    fn with_no_reply_due_a_string_start_and_what_came_with_it_go_as_typed() {
        for typed in [
            "\x1bPab",
            "\x1bP1",
            "\x1bP1$",
            "\x1bP1$x",
            "\x1b_ab",
            "\x1b_H",
            "\x1bPP",
            "\x1bP\x1b\\",
        ] {
            let mut f = filter(false);
            assert_eq!(sift_read(&mut f, typed), read(typed), "{typed:?}");
            assert_eq!(f.hold_for(), None, "{typed:?}");
        }
    }

    #[test]
    fn alt_keys_go_at_once() {
        for due in [true, false] {
            let mut f = filter(due);
            for ev in read("\x1bj\x1b.\x1bb") {
                assert_eq!(f.sift(ev.clone(), false), vec![ev]);
            }
            assert_eq!(f.hold_for(), None);
        }
    }

    /// While a reply is due, Alt+Shift+P or Alt+_ typed by hand is no string
    /// that ends: it, and what followed it, go as typed.
    #[test]
    fn a_typed_string_start_while_a_reply_is_due_goes_as_typed() {
        assert_eq!(through(&["\x1bP"]), read("\x1bP"));
        assert_eq!(through(&["\x1b_", "ab"]), read("\x1b_ab"));
        assert_eq!(through(&["\x1bPab\r"]), read("\x1bPab\r"));
        // An Esc in the body that ends nothing goes too.
        let mut want = read("\x1bPa\x1b");
        want.extend(read("x"));
        assert_eq!(through(&["\x1bPa\x1b", "x"]), want);
        let mut f = filter(true);
        assert_eq!(sift_read(&mut f, "\x1bPab"), Vec::<Event>::new());
        assert_eq!(f.hold_for(), None);
        let enter = key(KeyCode::Enter, KeyModifiers::NONE);
        let mut want = read("\x1bPab");
        want.push(enter.clone());
        assert_eq!(f.sift(enter, false), want);
    }

    #[test]
    fn a_paste_mouse_or_resize_goes_at_once_and_lets_go_of_what_was_held() {
        let paste = Event::Paste("\x1bP1$r".into());
        let mut f = filter(true);
        assert_eq!(f.sift(paste.clone(), false), vec![paste.clone()]);
        assert_eq!(f.sift(esc(), false), Vec::<Event>::new());
        assert_eq!(f.sift(paste.clone(), false), vec![esc(), paste]);
        let resize = Event::Resize(80, 24);
        assert_eq!(sift_read(&mut f, "\x1bP1"), Vec::<Event>::new());
        let mut want = read("\x1bP1");
        want.push(resize.clone());
        assert_eq!(f.sift(resize, false), want);
    }

    #[test]
    fn a_body_past_the_cap_goes_as_typed() {
        for due in [true, false] {
            let long = format!("\x1bP1$r{}", "a".repeat(MAX_HELD + 10));
            assert_eq!(through_with(due, &[&long]), read(&long), "due {due}");
        }
    }

    #[test]
    fn forget_held_forgets_what_is_held() {
        let mut f = filter(true);
        assert_eq!(sift_read(&mut f, "\x1bP1$"), Vec::<Event>::new());
        f.forget_held();
        assert_eq!(f.hold_for(), None);
        assert_eq!(f.quiet(), Vec::<Event>::new());
    }

    /// Strings are due until as many as were owed have come. A lone `Esc` then
    /// goes at once, though nothing says DA1's answer has come.
    #[test]
    fn replies_stop_being_due_once_each_owed_string_came() {
        let mut f = ReplyStrings::default();
        f.owe_replies(strings_due(2));
        assert_eq!(f.sift(esc(), false), Vec::<Event>::new());
        assert_eq!(f.quiet(), vec![esc()]);
        assert_eq!(sift_read(&mut f, KITTY), Vec::<Event>::new());
        assert_eq!(f.sift(esc(), false), Vec::<Event>::new());
        assert_eq!(f.quiet(), vec![esc()]);
        assert_eq!(sift_read(&mut f, DECRQSS), Vec::<Event>::new());
        assert_eq!(f.sift(esc(), false), vec![esc()]);
        assert_eq!(f.hold_for(), None);
    }

    /// DA1's answer is the last a terminal gives: once it is dropped, nothing
    /// is due, though strings it never answered were owed (#1863). The
    /// keyboard's, which comes first, ends nothing.
    #[test]
    fn das_answer_ends_the_wait_and_the_keyboards_doesnt() {
        let mut f = ReplyStrings::default();
        f.owe_replies(strings_due(2));
        assert_eq!(f.sift(esc(), false), Vec::<Event>::new());
        assert_eq!(sift_read(&mut f, "[?0u"), Vec::<Event>::new());
        assert_eq!(f.sift(esc(), false), Vec::<Event>::new(), "still due");
        assert_eq!(sift_read(&mut f, "[?62;22c"), Vec::<Event>::new());
        assert_eq!(f.sift(esc(), false), vec![esc()], "nothing is due");
        assert_eq!(f.owed, Owed::default());
    }

    /// Owed only CSI answers, with no string asked for or each one dropped, a
    /// lone `Esc` goes at once. When it was an answer's, the rest of it, read
    /// in one go, is dropped after it; `[` typed on its own goes too.
    #[test]
    fn with_no_string_due_an_esc_goes_at_once_and_the_rest_of_an_answer_is_dropped() {
        for rest in ["[?62;22c", "[?0u", "[6;16;8t", "_Gi=31;OK\x1b\\"] {
            let mut f = ReplyStrings::default();
            f.owe_replies(Owed::before_da1(0, 0));
            assert_eq!(f.sift(esc(), false), vec![esc()], "{rest:?}");
            assert_eq!(f.hold_for(), None, "{rest:?}");
            assert_eq!(sift_read(&mut f, rest), Vec::<Event>::new(), "{rest:?}");
            assert_eq!(sift_read(&mut f, "j"), read("j"), "{rest:?}");
        }
        let mut f = ReplyStrings::default();
        f.owe_replies(strings_due(1));
        assert_eq!(sift_read(&mut f, KITTY), Vec::<Event>::new());
        assert_eq!(f.sift(esc(), false), vec![esc()], "each string came");
        assert_eq!(sift_read(&mut f, "[?62;22c"), Vec::<Event>::new());
        // No answer: as typed, and so is one with no `Esc` before it.
        f.owe_replies(Owed::before_da1(0, 0));
        assert_eq!(f.sift(esc(), false), vec![esc()]);
        assert_eq!(f.sift(read("[")[0].clone(), false), read("["));
        assert_eq!(sift_read(&mut f, "[?62;22c"), read("[?62;22c"));
        assert_eq!(f.sift(esc(), false), vec![esc()]);
        assert_eq!(sift_read(&mut f, "[1j"), read("[1j"));
    }

    /// DA1's answer the next to come, a lone `Esc` is held for it, and no
    /// longer than [`DA1_WAIT`].
    #[test]
    fn with_das_answer_next_an_esc_is_held_for_a_bounded_time() {
        let mut f = ReplyStrings::default();
        f.owe_replies(Owed::before_da1(4, 4));
        assert_eq!(f.sift(esc(), false), Vec::<Event>::new());
        assert_eq!(f.hold_for(), Some(DA1_WAIT));
        assert!(DA1_WAIT * 5 < LATE_WAIT, "Esc is dead for seconds");
        assert_eq!(f.quiet(), vec![esc()]);
        // It was a user's: the next isn't held. Its rest later still is
        // dropped.
        assert_eq!(f.sift(esc(), false), vec![esc()], "held twice");
        assert_eq!(sift_read(&mut f, "[?0u"), Vec::<Event>::new());
        // The keyboard's answer held whole leaves DA1's the next to come.
        f.owe_replies(Owed::before_da1(4, 4));
        for answer in ["[?0u", "[?62;22c"] {
            assert_eq!(f.sift(esc(), false), Vec::<Event>::new());
            assert_eq!(sift_read(&mut f, answer), Vec::<Event>::new());
        }
        assert_eq!(f.sift(esc(), false), vec![esc()], "nothing is due");
    }

    /// DA1's answer is the next to come only once the probe got every string
    /// it asked for, and asked for some.
    #[test]
    fn das_answer_is_next_only_after_strings_that_came() {
        assert_eq!(Owed::before_da1(4, 4).da1, Da1::Next);
        assert_eq!(Owed::before_da1(1, 2).da1, Da1::Next);
        assert_eq!(Owed::before_da1(0, 0), strings_due(0));
        assert_eq!(Owed::before_da1(4, 1), strings_due(3));
    }

    /// In a tmux, kitty's answer cut anywhere tmux can hand it on is dropped
    /// though its rest comes later than a busy machine's pause (#1863).
    #[test]
    fn a_late_reply_cut_in_a_tmux_types_nothing() {
        for at in 2..KITTY.len() {
            let (a, b) = KITTY.split_at(at);
            let mut f = ReplyStrings::default();
            f.owe_replies(IN_TMUX);
            assert_eq!(sift_read(&mut f, a), Vec::<Event>::new(), "{a:?}");
            assert_eq!(f.hold_for(), Some(TMUX_WAIT), "{a:?} | {b:?}");
            assert_eq!(sift_read(&mut f, b), Vec::<Event>::new(), "{b:?}");
            // It came: an Alt+_ is a user's again.
            assert_eq!(sift_read(&mut f, "\x1b_"), read("\x1b_"), "{a:?}");
        }
        // Its `Esc` alone went; what comes with it after doesn't.
        let mut f = ReplyStrings::default();
        f.owe_replies(IN_TMUX);
        assert_eq!(f.sift(esc(), false), vec![esc()]);
        assert_eq!(sift_read(&mut f, &KITTY[1..]), Vec::<Event>::new());
        assert_eq!(f.owed.strings, 0);
    }

    /// A tmux that dropped the question holds no `Esc`, no Alt+Shift+P and no
    /// key but Alt+_, for [`TMUX_WAIT`] or until the next key.
    #[test]
    fn a_reply_that_may_never_come_holds_only_alt_underscore_and_not_for_long() {
        assert!(TMUX_WAIT * 5 < LATE_WAIT, "Alt+_ is dead for seconds");
        let mut f = ReplyStrings::default();
        f.owe_replies(IN_TMUX);
        for typed in ["\x1b", "\x1bP", "j", "_", "\x1b", "["] {
            assert_eq!(f.sift(read(typed)[0].clone(), false), read(typed));
            assert_eq!(f.hold_for(), None, "{typed:?}");
        }
        for next in ["x", "\x1b", "\x1bP", "\r"] {
            assert_eq!(sift_read(&mut f, "\x1b_"), Vec::<Event>::new());
            assert_eq!(f.hold_for(), Some(TMUX_WAIT));
            let mut want = read("\x1b_");
            want.extend(read(next));
            assert_eq!(sift_read(&mut f, next), want, "{next:?}");
            assert_eq!(f.hold_for(), None, "{next:?}");
        }
        assert_eq!(sift_read(&mut f, "\x1b_"), Vec::<Event>::new());
        assert_eq!(f.quiet(), read("\x1b_"));
    }

    /// #2555: there a `G` typed after Alt+`_` is no answer's start: it goes as
    /// typed, with what follows, once no answer goes on so or nothing comes.
    #[test]
    fn a_g_after_alt_underscore_where_no_reply_may_come_goes_as_typed() {
        for typed in ["G", "Gi", "Gi=3"] {
            let mut f = ReplyStrings::default();
            f.owe_replies(IN_TMUX);
            let all = format!("\x1b_{typed}");
            assert_eq!(sift_read(&mut f, &all), Vec::<Event>::new(), "{typed:?}");
            assert_eq!(f.hold_for(), Some(TMUX_WAIT), "{typed:?}");
            assert_eq!(f.quiet(), read(&all), "{typed:?}");
            assert_eq!(sift_read(&mut f, &all), Vec::<Event>::new(), "{typed:?}");
            let with_x = read(&format!("{all}x"));
            assert_eq!(sift_read(&mut f, "x"), with_x, "{typed:?}");
            assert_eq!(f.hold_for(), None, "{typed:?}");
        }
    }

    /// The reader's wait for what is owed ends [`LATE_WAIT`] after it heard
    /// of it, not sooner, and begins again with the next probe's.
    #[test]
    fn the_wait_for_replies_ends() {
        let (mut wait, mut f) = (Wait::default(), ReplyStrings::default());
        let mut heard = Duration::ZERO;
        for _ in 0..2 {
            wait.settle(&mut f, Some(strings_due(1)), heard);
            assert_eq!(f.sift(esc(), false), Vec::<Event>::new());
            wait.settle(&mut f, None, heard + LATE_WAIT / 2);
            assert_eq!(f.hold_for(), None, "it ended early");
            wait.settle(&mut f, None, heard + LATE_WAIT);
            assert_eq!(f.hold_for(), Some(ESC_WAIT), "it never ended");
            assert_eq!(f.quiet(), vec![esc()]);
            assert_eq!(f.owed, Owed::default());
            heard += LATE_WAIT * 3;
        }
    }

    /// Owing none, as [`Wait`] does once [`LATE_WAIT`] has passed, ends
    /// the wait.
    #[test]
    fn owing_none_ends_the_wait() {
        let mut f = ReplyStrings::default();
        f.owe_replies(strings_due(3));
        assert_eq!(f.sift(esc(), false), Vec::<Event>::new());
        assert_eq!(f.quiet(), vec![esc()]);
        f.owe_replies(Owed::default());
        assert_eq!(f.sift(esc(), false), vec![esc()]);
    }
}
