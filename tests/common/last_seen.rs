//! What a test saw of a spyc it drives, for a hang guard's message (owner
//! ruling 90): the whole screen its terminal shows, row by row, and the last
//! lines of its debug log, beside the last bytes it wrote.
//!
//! The last bytes alone can mislead: a frame writes only the cells that
//! changed, so a line that still shows may have been drawn long before
//! them, and the bytes that end the stream may be a row repainted blank.
//! [`screen`] replays the whole stream onto a grid, as a terminal would,
//! and says what each row shows.
//!
//! A spyc keeps a debug log only when the test gives it `SPYC_DEBUG`, and it
//! says where on its terminal as it starts (`spyc: debug log → PATH`), before
//! it takes the screen: [`debug_log_tail`] reads that line, so the log is
//! this spyc's own, never a neighbour's in the same state directory. Two
//! spycs started in the same second share one file. A harness clears the
//! environment and doesn't pass the test run's own `SPYC_DEBUG` on: cases
//! that read "the one spyc's log" they turn on would read the others' too.
//!
//! Include it with `#[path = "common/last_seen.rs"] mod last_seen;` beside
//! the test crate's root.
#![allow(dead_code)]

use std::fmt::Write as _;

/// How many of the debug log's last lines a dump shows.
pub const LOG_LINES: usize = 40;

/// How many of the terminal's last bytes a dump shows.
pub const TAIL_BYTES: usize = 2000;

/// The line a spyc writes to its terminal, as it starts, naming its debug log.
const DEBUG_LOG_SAID: &str = "spyc: debug log → ";

/// Everything a hang guard shows of a spyc whose terminal, `rows` by
/// `cols`, was sent `bytes`: the last of them, the whole screen, and the
/// tail of its debug log.
pub fn dump(bytes: &[u8], rows: usize, cols: usize) -> String {
    let text = String::from_utf8_lossy(bytes);
    format!(
        "the terminal last showed:\n{:?}\n{}",
        tail(&text),
        screen_and_log(bytes, rows, cols)
    )
}

/// [`dump`] without the last bytes, for a wait that shows them its own way.
pub fn screen_and_log(bytes: &[u8], rows: usize, cols: usize) -> String {
    format!(
        "{}\n{}",
        screen(bytes, rows, cols),
        debug_log_tail(&String::from_utf8_lossy(bytes), LOG_LINES)
    )
}

/// The last [`TAIL_BYTES`] or so of `text`, cut at a character's start.
pub fn tail(text: &str) -> &str {
    let at = text.len().saturating_sub(TAIL_BYTES);
    let at = (at..text.len())
        .find(|&i| text.is_char_boundary(i))
        .unwrap_or(0);
    &text[at..]
}

/// The screen a terminal `rows` by `cols` shows once it has been sent
/// `bytes`, each row numbered from 1, its trailing blanks cut.
pub fn screen(bytes: &[u8], rows: usize, cols: usize) -> String {
    let mut term = Grid::new(rows, cols);
    term.feed(&String::from_utf8_lossy(bytes));
    let mut out = format!(
        "the whole screen ({rows} rows by {cols}, the {} one), row by row:",
        if term.alternate { "alternate" } else { "main" }
    );
    for (n, row) in term.cells().iter().enumerate() {
        // A wide character's second cell holds `\0`.
        let line: String = row.iter().filter(|&&c| c != '\0').collect();
        let _ = write!(out, "\n{:>3} |{}", n + 1, line.trim_end());
    }
    out
}

