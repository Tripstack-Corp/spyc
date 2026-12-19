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
//! dropped. Whatever is held goes out as the keys it was, in order, as soon as
//! what follows can't be part of a string (any other event), or when nothing
//! follows within [`ESC_WAIT`] of a lone `Esc` or [`STRING_WAIT`] of a
//! string's last character. So a user's `Esc` reaches spyc [`ESC_WAIT`]
//! late, and an Alt+Shift+P or Alt+_ typed by hand, with plain characters
//! after it, once the typing pauses.

use std::time::Duration;

use crossterm::event::{Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};

/// How long a lone `Esc` is held for a `P` or `_` that makes it a string's
/// start: a read can end between the two bytes. neovim's `ttimeoutlen`.
pub const ESC_WAIT: Duration = Duration::from_millis(50);

/// How long a string's body is held for its next character: a reply split
/// across reads arrives in pieces close together.
pub const STRING_WAIT: Duration = Duration::from_millis(250);

/// The most events one string holds; past it, it isn't a reply.
const MAX_HELD: usize = 4096;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum State {
    /// Nothing held.
    #[default]
    Plain,
    /// A lone `Esc`, held.
    Esc,
    /// In a string's body.
    Body,
    /// In a string's body, after an `Esc`.
    BodyEsc,
}

/// What an event can be to a string.
enum Class {
    Esc,
    /// `P` or `_` with Alt: `ESC P` or `ESC _` in one read.
    AltIntro,
    /// `P` or `_` alone, after a lone `Esc`.
    Intro,
    /// `\` with Alt: `ESC \` in one read.
    AltEnd,
    /// `\` alone, after an `Esc` in a body.
    End,
    /// Any other plain character.
    Char,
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
        (KeyCode::Char('P' | '_'), true) => Class::AltIntro,
        (KeyCode::Char('P' | '_'), false) => Class::Intro,
        (KeyCode::Char('\\'), true) => Class::AltEnd,
        (KeyCode::Char('\\'), false) => Class::End,
        (KeyCode::Char(c), false) if !c.is_control() => Class::Char,
        _ => Class::Other,
    }
}

/// The input reader's filter: each event in, the events to pass on out.
#[derive(Debug, Default)]
pub struct ReplyStrings {
    state: State,
    held: Vec<Event>,
}

impl ReplyStrings {
    /// How long to wait for the next event before what is held goes out as
    /// keys ([`Self::quiet`]); `None` with nothing held.
    pub const fn hold_for(&self) -> Option<Duration> {
        match self.state {
            State::Plain => None,
            State::Esc => Some(ESC_WAIT),
            State::Body | State::BodyEsc => Some(STRING_WAIT),
        }
    }

    /// Take one event: the events to pass on now, in the order they came.
    pub fn sift(&mut self, ev: Event) -> Vec<Event> {
        let mut out = Vec::new();
        self.step(ev, &mut out);
        out
    }

    /// Nothing came within [`Self::hold_for`]: what is held goes out as keys.
    pub fn quiet(&mut self) -> Vec<Event> {
        let mut out = Vec::new();
        self.release(&mut out);
        out
    }

    /// Forget what is held, as the reader drops what it read before a
    /// foreground program takes the terminal.
    pub fn forget_held(&mut self) {
        self.held = Vec::new();
        self.state = State::Plain;
    }

    fn step(&mut self, ev: Event, out: &mut Vec<Event>) {
        let next = match (self.state, class(&ev)) {
            (State::Plain, Class::Esc) => Some(State::Esc),
            (State::Plain, Class::AltIntro) | (State::Esc, Class::Intro) => Some(State::Body),
            (State::Body, Class::Esc) => Some(State::BodyEsc),
            (State::Body, Class::Char | Class::Intro | Class::End)
                if self.held.len() < MAX_HELD =>
            {
                Some(State::Body)
            }
            (State::Body, Class::AltEnd) | (State::BodyEsc, Class::End) => {
                // The string's end: it, and all it held, go.
                self.forget_held();
                return;
            }
            (State::Plain, _) => {
                out.push(ev);
                return;
            }
            _ => None,
        };
        if let Some(state) = next {
            self.held.push(ev);
            self.state = state;
        } else {
            self.release(out);
            self.step(ev, out);
        }
    }

