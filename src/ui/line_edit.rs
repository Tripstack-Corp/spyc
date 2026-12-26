//! Single-line vi-mode editor for prompts.
//!
//! Starts in Insert mode (characters append at the cursor). Esc switches
//! to Normal mode where h/l/w/b/0/$/x/r/s/~/dd/i/a/I/A etc. work. Enter
//! submits from either mode. Up/Down cycle command history.
//!
//! This is intentionally a *subset* of vi — the 20-ish commands that
//! matter for a one-line shell prompt, not a full editor.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Insert,
    Normal,
}

/// Result of feeding a key to the editor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EditResult {
    /// Keep editing — the key was consumed.
    Continue,
    /// User pressed Enter — submit the buffer.
    Submit,
    /// User cancelled — `^C` from either mode, or `Esc` while in Normal
    /// mode. (Backspace-on-empty cancellation is handled by the caller,
    /// not here.)
    Cancel,
    /// Request previous history entry.
    HistoryPrev,
    /// Request next history entry.
    HistoryNext,
    /// User pressed Tab — request path/command completion.
    TabComplete,
}

/// Pending operator waiting for a motion (d, c).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PendingOp {
    Delete, // d{motion}
    Change, // c{motion} — delete then enter Insert
}

/// What Normal mode waits for the next key to finish.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Pending {
    /// `d` or `c`: a motion.
    Operator(PendingOp),
    /// `r`: the character to put under the cursor.
    Replace,
}

pub struct LineEditor {
    pub buf: Vec<char>,
    pub cursor: usize,
    pub mode: Mode,
    pending: Option<Pending>,
}

impl LineEditor {
    pub const fn new() -> Self {
        Self {
            buf: Vec::new(),
            cursor: 0,
            mode: Mode::Insert,
            pending: None,
        }
    }

    /// Replace the buffer contents (e.g. when loading a history entry).
    /// Switches to Insert mode with cursor at end.
    pub fn set_content(&mut self, s: &str) {
        self.buf = s.chars().collect();
        self.cursor = self.buf.len();
        self.mode = Mode::Insert;
        // A half-entered operator (`d`/`c`) must not survive a buffer swap —
        // otherwise the next motion key would silently apply it to the freshly
        // loaded content.
        self.pending = None;
    }

    /// Replace buffer contents, preserving the current mode.
    /// In Normal mode, cursor lands on the last character.
    pub fn set_content_keep_mode(&mut self, s: &str) {
        let was_normal = self.mode == Mode::Normal;
        self.buf = s.chars().collect();
        if was_normal && !self.buf.is_empty() {
            self.cursor = self.buf.len() - 1;
        } else {
            self.cursor = self.buf.len();
        }
        // See `set_content`: drop a pending key on a buffer swap so a
        // stale `d`, `c` or `r` can't change the newly loaded entry.
        self.pending = None;
    }

    pub fn text(&self) -> String {
        self.buf.iter().collect()
    }

    /// Splice a string into the buffer at the current cursor position,
    /// advancing the cursor past the inserted text. Used by the paste
    /// handler so an OS clipboard paste (bracketed paste / OSC 52
    /// equivalent) lands where the cursor is, not at the end of the
    /// line. Mode-agnostic; callers use it whether the user is in
    /// Insert or Normal mode.
    pub fn insert_str(&mut self, s: &str) {
        for c in s.chars() {
            self.buf.insert(self.cursor, c);
            self.cursor += 1;
        }
    }

    /// Feed a key. Returns what the prompt loop should do next.
    pub fn feed(&mut self, key: KeyEvent) -> EditResult {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);

        // Global keys (both modes).
        if matches!(key.code, KeyCode::Enter) {
            return EditResult::Submit;
        }
        if ctrl {
            match key.code {
                KeyCode::Char('c' | 'C') => return EditResult::Cancel,
                KeyCode::Char('p' | 'P' | 'k' | 'K') => {
                    return EditResult::HistoryPrev;
                }
                KeyCode::Char('n' | 'N' | 'j' | 'J') => {
                    return EditResult::HistoryNext;
                }
                _ => {}
            }
        }
        if matches!(key.code, KeyCode::Tab | KeyCode::Char('\t')) {
            return EditResult::TabComplete;
        }
        if matches!(key.code, KeyCode::Up) {
            return EditResult::HistoryPrev;
        }
        if matches!(key.code, KeyCode::Down) {
            return EditResult::HistoryNext;
        }