/// The last `lines` lines of the debug log a spyc named on its terminal,
/// whose output is `text`; or why there are none.
pub fn debug_log_tail(text: &str, lines: usize) -> String {
    let Some(at) = text.rfind(DEBUG_LOG_SAID) else {
        return "its debug log: none named on its terminal (a spyc names it as it \
                starts, when the test gives it `SPYC_DEBUG`; a terminal attached \
                later doesn't see that)"
            .to_string();
    };
    let rest = &text[at + DEBUG_LOG_SAID.len()..];
    let path = rest.lines().next().unwrap_or("").trim_end_matches('\r');
    match std::fs::read_to_string(path) {
        Ok(log) => {
            let all: Vec<&str> = log.lines().collect();
            let last = &all[all.len().saturating_sub(lines)..];
            format!(
                "its debug log {path}, its last {} of {} lines:\n{}",
                last.len(),
                all.len(),
                last.join("\n")
            )
        }
        Err(e) => format!("its debug log {path}: unread ({e})"),
    }
}

/// A terminal's two screens, enough of one to replay what spyc draws:
/// printing, cursor moves, erases, scrolling and the alternate screen.
/// Colours and other attributes are dropped.
struct Grid {
    rows: usize,
    cols: usize,
    main: Vec<Vec<char>>,
    alt: Vec<Vec<char>>,
    alternate: bool,
    row: usize,
    col: usize,
    saved: (usize, usize),
    /// The scroll region's top and bottom rows, inclusive.
    top: usize,
    bottom: usize,
}

impl Grid {
    fn new(rows: usize, cols: usize) -> Self {
        let rows = rows.max(1);
        let cols = cols.max(1);
        Self {
            rows,
            cols,
            main: vec![vec![' '; cols]; rows],
            alt: vec![vec![' '; cols]; rows],
            alternate: false,
            row: 0,
            col: 0,
            saved: (0, 0),
            top: 0,
            bottom: rows - 1,
        }
    }

    fn cells(&self) -> &Vec<Vec<char>> {
        if self.alternate {
            &self.alt
        } else {
            &self.main
        }
    }

    fn cells_mut(&mut self) -> &mut Vec<Vec<char>> {
        if self.alternate {
            &mut self.alt
        } else {
            &mut self.main
        }
    }

    fn feed(&mut self, text: &str) {
        let mut chars = text.chars();
        while let Some(c) = chars.next() {
            match c {
                '\x1b' => match chars.next() {
                    Some('[') => {
                        let mut params = String::new();
                        let mut last = None;
                        for c in chars.by_ref() {
                            if ('@'..='~').contains(&c) {
                                last = Some(c);
                                break;
                            }
                            params.push(c);
                        }
                        if let Some(last) = last {
                            self.csi(&params, last);
                        }
                    }
                    // OSC, DCS, APC, PM, SOS: a string to its terminator.
                    Some(']' | 'P' | '_' | '^' | 'X') => {
                        let mut esc = false;
                        for c in chars.by_ref() {
                            if c == '\x07' || (esc && c == '\\') {
                                break;
                            }
                            esc = c == '\x1b';
                        }
                    }
                    Some('(' | ')' | '*' | '+' | '#' | '%') => {
                        chars.next();
                    }
                    Some('7') => self.saved = (self.row, self.col.min(self.cols - 1)),
                    Some('8') => (self.row, self.col) = self.saved,
                    Some('D') => self.line_feed(),
                    Some('E') => {
                        self.col = 0;
                        self.line_feed();
                    }
                    Some('M') => self.reverse_feed(),
                    Some('c') => *self = Self::new(self.rows, self.cols),
                    _ => {}
                },
                '\r' => self.col = 0,
                '\n' | '\x0b' | '\x0c' => self.line_feed(),
                '\x08' => self.col = self.col.min(self.cols - 1).saturating_sub(1),
                '\t' => self.col = ((self.col / 8 + 1) * 8).min(self.cols - 1),
                c if c.is_control() => {}
                c => self.print(c),
            }
        }
    }

    fn print(&mut self, c: char) {
        let width = unicode_width::UnicodeWidthChar::width(c).unwrap_or(1);
        if width == 0 {
            return;
        }
        if self.col + width > self.cols {
            self.col = 0;
            self.line_feed();
        }
        let (row, col) = (self.row, self.col);
        let cells = self.cells_mut();
        cells[row][col] = c;
        for w in 1..width {
            if let Some(cell) = cells[row].get_mut(col + w) {
                *cell = '\0';
            }
        }
        // Past the last column, the cursor waits there: only a next
        // character wraps it, so a full last row doesn't scroll away.
        self.col += width;
    }

