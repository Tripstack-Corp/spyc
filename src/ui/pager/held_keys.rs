//! Keys pressed before the line they are to act from is there: they are held
//! and pressed again once it is, so they do what they do in a view at rest.
//! That is so after `[b` to a file that is read again, and for a selection
//! begun after `:N` while line N is still to come. A key that moves or selects in
//! `^a v`'s view waits for its first lines: at the end of an empty view, `j` would
//! leave it, and what is typed next would go to the pane's program.
//!
//! One that needs more than the lines about that one, as `G` needs the last,
//! waits for all of the text, and those after it wait with it.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use super::PagerView;

/// What the view says while it holds keys.
const HELD: &str = "still loading; your keys wait";

/// What `^a v`'s view says.
const HELD_FOR_LINES: &str = "the keys wait: the history is still being read";

/// What one says that stays when they are dropped.
const HELD_TILL_ESC: &str = "still loading; your keys wait (Esc drops them)";

#[derive(Debug, Clone, Default)]
pub struct HeldKeys {
    keys: Vec<KeyEvent>,
    /// `Esc` and `q` close the view, as they do in one at rest. Else `Esc`
    /// drops the keys and the view stays.
    closes: bool,
}

/// What becomes of a key pressed in a view that holds them.
#[derive(Debug, PartialEq, Eq)]
pub enum Held {
    /// It is held, or dropped the others.
    Taken,
    /// It acts at once.
    Acts,
    /// It is the `b` after this bracket: both act at once.
    Leaves(char),
}

impl HeldKeys {
    /// Whether the next key is typed into a search or a `:N` that the held ones
    /// began.
    fn is_typing(&self) -> bool {
        self.keys.iter().fold(false, |typing, key| match key.code {
            KeyCode::Char('/' | '?' | ':') => true,
            KeyCode::Enter => false,
            _ => typing,
        })
    }

    pub const fn is_empty(&self) -> bool {
        self.keys.is_empty()
    }

    /// The key pressed first.
    pub fn first(&self) -> Option<KeyEvent> {
        self.keys.first().copied()
    }

    /// Take that one out.
    pub fn drop_first(&mut self) {
        self.keys.drain(..self.keys.len().min(1));
    }

    fn press(&mut self, key: KeyEvent) -> Held {
        let last = self.keys.last().map(|key| key.code);
        let typing = self.is_typing();
        match (key.code, last) {
            (KeyCode::Esc, _) => {
                self.keys.clear();
                return if self.closes { Held::Acts } else { Held::Taken };
            }
            (KeyCode::Char('q' | 'Q'), _) if self.closes && !typing => {
                self.keys.clear();
                return Held::Acts;
            }
            (KeyCode::Char('b'), Some(KeyCode::Char(bracket @ ('[' | ']'))))
                if self.closes && !typing =>
            {
                self.keys.clear();
                return Held::Leaves(bracket);
            }
            _ => self.keys.push(key),
        }
        Held::Taken
    }
}

/// Whether `key` moves in a view or begins a selection there.
const fn moves_or_selects(key: KeyEvent) -> bool {
    if key.modifiers.contains(KeyModifiers::CONTROL) {
        return matches!(key.code, KeyCode::Char('d' | 'u' | 'f' | 'b' | 'v'));
    }
    matches!(
        key.code,
        KeyCode::Char('j' | 'k' | 'g' | 'G' | 'V' | 'b' | ' ')
            | KeyCode::Down
            | KeyCode::Up
            | KeyCode::PageDown
            | KeyCode::PageUp
            | KeyCode::Home
            | KeyCode::End
    )
}

impl PagerView {
    /// Hold the keys that come before the line the view opens on is in.
    pub fn hold_keys(&mut self) {
        self.held_keys = Some(HeldKeys {
            closes: true,
            ..HeldKeys::default()
        });
    }

    /// Whether this is `^a v`'s view, with none of its lines in yet.
    pub fn waits_for_its_first_lines(&self) -> bool {
        self.pane_scroll && self.streaming && self.lines.is_empty()
    }

    /// Whether a `y` is among the keys held.
    pub fn holds_a_copy(&self) -> bool {
        let is_y = |key: &KeyEvent| matches!(key.code, KeyCode::Char('y' | 'Y'));
        let held = self.held_keys.as_ref();
        held.is_some_and(|held| held.keys.iter().any(is_y))
    }

    /// Drop the keys that are held, for a view the user leaves. Whether a copy
    /// was among them.
    pub fn drop_held_keys(&mut self) -> bool {
        if self.held_keys.as_ref().is_none_or(HeldKeys::is_empty) {
            return false;
        }
        let copies = self.holds_a_copy();
        self.held_keys = None;
        self.flash = None;
        copies
    }

    /// Whether keys are held now: until the line they act from is in, and then
    /// as long as one waits for the rest.
    pub fn holds_keys(&self) -> bool {
        let held = self.held_keys.as_ref();
        held.is_some_and(|held| !held.is_empty() || self.has_yet_to_get_there())
    }