        match self.mode {
            Mode::Insert => self.feed_insert(key),
            Mode::Normal => self.feed_normal(key),
        }
    }

    // ---- Insert mode --------------------------------------------------------

    fn feed_insert(&mut self, key: KeyEvent) -> EditResult {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            KeyCode::Esc => {
                self.mode = Mode::Normal;
                // In vi, Esc moves cursor back one if not at start.
                if self.cursor > 0 {
                    self.cursor -= 1;
                }
            }
            KeyCode::Backspace if self.cursor > 0 => {
                self.cursor -= 1;
                self.buf.remove(self.cursor);
            }
            KeyCode::Delete if self.cursor < self.buf.len() => {
                self.buf.remove(self.cursor);
            }
            KeyCode::Left if self.cursor > 0 => {
                self.cursor -= 1;
            }
            KeyCode::Right if self.cursor < self.buf.len() => {
                self.cursor += 1;
            }
            KeyCode::Home => self.cursor = 0,
            KeyCode::End => self.cursor = self.buf.len(),
            KeyCode::Char(c) if ctrl => {
                match c {
                    'u' | 'U' => {
                        // Clear from cursor to start.
                        self.buf.drain(..self.cursor);
                        self.cursor = 0;
                    }
                    'w' | 'W' => self.delete_word_back(),
                    'a' | 'A' => self.cursor = 0, // ^A = home
                    'e' | 'E' => self.cursor = self.buf.len(), // ^E = end
                    _ => {}
                }
            }
            KeyCode::Char(c) => {
                self.buf.insert(self.cursor, c);
                self.cursor += 1;
            }
            _ => {}
        }
        EditResult::Continue
    }

    // ---- Normal mode --------------------------------------------------------

    fn feed_normal(&mut self, key: KeyEvent) -> EditResult {
        // Ctrl-modified keys aren't vi Normal-mode commands; `feed`'s global
        // handler already consumed the meaningful ones (^C, history chords).
        // Ignore the rest instead of letting them fall through to the bare-char
        // arms — otherwise ^A would `a` (enter Insert) and ^D would arm the
        // delete operator. (Insert mode keeps its own ^A/^E/^U/^W handling.)
        if key.modifiers.contains(KeyModifiers::CONTROL) {
            return EditResult::Continue;
        }
        match self.pending.take() {
            Some(Pending::Operator(op)) => {
                self.feed_operator(op, key);
                return EditResult::Continue;
            }
            Some(Pending::Replace) => {
                // Esc cancels the `r`, and so does a key that is no character.
                if let KeyCode::Char(c) = key.code
                    && let Some(under) = self.buf.get_mut(self.cursor)
                {
                    *under = c;
                }
                return EditResult::Continue;
            }
            None => {}
        }

        match key.code {
            // Movement.
            KeyCode::Char('h') | KeyCode::Left if self.cursor > 0 => {
                self.cursor -= 1;
            }
            KeyCode::Char('l') | KeyCode::Right if self.cursor + 1 < self.buf.len() => {
                self.cursor += 1;
            }
            KeyCode::Char('0') | KeyCode::Home => self.cursor = 0,
            KeyCode::Char('$') | KeyCode::End if !self.buf.is_empty() => {
                self.cursor = self.buf.len() - 1;
            }
            KeyCode::Char('^') => {
                self.cursor = self
                    .buf
                    .iter()
                    .position(|c| !c.is_whitespace())
                    .unwrap_or(0);
            }
            KeyCode::Char('w') => self.cursor = self.next_word_start(),
            KeyCode::Char('b') => self.cursor = self.prev_word_start(),
            KeyCode::Char('e') => self.cursor = self.word_end(),

            // History (like vim command-line normal mode).
            KeyCode::Char('k') => return EditResult::HistoryPrev,
            KeyCode::Char('j') => return EditResult::HistoryNext,

            // Operators — wait for a motion key.
            KeyCode::Char('d') => self.pending = Some(Pending::Operator(PendingOp::Delete)),
            KeyCode::Char('c') => self.pending = Some(Pending::Operator(PendingOp::Change)),

            // Editing.
            KeyCode::Char('x') if self.cursor < self.buf.len() => {
                self.buf.remove(self.cursor);
                if self.cursor >= self.buf.len() && self.cursor > 0 {
                    self.cursor -= 1;
                }
            }
            KeyCode::Char('D') => {
                self.buf.truncate(self.cursor);
                if self.cursor > 0 {
                    self.cursor -= 1;
                }
            }
            KeyCode::Char('C') => {
                self.buf.truncate(self.cursor);
                self.mode = Mode::Insert;
            }
            KeyCode::Char('r') => self.pending = Some(Pending::Replace),
            KeyCode::Char('s') => {
                self.delete_range(self.cursor, self.cursor + 1);
                self.mode = Mode::Insert;
            }
            KeyCode::Char('~') => self.toggle_case(),
            KeyCode::Char('S') => {
                self.buf.clear();
                self.cursor = 0;
                self.mode = Mode::Insert;
            }

            // Enter Insert mode.
            KeyCode::Char('i') => self.mode = Mode::Insert,
            KeyCode::Char('a') => {
                if self.cursor < self.buf.len() {
                    self.cursor += 1;
                }
                self.mode = Mode::Insert;
            }
            KeyCode::Char('I') => {
                self.cursor = 0;
                self.mode = Mode::Insert;
            }
            KeyCode::Char('A') => {
                self.cursor = self.buf.len();
                self.mode = Mode::Insert;
            }

            KeyCode::Esc => {
                return EditResult::Cancel;
            }
            _ => {}
        }
        EditResult::Continue
    }

    /// Apply the pending `op` over the motion `key` names.
    fn feed_operator(&mut self, op: PendingOp, key: KeyEvent) {
        match key.code {
            KeyCode::Char('w') => {
                // cw stops at end of current word (vim convention).
                // dw deletes through trailing whitespace to next word.
                let end = if op == PendingOp::Change {
                    self.word_end_exclusive()
                } else {
                    self.next_word_start_delete()
                };
                self.delete_range(self.cursor, end);
                self.finish_operator(op);
            }
            KeyCode::Char('b') => {
                let start = self.prev_word_start();
                self.delete_range(start, self.cursor);
                self.cursor = start;
                if op == PendingOp::Change {
                    self.mode = Mode::Insert;
                }
            }
            KeyCode::Char('e') => {
                let end = (self.word_end() + 1).min(self.buf.len());
                self.delete_range(self.cursor, end);
                self.finish_operator(op);
            }
            KeyCode::Char('$') => {
                self.buf.truncate(self.cursor);
                if op == PendingOp::Change {
                    self.mode = Mode::Insert;
                } else if self.cursor > 0 {
                    self.cursor -= 1;
                }
            }
            KeyCode::Char('0') => {
                self.delete_range(0, self.cursor);
                self.cursor = 0;
                if op == PendingOp::Change {
                    self.mode = Mode::Insert;
                }
            }
            KeyCode::Char('d') if op == PendingOp::Delete => {
                // dd — delete entire line.
                self.buf.clear();
                self.cursor = 0;
            }
            KeyCode::Char('c') if op == PendingOp::Change => {
                // cc — change entire line.
                self.buf.clear();
                self.cursor = 0;
                self.mode = Mode::Insert;
            }
            // Esc cancels the pending op; any unknown motion is discarded.
            _ => {}
        }
    }

    // ---- Helpers ------------------------------------------------------------

    /// Whether the next key is `r`'s character, so a key its owner gives a use
    /// of its own in Normal mode is text to it ([`Pending::Replace`]).
    pub const fn awaits_character(&self) -> bool {
        matches!(self.pending, Some(Pending::Replace))
    }

    /// `~`: change the case of the character under the cursor and move right.
    /// One with no other case is passed over, as is one whose other case is
    /// more than one character (`ß`).
    fn toggle_case(&mut self) {
        let Some(under) = self.buf.get_mut(self.cursor) else {
            return;
        };
        let c = *under;
        let mut other: Vec<char> = if c.is_lowercase() {
            c.to_uppercase().collect()
        } else {
            c.to_lowercase().collect()
        };
        if other.len() == 1 {
            *under = other.remove(0);
        }
        self.cursor += 1;
        self.clamp_cursor_normal();
    }

    /// Delete characters in `[start..end)`. Deliberately does NOT touch the
    /// cursor: where it should come to rest depends on the mode the operator
    /// finishes in, which only the caller knows — see [`Self::finish_operator`].
    fn delete_range(&mut self, start: usize, end: usize) {
        let end = end.min(self.buf.len());
        if start < end {
            self.buf.drain(start..end);
        }
    }

    /// Land the cursor after a `d{motion}` / `c{motion}` whose motion left it
    /// wherever the deletion ended.
    ///
    /// The two operators finish in different modes and so have different legal
    /// resting places: `c` enters Insert, where `cursor == buf.len()` IS the
    /// end-of-line column, while `d` stays in Normal, where the cursor must sit
    /// ON a character. Clamping both — which is what a clamp inside
    /// `delete_range` amounts to — pulls every `cw`/`ce` that reaches the buffer
    /// end one column left, so the next typed character lands before the final
    /// one instead of after it.
    fn finish_operator(&mut self, op: PendingOp) {
        if op == PendingOp::Change {
            self.mode = Mode::Insert;
        } else {
            self.clamp_cursor_normal();
        }
    }

    /// Normal mode's cursor invariant: on a character, never one past the end.
    const fn clamp_cursor_normal(&mut self) {
        if self.cursor >= self.buf.len() && !self.buf.is_empty() {
            self.cursor = self.buf.len() - 1;
        }
    }

    /// End of current word (exclusive) — for `cw`. Word boundary
    /// is a class transition: alphanumeric/underscore vs.
    /// punctuation vs. whitespace. So `foo-bar` cw at 0 only
    /// changes `foo` (stops at `-`), matching vim's default `iskeyword`.
    fn word_end_exclusive(&self) -> usize {
        let n = self.buf.len();
        if self.cursor >= n {
            return n;
        }
        let mut i = self.cursor;
        let cls = char_class(self.buf[i]);
        while i < n && char_class(self.buf[i]) == cls {
            i += 1;
        }
        i
    }

    /// Like `word_end_exclusive` but also skips trailing whitespace — for `dw`.
    fn next_word_start_delete(&self) -> usize {
        let mut i = self.word_end_exclusive();
        let n = self.buf.len();
        while i < n && char_class(self.buf[i]) == CharClass::Space {
            i += 1;
        }
        i
    }

    fn delete_word_back(&mut self) {
        // Delete trailing whitespace, then the previous-class chunk.
        while self.cursor > 0 && char_class(self.buf[self.cursor - 1]) == CharClass::Space {
            self.cursor -= 1;
            self.buf.remove(self.cursor);
        }
        if self.cursor == 0 {
            return;
        }
        let cls = char_class(self.buf[self.cursor - 1]);
        while self.cursor > 0 && char_class(self.buf[self.cursor - 1]) == cls {
            self.cursor -= 1;
            self.buf.remove(self.cursor);
        }
    }

    fn next_word_start(&self) -> usize {
        let n = self.buf.len();
        if self.cursor >= n {
            return n.saturating_sub(1);
        }
        let mut i = self.cursor;
        let cls = char_class(self.buf[i]);
        if cls == CharClass::Space {
            // Just skip whitespace; we land at the start of the
            // next word/punct chunk.
            while i < n && char_class(self.buf[i]) == CharClass::Space {
                i += 1;
            }
        } else {
            // Skip the rest of the current word/punct chunk.
            while i < n && char_class(self.buf[i]) == cls {
                i += 1;
            }
            // Skip any whitespace separating us from the next chunk.
            while i < n && char_class(self.buf[i]) == CharClass::Space {
                i += 1;
            }
        }
        i.min(n.saturating_sub(1))
    }

    fn prev_word_start(&self) -> usize {
        let mut i = self.cursor;
        if i == 0 {
            return 0;
        }
        i -= 1;
        // Skip preceding whitespace.
        while i > 0 && char_class(self.buf[i]) == CharClass::Space {
            i -= 1;
        }
        // Skip back over the current word/punct chunk.
        let cls = char_class(self.buf[i]);
        while i > 0 && char_class(self.buf[i - 1]) == cls {
            i -= 1;
        }
        i
    }

    fn word_end(&self) -> usize {
        let n = self.buf.len();
        let mut i = self.cursor;
        if i >= n {
            return n.saturating_sub(1);
        }
        // If we're at the last char of a word/punct chunk (or on
        // whitespace), advance past it before searching for the
        // next end. This matches vim's `e` semantic of "next end
        // forward" rather than "end of current."
        let cur = char_class(self.buf[i]);
        let at_end_of_chunk =
            cur == CharClass::Space || i + 1 >= n || char_class(self.buf[i + 1]) != cur;
        if at_end_of_chunk {
            i += 1;
            while i < n && char_class(self.buf[i]) == CharClass::Space {
                i += 1;
            }
        }
        if i >= n {
            return n.saturating_sub(1);
        }
        let cls = char_class(self.buf[i]);
        while i + 1 < n && char_class(self.buf[i + 1]) == cls {
            i += 1;
        }
        i
    }
}