    fn line_feed(&mut self) {
        if self.row == self.bottom {
            let (top, bottom, cols) = (self.top, self.bottom, self.cols);
            let cells = self.cells_mut();
            cells.remove(top);
            cells.insert(bottom, vec![' '; cols]);
        } else if self.row + 1 < self.rows {
            self.row += 1;
        }
    }

    fn reverse_feed(&mut self) {
        if self.row == self.top {
            let (top, bottom, cols) = (self.top, self.bottom, self.cols);
            let cells = self.cells_mut();
            cells.remove(bottom);
            cells.insert(top, vec![' '; cols]);
        } else {
            self.row = self.row.saturating_sub(1);
        }
    }

    fn csi(&mut self, params: &str, last: char) {
        let private = params.starts_with(['?', '>', '<', '=']);
        let digits = params.trim_start_matches(['?', '>', '<', '=']);
        let n: Vec<usize> = digits
            .split(';')
            .map(|p| p.split(':').next().unwrap_or("").parse().unwrap_or(0))
            .collect();
        let arg = |i: usize| n.get(i).copied().unwrap_or(0);
        let count = |i: usize| arg(i).max(1);
        let (rows, cols) = (self.rows, self.cols);
        // The cursor's column, a wrap still pending or not: a sequence that
        // neither moves nor erases leaves the wrap pending.
        let at = self.col.min(cols - 1);
        let row = self.row;
        match (private, last) {
            (true, 'h' | 'l') => {
                if n.iter().any(|&m| matches!(m, 1049 | 1047 | 47)) {
                    let on = last == 'h';
                    if on && !self.alternate {
                        self.saved = (row, at);
                        self.alt = vec![vec![' '; cols]; rows];
                    }
                    if !on && self.alternate {
                        (self.row, self.col) = self.saved;
                    }
                    self.alternate = on;
                }
            }
            (false, 'H' | 'f') => {
                self.row = (count(0) - 1).min(rows - 1);
                self.col = (count(1) - 1).min(cols - 1);
            }
            (false, 'A') => self.row = row.saturating_sub(count(0)),
            (false, 'B' | 'e') => self.row = (row + count(0)).min(rows - 1),
            (false, 'C' | 'a') => self.col = (at + count(0)).min(cols - 1),
            (false, 'D') => self.col = at.saturating_sub(count(0)),
            (false, 'E') => {
                self.row = (row + count(0)).min(rows - 1);
                self.col = 0;
            }
            (false, 'F') => {
                self.row = row.saturating_sub(count(0));
                self.col = 0;
            }
            (false, 'G' | '`') => self.col = (count(0) - 1).min(cols - 1),
            (false, 'd') => self.row = (count(0) - 1).min(rows - 1),
            (false, 'J') => {
                let cells = self.cells_mut();
                match arg(0) {
                    0 => {
                        cells[row][at..].fill(' ');
                        cells[row + 1..].iter_mut().for_each(|r| r.fill(' '));
                    }
                    1 => {
                        cells[..row].iter_mut().for_each(|r| r.fill(' '));
                        cells[row][..=at].fill(' ');
                    }
                    _ => cells.iter_mut().for_each(|r| r.fill(' ')),
                }
                self.col = at;
            }
            (false, 'K') => {
                let line = &mut self.cells_mut()[row];
                match arg(0) {
                    0 => line[at..].fill(' '),
                    1 => line[..=at].fill(' '),
                    _ => line.fill(' '),
                }
                self.col = at;
            }
            (false, 'X') => {
                let end = (at + count(0)).min(cols);
                self.cells_mut()[row][at..end].fill(' ');
                self.col = at;
            }
            (false, 'P') => {
                let line = &mut self.cells_mut()[row];
                let k = count(0).min(cols - at);
                line.drain(at..at + k);
                line.resize(cols, ' ');
                self.col = at;
            }
            (false, '@') => {
                let line = &mut self.cells_mut()[row];
                for _ in 0..count(0).min(cols - at) {
                    line.insert(at, ' ');
                }
                line.truncate(cols);
                self.col = at;
            }
            (false, 'L' | 'M') if (self.top..=self.bottom).contains(&row) => {
                let bottom = self.bottom;
                let k = count(0).min(bottom - row + 1);
                let cells = self.cells_mut();
                for _ in 0..k {
                    if last == 'L' {
                        cells.remove(bottom);
                        cells.insert(row, vec![' '; cols]);
                    } else {
                        cells.remove(row);
                        cells.insert(bottom, vec![' '; cols]);
                    }
                }
            }
            (false, 'S' | 'T') => {
                for _ in 0..count(0) {
                    let (top, bottom) = (self.top, self.bottom);
                    let cells = self.cells_mut();
                    if last == 'S' {
                        cells.remove(top);
                        cells.insert(bottom, vec![' '; cols]);
                    } else {
                        cells.remove(bottom);
                        cells.insert(top, vec![' '; cols]);
                    }
                }
            }
            (false, 'r') => {
                let top = count(0) - 1;
                let bottom = if arg(1) == 0 { rows } else { arg(1) }.min(rows) - 1;
                if top < bottom {
                    (self.top, self.bottom) = (top, bottom);
                    (self.row, self.col) = (0, 0);
                }
            }
            (false, 's') if digits.is_empty() => self.saved = (row, at),
            (false, 'u') => (self.row, self.col) = self.saved,
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A row a frame repainted blank shows blank, and a row drawn before the
    /// last bytes still shows: what the last bytes alone can't tell.
    #[test]
    fn the_screen_shows_every_row_as_it_stands() {
        let bytes = b"\x1b[?1049h\x1b[2J\x1b[9;1Hcan't detach: a tab is starting\
                      \x1b[3;5Hold line\x1b[3;1H\x1b[K\x1b[30;1Hstatus";
        let shown = screen(bytes, 30, 40);
        let lines: Vec<&str> = shown.lines().collect();
        assert_eq!(lines.len(), 31, "{shown}");
        assert_eq!(lines[3], "  3 |", "{shown}");
        assert_eq!(lines[9], "  9 |can't detach: a tab is starting", "{shown}");
        assert_eq!(lines[30], " 30 |status", "{shown}");
    }

    /// A full row stays where it was drawn, a colour change after it too,
    /// and only a next character goes on to the next row.
    #[test]
    fn a_full_row_wraps_only_at_the_next_character() {
        let shown = screen(b"\x1b[3;1Habcde\x1b[0m", 3, 5);
        assert_eq!(shown.lines().nth(3), Some("  3 |abcde"), "{shown}");
        let shown = screen(b"\x1b[1;1Habcde\x1b[0mf", 3, 5);
        assert_eq!(shown.lines().nth(1), Some("  1 |abcde"), "{shown}");
        assert_eq!(shown.lines().nth(2), Some("  2 |f"), "{shown}");
    }

    /// The debug log named on the terminal is the one read, its last lines.
    #[test]
    fn the_debug_log_named_on_the_terminal_is_tailed() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("spyc-debug-1.log");
        let lines: Vec<String> = (1..=50).map(|i| format!("line {i}")).collect();
        std::fs::write(&log, lines.join("\n")).unwrap();
        let said = format!("spyc: debug log → {}\r\n\x1b[?1049h", log.display());
        let tail = debug_log_tail(&said, 3);
        assert!(tail.ends_with("line 48\nline 49\nline 50"), "{tail}");
        assert!(
            !tail.contains("line 47"),
            "more than the last 3 lines: {tail}"
        );
        assert!(debug_log_tail("no log named", 3).contains("none named"));
    }
}