    fn release(&mut self, out: &mut Vec<Event>) {
        out.append(&mut self.held);
        self.state = State::Plain;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(code: KeyCode, modifiers: KeyModifiers) -> Event {
        Event::Key(KeyEvent::new(code, modifiers))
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
                out.push(key(KeyCode::Esc, KeyModifiers::NONE));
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

    /// Each read's events through one filter, and what it passed on, with
    /// anything still held let go as a quiet spell would.
    fn through(reads: &[&str]) -> Vec<Event> {
        let mut f = ReplyStrings::default();
        let mut out = Vec::new();
        for r in reads {
            for ev in read(r) {
                out.extend(f.sift(ev));
            }
        }
        out.extend(f.quiet());
        out
    }

    const DECRQSS: &str = "\x1bP1$r0;38:2::1:2:3m\x1b\\";
    const XTGETTCAP: &str = "\x1bP1+r524742=382F382F38\x1b\\";
    const KITTY: &str = "\x1b_Gi=31;OK\x1b\\";

    #[test]
    fn a_whole_reply_types_nothing() {
        for reply in [DECRQSS, XTGETTCAP, KITTY, "\x1bP0$r\x1b\\"] {
            assert_eq!(through(&[reply]), Vec::<Event>::new(), "{reply:?}");
        }
        let all = format!("{KITTY}{XTGETTCAP}{DECRQSS}");
        assert_eq!(through(&[&all]), Vec::<Event>::new());
    }

    /// However the reply is split across reads, a byte a read included.
    #[test]
    fn a_reply_split_across_reads_types_nothing() {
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

    #[test]
    fn keys_after_a_reply_still_go() {
        let typed = through(&[DECRQSS, "j"]);
        assert_eq!(typed, read("j"));
        let typed = through(&[&format!("{KITTY}j{DECRQSS}k")]);
        assert_eq!(typed, read("jk"));
    }

    #[test]
    fn esc_typed_alone_goes_once_nothing_follows() {
        let mut f = ReplyStrings::default();
        assert_eq!(
            f.sift(key(KeyCode::Esc, KeyModifiers::NONE)),
            Vec::<Event>::new()
        );
        assert_eq!(f.hold_for(), Some(ESC_WAIT));
        assert_eq!(f.quiet(), vec![key(KeyCode::Esc, KeyModifiers::NONE)]);
        assert_eq!(f.hold_for(), None);
    }

    #[test]
    fn esc_then_a_key_goes_at_once_in_order() {
        let mut f = ReplyStrings::default();
        assert_eq!(
            f.sift(key(KeyCode::Esc, KeyModifiers::NONE)),
            Vec::<Event>::new()
        );
        assert_eq!(
            f.sift(key(KeyCode::Char('j'), KeyModifiers::NONE)),
            vec![
                key(KeyCode::Esc, KeyModifiers::NONE),
                key(KeyCode::Char('j'), KeyModifiers::NONE)
            ]
        );
        assert_eq!(f.hold_for(), None);
        // Two in a row: the first goes as the second comes.
        assert_eq!(
            f.sift(key(KeyCode::Esc, KeyModifiers::NONE)),
            Vec::<Event>::new()
        );
        assert_eq!(
            f.sift(key(KeyCode::Esc, KeyModifiers::NONE)),
            vec![key(KeyCode::Esc, KeyModifiers::NONE)]
        );
        assert_eq!(f.quiet(), vec![key(KeyCode::Esc, KeyModifiers::NONE)]);
    }

    #[test]
    fn alt_keys_go_at_once() {
        let mut f = ReplyStrings::default();
        for ev in read("\x1bj\x1b.\x1bb") {
            assert_eq!(f.sift(ev.clone()), vec![ev]);
        }
        assert_eq!(f.hold_for(), None);
    }

    /// Alt+Shift+P or Alt+_ typed by hand is no string that ends: it, and
    /// what followed it, go as typed.
    #[test]
    fn a_typed_string_start_goes_as_typed() {
        assert_eq!(through(&["\x1bP"]), read("\x1bP"));
        assert_eq!(through(&["\x1b_", "ab"]), read("\x1b_ab"));
        assert_eq!(through(&["\x1bPab\r"]), read("\x1bPab\r"));
        // An Esc in the body that ends nothing goes too.
        let mut want = read("\x1bPa\x1b");
        want.extend(read("x"));
        assert_eq!(through(&["\x1bPa\x1b", "x"]), want);
        let mut f = ReplyStrings::default();
        let mut out = Vec::new();
        for ev in read("\x1bPab") {
            out.extend(f.sift(ev));
        }
        assert_eq!(out, Vec::<Event>::new());
        assert_eq!(f.hold_for(), Some(STRING_WAIT));
        let enter = key(KeyCode::Enter, KeyModifiers::NONE);
        let mut want = read("\x1bPab");
        want.push(enter.clone());
        assert_eq!(f.sift(enter), want);
    }

    #[test]
    fn a_paste_mouse_or_resize_goes_at_once_and_lets_go_of_what_was_held() {
        let paste = Event::Paste("\x1bP1$r".into());
        let mut f = ReplyStrings::default();
        assert_eq!(f.sift(paste.clone()), vec![paste.clone()]);
        assert_eq!(
            f.sift(key(KeyCode::Esc, KeyModifiers::NONE)),
            Vec::<Event>::new()
        );
        assert_eq!(
            f.sift(paste.clone()),
            vec![key(KeyCode::Esc, KeyModifiers::NONE), paste]
        );
        let resize = Event::Resize(80, 24);
        for ev in read("\x1bP1") {
            assert_eq!(f.sift(ev), Vec::<Event>::new());
        }
        let mut want = read("\x1bP1");
        want.push(resize.clone());
        assert_eq!(f.sift(resize), want);
    }

    #[test]
    fn a_body_past_the_cap_goes_as_typed() {
        let long = format!("\x1bP{}", "a".repeat(MAX_HELD + 10));
        assert_eq!(through(&[&long]), read(&long));
    }

    #[test]
    fn clear_forgets_what_is_held() {
        let mut f = ReplyStrings::default();
        for ev in read("\x1bP1$") {
            assert_eq!(f.sift(ev), Vec::<Event>::new());
        }
        f.forget_held();
        assert_eq!(f.hold_for(), None);
        assert_eq!(f.quiet(), Vec::<Event>::new());
    }

    /// With no reply due (none is owed), a lone `Esc` goes the moment it
    /// comes: held for what may follow, `Esc` and the key typed after it
    /// left spyc in one write, which a program in the pane reads as Alt+key.
    #[test]
    fn with_no_reply_due_esc_goes_at_once() {
        let mut f = ReplyStrings::default();
        let esc = key(KeyCode::Esc, KeyModifiers::NONE);
        assert_eq!(f.sift(esc.clone()), vec![esc]);
        assert_eq!(f.hold_for(), None);
        let j = key(KeyCode::Char('j'), KeyModifiers::NONE);
        assert_eq!(f.sift(j.clone()), vec![j]);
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
                assert_eq!(f.sift(ev.clone()), vec![ev], "{typed:?}");
            }
            assert_eq!(f.hold_for(), None, "{typed:?}");
        }
    }
}