#[derive(Copy, Clone, PartialEq, Eq, Debug)]
enum CharClass {
    /// Word-character: alphanumeric or `_`. Vim's default `iskeyword`.
    Word,
    /// Whitespace (Unicode `is_whitespace`).
    Space,
    /// Everything else: punctuation, symbols.
    Punct,
}

fn char_class(c: char) -> CharClass {
    if c.is_whitespace() {
        CharClass::Space
    } else if c.is_alphanumeric() || c == '_' {
        CharClass::Word
    } else {
        CharClass::Punct
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn k(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::empty())
    }

    #[test]
    fn insert_and_submit() {
        let mut e = LineEditor::new();
        assert_eq!(e.feed(k(KeyCode::Char('l'))), EditResult::Continue);
        assert_eq!(e.feed(k(KeyCode::Char('s'))), EditResult::Continue);
        assert_eq!(e.text(), "ls");
        assert_eq!(e.feed(k(KeyCode::Enter)), EditResult::Submit);
    }

    #[test]
    fn pending_operator_does_not_survive_buffer_swap() {
        // Arm `d` in Normal mode, then load a history entry via
        // set_content_keep_mode — the stale operator must not eat text on the
        // next motion key.
        let mut e = LineEditor::new();
        e.feed(k(KeyCode::Esc)); // Insert → Normal
        e.feed(k(KeyCode::Char('d'))); // delete operator now pending
        e.set_content_keep_mode("echo hello");
        // Without the fix, this `w` completes `dw` and deletes the first word.
        e.feed(k(KeyCode::Char('w')));
        assert_eq!(e.text(), "echo hello");

        // set_content (Insert-mode history load) clears a pending operator too.
        let mut e2 = LineEditor::new();
        e2.feed(k(KeyCode::Esc));
        e2.feed(k(KeyCode::Char('c'))); // change operator pending
        e2.set_content("ls -la");
        assert_eq!(e2.mode, Mode::Insert);
        e2.feed(k(KeyCode::Esc)); // back to Normal
        e2.feed(k(KeyCode::Char('w'))); // plain motion, no stale `cw`
        assert_eq!(e2.text(), "ls -la");
    }

    #[test]
    fn insert_str_splices_at_cursor_in_insert_mode() {
        // The reported bug: in Insert mode with the cursor mid-line,
        // a paste should land at the cursor, not at the end.
        // Build "ls -l", move cursor back two with Left (to between
        // 's' and ' '), then paste "ar" -- should be "lsar -l".
        let mut e = LineEditor::new();
        for c in "ls -l".chars() {
            e.feed(k(KeyCode::Char(c)));
        }
        // Cursor is at 5 (end). Walk left until just after 's'.
        e.feed(k(KeyCode::Left));
        e.feed(k(KeyCode::Left));
        e.feed(k(KeyCode::Left));
        // cursor is now at 2 (just before ' ').
        let cursor_before = e.cursor;
        assert_eq!(cursor_before, 2);
        e.insert_str("ar");
        assert_eq!(e.text(), "lsar -l");
        assert_eq!(e.cursor, cursor_before + 2);
    }

    #[test]
    fn insert_str_at_end_appends() {
        let mut e = LineEditor::new();
        for c in "ls".chars() {
            e.feed(k(KeyCode::Char(c)));
        }
        // Cursor is at end after typing in Insert mode.
        e.insert_str(" -lah");
        assert_eq!(e.text(), "ls -lah");
        assert_eq!(e.cursor, 7);
    }

    #[test]
    fn insert_str_at_start_prepends() {
        let mut e = LineEditor::new();
        for c in "lah".chars() {
            e.feed(k(KeyCode::Char(c)));
        }
        e.cursor = 0;
        e.insert_str("ls -");
        assert_eq!(e.text(), "ls -lah");
        assert_eq!(e.cursor, 4);
    }

    #[test]
    fn esc_enters_normal() {
        let mut e = LineEditor::new();
        e.feed(k(KeyCode::Char('a')));
        e.feed(k(KeyCode::Char('b')));
        assert_eq!(e.mode, Mode::Insert);
        e.feed(k(KeyCode::Esc));
        assert_eq!(e.mode, Mode::Normal);
        // Cursor moved back one.
        assert_eq!(e.cursor, 1);
    }

    #[test]
    fn normal_h_l_movement() {
        let mut e = LineEditor::new();
        for c in "hello".chars() {
            e.feed(k(KeyCode::Char(c)));
        }
        e.feed(k(KeyCode::Esc)); // Normal, cursor at 4 (last char)
        e.feed(k(KeyCode::Char('h')));
        assert_eq!(e.cursor, 3);
        e.feed(k(KeyCode::Char('l')));
        assert_eq!(e.cursor, 4);
    }

    #[test]
    fn normal_0_dollar() {
        let mut e = LineEditor::new();
        for c in "hello".chars() {
            e.feed(k(KeyCode::Char(c)));
        }
        e.feed(k(KeyCode::Esc));
        e.feed(k(KeyCode::Char('0')));
        assert_eq!(e.cursor, 0);
        e.feed(k(KeyCode::Char('$')));
        assert_eq!(e.cursor, 4);
    }

    #[test]
    fn normal_x_deletes() {
        let mut e = LineEditor::new();
        for c in "abc".chars() {
            e.feed(k(KeyCode::Char(c)));
        }
        e.feed(k(KeyCode::Esc)); // cursor on 'c' (idx 2)
        e.feed(k(KeyCode::Char('0'))); // cursor on 'a'
        e.feed(k(KeyCode::Char('x'))); // delete 'a'
        assert_eq!(e.text(), "bc");
    }

    #[test]
    fn normal_i_resumes_insert() {
        let mut e = LineEditor::new();
        for c in "ab".chars() {
            e.feed(k(KeyCode::Char(c)));
        }
        e.feed(k(KeyCode::Esc));
        e.feed(k(KeyCode::Char('i')));
        assert_eq!(e.mode, Mode::Insert);
        e.feed(k(KeyCode::Char('X')));
        assert_eq!(e.text(), "aXb");
    }

    #[test]
    fn normal_a_appends() {
        let mut e = LineEditor::new();
        for c in "ab".chars() {
            e.feed(k(KeyCode::Char(c)));
        }
        e.feed(k(KeyCode::Esc)); // cursor on 'b' (1)
        e.feed(k(KeyCode::Char('0'))); // cursor on 'a'
        e.feed(k(KeyCode::Char('a'))); // Insert after 'a'
        assert_eq!(e.mode, Mode::Insert);
        e.feed(k(KeyCode::Char('X')));
        assert_eq!(e.text(), "aXb");
    }

    #[test]
    fn backspace_on_empty_is_noop() {
        let mut e = LineEditor::new();
        assert_eq!(e.feed(k(KeyCode::Backspace)), EditResult::Continue);
    }

    #[test]
    fn up_down_history() {
        let mut e = LineEditor::new();
        assert_eq!(e.feed(k(KeyCode::Up)), EditResult::HistoryPrev);
        assert_eq!(e.feed(k(KeyCode::Down)), EditResult::HistoryNext);
    }

    #[test]
    fn word_motion_w_b() {
        let mut e = LineEditor::new();
        for c in "hello world foo".chars() {
            e.feed(k(KeyCode::Char(c)));
        }
        e.feed(k(KeyCode::Esc));
        e.feed(k(KeyCode::Char('0'))); // start
        e.feed(k(KeyCode::Char('w'))); // → 'w' of "world"
        assert_eq!(e.cursor, 6);
        e.feed(k(KeyCode::Char('w'))); // → 'f' of "foo"
        assert_eq!(e.cursor, 12);
        e.feed(k(KeyCode::Char('b'))); // → 'w' of "world"
        assert_eq!(e.cursor, 6);
    }

    #[test]
    fn w_treats_punctuation_as_word_boundary() {
        // vim's default `iskeyword`: word chars are alnum + `_`,
        // everything else (`-`, `/`, `.`, etc.) is its own word
        // class. So `foo-bar` has three "words": `foo`, `-`, `bar`.
        let mut e = LineEditor::new();
        for c in "foo-bar".chars() {
            e.feed(k(KeyCode::Char(c)));
        }
        e.feed(k(KeyCode::Esc));
        e.feed(k(KeyCode::Char('0'))); // cursor at 0 ('f')
        e.feed(k(KeyCode::Char('w')));
        assert_eq!(e.cursor, 3, "w from 'foo' should land on '-'");
        e.feed(k(KeyCode::Char('w')));
        assert_eq!(e.cursor, 4, "w from '-' should land on 'b' of bar");
    }

    #[test]
    fn dw_stops_at_punctuation() {
        // The headline bug: `dw` on `foo-bar` from position 0
        // should delete only `foo`, not the whole `foo-bar`.
        let mut e = LineEditor::new();
        for c in "foo-bar".chars() {
            e.feed(k(KeyCode::Char(c)));
        }
        e.feed(k(KeyCode::Esc));
        e.feed(k(KeyCode::Char('0')));
        // dw chord: 'd' enters pending op, 'w' is the motion.
        e.feed(k(KeyCode::Char('d')));
        e.feed(k(KeyCode::Char('w')));
        assert_eq!(e.text(), "-bar");
    }

    #[test]
    fn cw_stops_at_punctuation_and_enters_insert() {
        let mut e = LineEditor::new();
        for c in "foo-bar".chars() {
            e.feed(k(KeyCode::Char(c)));
        }
        e.feed(k(KeyCode::Esc));
        e.feed(k(KeyCode::Char('0')));
        e.feed(k(KeyCode::Char('c')));
        e.feed(k(KeyCode::Char('w')));
        assert_eq!(e.text(), "-bar");
        assert_eq!(e.mode, Mode::Insert);
    }

    // ── `cw` in the `!` prompt (#26) ──────────────────────────────────
    //
    // vi's `cw` on a non-blank changes to the end of the current word (the
    // `ce` special case — trailing whitespace is kept) and ends in Insert
    // mode. On a blank it falls back to the plain `w` motion, so the blank
    // run goes with it. Each case asserts text, mode AND cursor: the cursor
    // is what the next typed character depends on, so a right answer with a
    // wrong cursor still corrupts the command.

    /// `text` in Normal mode with the cursor on index `at`.
    fn normal_at(text: &str, at: usize) -> LineEditor {
        let mut e = LineEditor::new();
        for c in text.chars() {
            e.feed(k(KeyCode::Char(c)));
        }
        e.feed(k(KeyCode::Esc));
        e.cursor = at;
        e
    }

    fn cw(e: &mut LineEditor) {
        e.feed(k(KeyCode::Char('c')));
        e.feed(k(KeyCode::Char('w')));
    }

    fn op(e: &mut LineEditor, operator: char, motion: char) {
        e.feed(k(KeyCode::Char(operator)));
        e.feed(k(KeyCode::Char(motion)));
    }

    /// The mirror of the `cw`-at-end cases, and the half that keeps the clamp:
    /// `d{motion}` stays in NORMAL mode, where the cursor must sit on a
    /// character, so deleting through the buffer end pulls it back to the last
    /// one. Without these, inverting `finish_operator` would leave the Normal
    /// cursor one past the end and no test would notice.
    #[test]
    fn dw_and_de_to_the_buffer_end_keep_the_normal_cursor_on_a_character() {
        for motion in ['w', 'e'] {
            let mut e = normal_at("git commit", 4); // on the `c` of `commit`
            op(&mut e, 'd', motion);
            assert_eq!(e.text(), "git ", "d{motion} text");
            assert_eq!(e.mode, Mode::Normal, "d{motion} must stay in Normal");
            assert_eq!(
                e.cursor,
                3,
                "d{motion} left the Normal cursor off the end of {:?}",
                e.text()
            );
        }
    }

    /// Emptying the buffer entirely is the one case where a Normal-mode cursor
    /// legitimately equals `buf.len()` — there's no character to sit on, so the
    /// clamp must not underflow.
    #[test]
    fn dw_emptying_the_buffer_leaves_the_cursor_at_zero() {
        let mut e = normal_at("hello", 0);
        op(&mut e, 'd', 'w');
        assert_eq!(e.text(), "");
        assert_eq!(e.mode, Mode::Normal);
        assert_eq!(e.cursor, 0);
    }

    #[test]
    fn cw_mid_word_changes_to_word_end() {
        let mut e = normal_at("hello world", 2); // on the first 'l'
        cw(&mut e);
        assert_eq!(e.text(), "he world");
        assert_eq!(e.mode, Mode::Insert);
        assert_eq!(e.cursor, 2);
    }

    #[test]
    fn cw_at_word_start_keeps_the_trailing_space() {
        // The `ce` special case: `world` goes, both separating spaces stay.
        let mut e = normal_at("hello world foo", 6);
        cw(&mut e);
        assert_eq!(e.text(), "hello  foo");
        assert_eq!(e.mode, Mode::Insert);
        assert_eq!(e.cursor, 6);
        e.feed(k(KeyCode::Char('X')));
        assert_eq!(e.text(), "hello X foo");
    }

    #[test]
    fn cw_on_whitespace_run_takes_the_blanks() {
        // Cursor on a blank → no `ce` special case, so the whole blank run
        // goes and the next word is left alone.
        let mut e = normal_at("ls   -la", 2);
        cw(&mut e);
        assert_eq!(e.text(), "ls-la");
        assert_eq!(e.mode, Mode::Insert);
        assert_eq!(e.cursor, 2);
    }

    #[test]
    fn cw_on_empty_buffer_is_a_noop_that_still_enters_insert() {
        let mut e = LineEditor::new();
        e.feed(k(KeyCode::Esc));
        cw(&mut e);
        assert_eq!(e.text(), "");
        assert_eq!(e.mode, Mode::Insert);
        assert_eq!(e.cursor, 0);
    }

    #[test]
    fn cw_on_whole_buffer_clears_it() {
        let mut e = normal_at("hello", 0);
        cw(&mut e);
        assert_eq!(e.text(), "");
        assert_eq!(e.mode, Mode::Insert);
        assert_eq!(e.cursor, 0);
    }

    // The two cases below are the acceptance criteria for #267: a `c{motion}`
    // reaching the buffer end must leave the cursor AT the end, because it
    // finishes in Insert mode where `cursor == buf.len()` is the legal
    // end-of-line column. They were landed `#[ignore]`d with these assertions
    // already vi-correct, and un-ignored by the fix that moved the Normal-mode
    // clamp out of `delete_range` and into `finish_operator`'s `d` half.

    #[test]
    fn cw_on_the_last_word_leaves_the_cursor_at_the_end() {
        // Retyping the final token is the common `!`-prompt edit. The change
        // ends at the buffer end, where Insert mode's cursor legitimately
        // equals `buf.len()` — Normal mode's "cursor sits on a char" clamp
        // must not apply, or the typed text lands before the space.
        // Regression shape: cursor 3 typed `gitX ` instead of `git X`.
        let mut e = normal_at("git commit", 4);
        cw(&mut e);
        assert_eq!(e.text(), "git ");
        assert_eq!(e.mode, Mode::Insert);
        assert_eq!(e.cursor, 4);
        e.feed(k(KeyCode::Char('X')));
        assert_eq!(e.text(), "git X");
    }

    #[test]
    fn cw_on_trailing_whitespace_leaves_the_cursor_at_the_end() {
        // Same end-of-buffer shape, reached through the whitespace branch.
        // Regression shape: cursor 1 typed `lXs` instead of `lsX`.
        let mut e = normal_at("ls  ", 2);
        cw(&mut e);
        assert_eq!(e.text(), "ls");
        assert_eq!(e.mode, Mode::Insert);
        assert_eq!(e.cursor, 2);
        e.feed(k(KeyCode::Char('X')));
        assert_eq!(e.text(), "lsX");
    }

    #[test]
    fn ctrl_w_back_delete_stops_at_punctuation() {
        // Ctrl+W in Insert mode (delete word back) should also
        // respect punctuation boundaries: in `foo-bar` with cursor
        // at end, ^W deletes `bar` only, leaving `foo-`.
        let mut e = LineEditor::new();
        for c in "foo-bar".chars() {
            e.feed(k(KeyCode::Char(c)));
        }
        // cursor at 7 (past end of "bar")
        let ctrl_w = KeyEvent::new(KeyCode::Char('w'), KeyModifiers::CONTROL);
        e.feed(ctrl_w);
        assert_eq!(e.text(), "foo-");
    }

    #[test]
    fn normal_mode_ignores_ctrl_modifier() {
        let ctrl = |c: char| KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL);
        let mut e = LineEditor::new();
        for c in "hello".chars() {
            e.feed(k(KeyCode::Char(c)));
        }
        e.feed(k(KeyCode::Esc)); // → Normal
        assert_eq!(e.mode, Mode::Normal);

        // ^A must NOT be treated as bare `a` (which appends → Insert mode).
        e.feed(ctrl('a'));
        assert_eq!(e.mode, Mode::Normal, "^A must not enter Insert mode");

        // ^D must NOT arm the delete operator: a following motion can't delete.
        e.feed(ctrl('d'));
        e.feed(k(KeyCode::Char('w'))); // would complete `dw` if ^D had armed it
        assert_eq!(e.text(), "hello", "^D must not arm the delete operator");
    }

    /// An editor holding `text`, in Normal mode on its character `at`.
    fn normal_on(text: &str, at: usize) -> LineEditor {
        let mut e = LineEditor::new();
        e.set_content(text);
        e.mode = Mode::Normal;
        e.cursor = at;
        e
    }

    /// Feed each character of `keys`, and return the text, the cursor and the
    /// mode it leaves.
    fn after(e: &mut LineEditor, keys: &str) -> (String, usize, Mode) {
        for c in keys.chars() {
            assert_eq!(e.feed(k(KeyCode::Char(c))), EditResult::Continue);
        }
        (e.text(), e.cursor, e.mode)
    }

    /// `r{char}` (#2054): the character under the cursor, wide or not, becomes
    /// `char`, whatever `char` does as a command, and the cursor stays.
    #[test]
    fn r_replaces_the_character_under_the_cursor() {
        for (text, at, keys, want) in [
            ("gti status", 1, "ri", "gii status"),
            ("ab", 1, "rx", "ax"),
            ("ab", 0, "rr", "rb"),
            ("日本語", 1, "ra", "日a語"),
            ("abc", 1, "r本", "a本c"),
        ] {
            let mut e = normal_on(text, at);
            let left = after(&mut e, keys);
            assert_eq!(left, (want.into(), at, Mode::Normal), "{text:?} {keys}");
        }
        let mut e = normal_on("abc", 0);
        let left = after(&mut e, "rxx");
        assert_eq!(left, ("bc".into(), 0, Mode::Normal), "`r` takes one key");
    }

    /// `Esc` after `r` cancels the `r`, not the prompt, and the next key is a
    /// command again. So does a key that is no character.
    #[test]
    fn r_then_esc_changes_nothing() {
        for cancel in [KeyCode::Esc, KeyCode::Left, KeyCode::Backspace] {
            let mut e = normal_on("abc", 1);
            after(&mut e, "r");
            assert_eq!(e.feed(k(cancel)), EditResult::Continue, "{cancel:?}");
            assert_eq!((e.text(), e.cursor), ("abc".into(), 1), "{cancel:?}");
            assert_eq!(after(&mut e, "x").0, "ac", "{cancel:?}, then `x`");
        }
    }

    /// With nothing to replace, `r` still takes its character: `ri` on an
    /// empty line doesn't go on to `i`.
    #[test]
    fn r_on_an_empty_buffer_does_nothing() {
        let mut e = normal_on("", 0);
        assert_eq!(after(&mut e, "ri"), (String::new(), 0, Mode::Normal));
    }

    #[test]
    fn a_pending_r_does_not_survive_a_buffer_swap() {
        let mut e = normal_on("abc", 0);
        after(&mut e, "r");
        e.set_content_keep_mode("echo hello");
        assert_eq!(after(&mut e, "0"), ("echo hello".into(), 0, Mode::Normal));

        let mut e = normal_on("abc", 0);
        after(&mut e, "r");
        e.set_content("ls");
        e.feed(k(KeyCode::Esc));
        assert_eq!(after(&mut e, "0"), ("ls".into(), 0, Mode::Normal));
    }

    /// `s`: the character under the cursor goes, and what is typed takes its
    /// place, at the end of the line too. On an empty line it is `i`.
    #[test]
    fn s_substitutes_the_character_under_the_cursor() {
        for (text, at, keys, want, cursor) in [
            ("abc", 1, "sxy", "axyc", 3),
            ("abc", 2, "sxy", "abxy", 4),
            ("日本", 1, "sx", "日x", 2),
            ("", 0, "sx", "x", 1),
        ] {
            let mut e = normal_on(text, at);
            let left = after(&mut e, keys);
            assert_eq!(left, (want.into(), cursor, Mode::Insert), "{text:?}");
        }
    }

    /// `~`: the case of the character under the cursor changes and the cursor
    /// moves right, staying on the last character. One with no other case, or
    /// whose other case isn't one character (`ß`), is passed over as it is.
    #[test]
    fn tilde_toggles_case_and_moves_right() {
        for (text, at, keys, want, cursor) in [
            ("aBc", 0, "~", "ABc", 1),
            ("aBc", 0, "~~", "Abc", 2),
            ("aBc", 2, "~", "aBC", 2),
            ("aBc", 2, "~~", "aBc", 2),
            ("-é日ß!", 0, "~~~~~", "-É日ß!", 4),
            ("", 0, "~", "", 0),
        ] {
            let mut e = normal_on(text, at);
            let left = after(&mut e, keys);
            assert_eq!(left, (want.into(), cursor, Mode::Normal), "{text:?} {keys}");
        }
    }
}