    /// Whether the line that keys would act from is still to come.
    fn has_yet_to_get_there(&self) -> bool {
        self.is_on_its_way_to_a_line() || self.waits_for_its_first_lines()
    }

    /// Hold `key` if it has to wait. `None` if it doesn't.
    pub fn hold_key(&mut self, key: KeyEvent) -> Option<Held> {
        let begins = key.code == KeyCode::Char('V')
            || (key.code == KeyCode::Char('v') && key.modifiers.contains(KeyModifiers::CONTROL));
        let at_rest = !self.is_typing_search()
            && self.jump_buf.is_none()
            && !self.is_visual()
            && !self.is_placement();
        let holds_none = self.held_keys.as_ref().is_none_or(HeldKeys::is_empty);
        if at_rest && holds_none && self.waits_for_its_first_lines() && moves_or_selects(key) {
            self.hold_keys();
        } else if begins && self.held_keys.is_none() && at_rest && self.is_on_its_way_to_a_line() {
            self.held_keys = Some(HeldKeys::default());
        }
        if !self.holds_keys() {
            return None;
        }
        let held = self.held_keys.as_mut()?;
        let what = held.press(key);
        if held.keys.is_empty() {
            if !held.closes {
                self.held_keys = None;
            }
        } else {
            let closes = held.closes;
            self.say_they_wait(closes);
        }
        Some(what)
    }

    /// The keys that waited, once the line they act from is in.
    pub fn take_due_keys(&mut self) -> HeldKeys {
        if self.has_yet_to_get_there() {
            return HeldKeys::default();
        }
        self.held_keys.take().unwrap_or_default()
    }

    /// Hold what is left of `held` until more is in.
    pub fn hold_again(&mut self, held: HeldKeys) {
        self.say_they_wait(held.closes);
        self.held_keys = Some(held);
    }

    fn say_they_wait(&mut self, closes: bool) {
        let said = match (closes, self.pane_scroll) {
            (true, true) => HELD_FOR_LINES,
            (true, false) => HELD,
            (false, _) => HELD_TILL_ESC,
        };
        self.flash = Some(said.to_owned());
    }

    /// Whether `key`, which was held, does now what it does with all of the
    /// text in: the lines it can reach are there. How far a key other than
    /// these goes may hang on the rest, as `G` does.
    pub fn has_the_lines_for(&self, key: KeyEvent) -> bool {
        if !self.more_below() || matches!(key.code, KeyCode::Char('H') | KeyCode::F(1)) {
            return true;
        }
        let modifiers = key.modifiers.difference(KeyModifiers::SHIFT);
        let is_near = match (key.code, modifiers) {
            (KeyCode::Char('d' | 'u' | 'f' | 'b'), KeyModifiers::CONTROL) => true,
            (_, m) if !m.is_empty() => false,
            (
                KeyCode::Char('j' | 'k' | 'g' | 'V' | ' ' | 'b')
                | KeyCode::Down
                | KeyCode::Up
                | KeyCode::PageDown
                | KeyCode::PageUp,
                _,
            ) => true,
            (KeyCode::Char('y'), _) => self.is_visual() || self.table.is_some(),
            _ => false,
        };
        let cursor = self.visual.map(|sel| sel.cursor);
        let cursor = cursor.or_else(|| self.placement.map(|at| at.row));
        let from = self.table.as_ref().map_or_else(
            || self.scroll.max(cursor.unwrap_or(0)),
            |table| table.cell().0,
        );
        let two_screens = 2 * usize::from(self.height_or_a_guess());
        is_near && self.line_count() > from + two_screens
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn held(typed: &str, closes: bool) -> (HeldKeys, Held) {
        let mut held = HeldKeys {
            closes,
            ..HeldKeys::default()
        };
        let mut last = Held::Taken;
        for c in typed.chars() {
            let code = match c {
                '\n' => KeyCode::Enter,
                '\u{1b}' => KeyCode::Esc,
                c => KeyCode::Char(c),
            };
            last = held.press(KeyEvent::new(code, KeyModifiers::NONE));
        }
        (held, last)
    }

    /// Only what leaves the view acts at once, and not as part of a search.
    #[test]
    fn a_key_waits_unless_it_leaves_the_view() {
        for (typed, closes, what, left) in [
            ("jj", true, Held::Taken, 2),
            ("jq", true, Held::Acts, 0),
            ("/a\nq", true, Held::Acts, 0),
            ("/q", true, Held::Taken, 2),
            ("/a[b", true, Held::Taken, 4),
            ("/a\u{1b}", true, Held::Acts, 0),
            ("j[b", true, Held::Leaves('['), 0),
            ("]b", true, Held::Leaves(']'), 0),
            ("jb", true, Held::Taken, 2),
            ("[]", true, Held::Taken, 2),
            ("Vjq", false, Held::Taken, 3),
            ("Vj\u{1b}", false, Held::Taken, 0),
        ] {
            let (keys, last) = held(typed, closes);
            assert_eq!((last, keys.keys.len()), (what, left), "{typed:?}");
        }
    }
}
