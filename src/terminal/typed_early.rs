//! What is typed at a terminal before it has answered the probe
//! (`image_probe`), told from the answers it is read with (#2617).
//!
//! The probe reads the terminal's bytes itself, so crossterm never sees them:
//! what isn't an answer is read here as the keys and pastes crossterm would
//! make of it. The terminal was only just set up, its kitty keyboard flags
//! and mouse reporting off, so a key comes in its legacy form. An answer is a
//! string (DCS, APC, OSC), or a CSI sequence no key is.

use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};

const ESC: u8 = 0x1b;

/// What ends a bracketed paste.
const PASTE_END: &[u8] = b"\x1b[201~";

/// The keys and pastes read so far.
#[derive(Default)]
pub struct Typed {
    events: Vec<Event>,
    /// The sequence, or the character, being read.
    raw: Vec<u8>,
    /// The paste being read, once one has begun.
    paste: Option<Vec<u8>>,
}

impl Typed {
    /// Take one byte. `begun`: a sequence goes on after it; `string`: that
    /// is a string.
    pub fn push(&mut self, byte: u8, begun: bool, string: bool) {
        if let Some(paste) = &mut self.paste {
            paste.push(byte);
            if let Some(text) = paste.strip_suffix(PASTE_END) {
                let text = String::from_utf8_lossy(text).into_owned();
                self.events.push(Event::Paste(text));
                self.paste = None;
            }
            return;
        }
        if byte == ESC && !string {
            // Whatever came before it is over: an `Esc` of its own, say.
            let before = std::mem::take(&mut self.raw);
            self.read(&before);
        }
        self.raw.push(byte);
        if begun || self.raw == [ESC, b'O'] {
            return;
        }
        let raw = std::mem::take(&mut self.raw);
        if std::str::from_utf8(&raw).is_err_and(|e| e.error_len().is_none()) {
            self.raw = raw; // the rest of a character is to come
            return;
        }
        self.read(&raw);
    }

    /// What was typed, once the probe has read its last byte.
    pub fn into_events(self) -> Vec<Event> {
        self.events
    }

    /// `raw`, a whole sequence or character: the key it is, if it is one.
    fn read(&mut self, raw: &[u8]) {
        let key = match raw {
            [ESC, b'[', b'2', b'0', b'0', b'~'] => {
                self.paste = Some(Vec::new());
                None
            }
            [ESC, b'[', params @ .., end] => csi(params, *end),
            [ESC, b'O', end] => named(*end).map(KeyEvent::from),
            [ESC] => Some(KeyCode::Esc.into()),
            [ESC, b'P' | b'_' | b']' | b'^' | b'X', _, ..] => None,
            [ESC, rest @ ..] => character(rest).map(|mut key| {
                key.modifiers |= KeyModifiers::ALT;
                key
            }),
            _ => character(raw),
        };
        self.events.extend(key.map(Event::Key));
    }
}

/// The key of one character, a control one included, as crossterm has it.
fn character(raw: &[u8]) -> Option<KeyEvent> {
    let ctrl = |c| KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL);
    Some(match std::str::from_utf8(raw).ok()?.chars().next()? {
        '\r' => KeyCode::Enter.into(),
        '\t' => KeyCode::Tab.into(),
        '\x7f' => KeyCode::Backspace.into(),
        '\0' => ctrl(' '),
        c @ '\x01'..='\x1a' => ctrl(char::from(c as u8 - 1 + b'a')),
        c @ '\x1c'..='\x1f' => ctrl(char::from(c as u8 - 0x1c + b'4')),
        c if c.is_uppercase() => KeyEvent::new(KeyCode::Char(c), KeyModifiers::SHIFT),
        c => KeyCode::Char(c).into(),
    })
}

/// The key a CSI sequence of `params` and `end` is, if it is one: its number
/// before its modifiers, one more than their bits.
fn csi(params: &[u8], end: u8) -> Option<KeyEvent> {
    let params = std::str::from_utf8(params).ok()?;
    let (number, modifiers) = params.split_once(';').unwrap_or((params, "1"));
    if end == b'Z' && params.is_empty() {
        return Some(KeyEvent::new(KeyCode::BackTab, KeyModifiers::SHIFT));
    }
    let code = match end {
        b'~' => numbered(number.parse().ok()?)?,
        // `CSI 1;5R` may be a cursor's place, and none is asked for `F3`.
        _ if end != b'R' && matches!(number, "" | "1") => named(end)?,
        _ => return None,
    };
    let bits = modifiers.parse::<u8>().ok()?.checked_sub(1)?;
    let modifiers = [
        (1, KeyModifiers::SHIFT),
        (2, KeyModifiers::ALT),
        (4, KeyModifiers::CONTROL),
    ];
    let held = modifiers.into_iter().filter(|(bit, _)| bits & bit != 0);
    Some(KeyEvent::new(code, held.map(|(_, m)| m).collect()))
}

/// The key whose sequence ends in `end`.
const fn named(end: u8) -> Option<KeyCode> {
    Some(match end {
        b'A' => KeyCode::Up,
        b'B' => KeyCode::Down,
        b'C' => KeyCode::Right,
        b'D' => KeyCode::Left,
        b'H' => KeyCode::Home,
        b'F' => KeyCode::End,
        b'P' => KeyCode::F(1),
        b'Q' => KeyCode::F(2),
        b'R' => KeyCode::F(3),
        b'S' => KeyCode::F(4),
        _ => return None,
    })
}

/// The key of `CSI number ~`.
const fn numbered(number: u8) -> Option<KeyCode> {
    Some(match number {
        1 | 7 => KeyCode::Home,
        2 => KeyCode::Insert,
        3 => KeyCode::Delete,
        4 | 8 => KeyCode::End,
        5 => KeyCode::PageUp,
        6 => KeyCode::PageDown,
        11..=15 => KeyCode::F(number - 10),
        17..=21 => KeyCode::F(number - 11),
        23 | 24 => KeyCode::F(number - 12),
        _ => return None,
    })
}
