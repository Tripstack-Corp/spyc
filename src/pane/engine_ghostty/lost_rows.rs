//! Whether the history has lost its oldest rows to ghostty's limits (#2683).
//!
//! Its length doesn't tell: ghostty lets go of a page of rows at a time, and a
//! wide pane comes to the byte limit thousands of rows before the row limit. So
//! the oldest row is tracked, and a tracked row that is gone says so.

use spyc_vt_sys::ffi;

use super::{GhosttyPointTag, GhosttyScreen, point};
use crate::pane::engine::TerminalScreen;

/// The oldest row of the primary screen, and whether rows before it are gone.
pub(super) struct OldestRow {
    /// Null until a row is tracked.
    row: ffi::GhosttyTrackedGridRef,
    lost: bool,
}

impl OldestRow {
    pub(super) const fn new() -> Self {
        Self {
            row: std::ptr::null_mut(),
            lost: false,
        }
    }
}

impl Drop for OldestRow {
    fn drop(&mut self) {
        // SAFETY: freed once. It may be null, or outlive its terminal.
        unsafe { ffi::ghostty_tracked_grid_ref_free(self.row) };
    }
}

impl GhosttyScreen {
    /// Look whether the oldest row is still there: after whatever may have moved
    /// or dropped rows.
    pub(super) fn note_lost_rows(&mut self) {
        // That screen has no history, and the primary's waits behind it.
        if self.alternate_screen() {
            return;
        }
        let history = self.history_rows_raw();
        // SAFETY: the row is null or a live handle of ours.
        let there = unsafe { ffi::ghostty_tracked_grid_ref_has_value(self.oldest.row) };
        if history == 0 {
            // There is none, or the program cleared it.
            self.oldest.lost = false;
        } else if !there && !self.oldest.row.is_null() && history >= self.budget / 10 {
            // A short one lost the row to the program, which erased it.
            self.oldest.lost = true;
        }
        if !there {
            self.track_oldest_row();
        }
    }

    /// Track the primary screen's first row, which has to be the one showing.
    fn track_oldest_row(&mut self) {
        let first = point(GhosttyPointTag::GHOSTTY_POINT_TAG_SCREEN, 0, 0);
        // SAFETY: `t` is live, and made the row if it isn't null: `new` and
        // `restore_snapshot` begin with a null one. The slot is writable. A call
        // that fails leaves the row null or without a value, to be tried again.
        unsafe {
            if self.oldest.row.is_null() {
                ffi::ghostty_terminal_grid_ref_track(self.t, first, &raw mut self.oldest.row);
            } else {
                ffi::ghostty_tracked_grid_ref_set(self.oldest.row, self.t, first);
            }
        }
    }

    /// Whether rows older than the history's first are gone, by ghostty's limits
    /// or by this screen's own. A terminal taken from a snapshot doesn't know
    /// until it loses more.
    pub fn has_lost_rows(&self) -> bool {
        self.oldest.lost || self.history_rows_raw() > self.budget
    }
}

#[cfg(test)]
mod tests {
    use crate::pane::PaneEngine;
    use crate::pane::engine::{Engine as _, HISTORY_ROWS, TerminalScreen as _};

    const ROWS: u16 = 24;

    /// An engine given `lines` short lines, one at a time, each row counted.
    fn given(cols: u16, lines: usize) -> PaneEngine {
        let mut engine = PaneEngine::new(ROWS, cols, HISTORY_ROWS);
        for i in 0..lines {
            engine.process(format!("line {i}\r\n").as_bytes());
            let rows = engine.screen().history_rows() + usize::from(ROWS);
            let lost = rows < (i + 2).max(usize::from(ROWS));
            let says = engine.screen().has_lost_rows();
            assert_eq!(says, lost, "{cols} columns, {i}: {rows} rows");
        }
        engine
    }

    #[test]
    fn a_history_knows_when_it_has_lost_its_oldest_rows() {
        for cols in [20, 80, 200] {
            let engine = given(cols, HISTORY_ROWS + 2_500);
            assert!(engine.screen().has_lost_rows(), "{cols} columns");
        }
    }

    /// So it does when they all come at once, and behind a full-screen program.
    #[test]
    fn it_knows_of_rows_lost_in_one_write() {
        let lines = "line\r\n".repeat(HISTORY_ROWS * 2);
        let mut engine = PaneEngine::new(ROWS, 80, HISTORY_ROWS);
        engine.process(lines.as_bytes());
        assert!(engine.screen().has_lost_rows());

        let mut engine = PaneEngine::new(ROWS, 80, HISTORY_ROWS);
        engine.process(format!("{lines}\x1b[?1049h").as_bytes());
        engine.process(b"\x1b[2J\x1b[?1049l");
        assert!(engine.screen().has_lost_rows());
    }

    /// What the program erases isn't lost to a limit, and a history begun after
    /// that is whole.
    #[test]
    fn a_cleared_history_has_lost_nothing() {
        for clear in ["\x1b[H\x1b[2J\x1b[3J", "\x1bc"] {
            for lines in [100, HISTORY_ROWS + 2_500] {
                let mut engine = given(80, lines);
                engine.process(clear.as_bytes());
                engine.process("after\r\n".repeat(50).as_bytes());
                assert!(!engine.screen().has_lost_rows(), "{clear:?} of {lines}");
            }
        }
    }

    /// Rows erased, deleted or scrolled at the top before there is a history are
    /// none of it, and a new size drops none of a short one.
    #[test]
    fn a_short_history_has_lost_nothing() {
        let mut engine = given(80, 10);
        engine.process(b"\x1b[H\x1b[2J\x1b[H\x1b[3M\x1b[H\x1b[1;5r\x1b[5;1H\n\n\n\x1b[r");
        engine.process("after\r\n".repeat(50).as_bytes());
        assert!(!engine.screen().has_lost_rows());
        for (rows, cols) in [(24, 30), (50, 200), (5, 80)] {
            engine.screen_mut().set_size(rows, cols);
            assert!(!engine.screen().has_lost_rows(), "{rows} by {cols}");
        }
    }

    /// A terminal from a snapshot is another one: it tracks its own oldest row.
    #[test]
    fn one_from_a_snapshot_knows_once_it_loses_more() {
        let blob = given(80, HISTORY_ROWS - 100).encode_snapshot().unwrap();
        let mut engine = given(80, 5);
        assert!(engine.restore_snapshot(&blob));
        assert!(!engine.screen().has_lost_rows());
        engine.process("more\r\n".repeat(2_500).as_bytes());
        assert!(engine.screen().has_lost_rows());
    }

    /// What the program clears in the middle of a write is no row lost to a limit,
    /// however much it prints after that.
    #[test]
    fn a_history_cleared_within_a_write_has_lost_nothing() {
        for clear in ["\x1b[3J", "\x1b[H\x1b[2J\x1b[3J", "\x1bc"] {
            for before in [100, HISTORY_ROWS + 2_500] {
                for after in [50, 3_000] {
                    let mut engine = PaneEngine::new(ROWS, 80, HISTORY_ROWS);
                    engine.process("before\r\n".repeat(before).as_bytes());
                    engine.process(format!("{clear}{}", "after\r\n".repeat(after)).as_bytes());
                    let says = engine.screen().has_lost_rows();
                    assert!(!says, "{clear:?} of {before}, then {after}");
                }
            }
        }
    }

    /// Numbers in a fixed order for each seed (xorshift).
    struct Dice(u64);

    impl Dice {
        fn below(&mut self, n: usize) -> usize {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            usize::try_from(self.0 >> 33).unwrap() % n
        }
    }

    /// The number on the oldest row that can be shown, if there is one.
    fn oldest_number(engine: &mut PaneEngine) -> Option<usize> {
        engine.screen_mut().set_scrollback(usize::MAX);
        let shown = engine.screen().contents();
        engine.screen_mut().set_scrollback(0);
        shown.lines().next()?.trim().parse().ok()
    }

    /// Against a plain count of the lines: a history has lost rows when its oldest
    /// isn't the first line printed since the last clear. Lines, clears and
    /// full-screen programs in any order within a write, new sizes between them.
    #[test]
    fn it_agrees_with_a_count_of_the_lines() {
        let (mut lost, mut whole) = (0, 0);
        for seed in 1..=40 {
            let mut dice = Dice(seed * 0x9e37_79b9);
            let mut engine = PaneEngine::new(ROWS, 80, HISTORY_ROWS);
            let (mut next, mut first) = (1_usize, 1_usize);
            let mut did = Vec::new();
            for _ in 0..10 {
                let mut write = String::new();
                for _ in 0..=dice.below(4) {
                    match dice.below(8) {
                        0 | 1 => {
                            let clears = ["\x1b[H\x1b[2J\x1b[3J", "\x1bc"];
                            write.push_str(clears[dice.below(2)]);
                            first = next;
                            did.push("clear".to_owned());
                        }
                        2 => {
                            let drawn = "drawn\r\n".repeat(dice.below(200));
                            write += &["\x1b[?1049h\x1b[2J", &drawn, "\x1b[?1049l"].concat();
                            did.push("full screen".to_owned());
                        }
                        kind => {
                            let most = if kind == 3 { 13_000 } else { 2_500 };
                            let lines = 1 + dice.below(most);
                            for n in next..next + lines {
                                write += &n.to_string();
                                write += "\r\n";
                            }
                            next += lines;
                            did.push(format!("{lines} lines"));
                        }
                    }
                }
                engine.process(write.as_bytes());
                did.push("written".to_owned());
                if dice.below(3) == 0 {
                    let rows = 5 + u16::try_from(dice.below(60)).unwrap();
                    let cols = 20 + u16::try_from(dice.below(240)).unwrap();
                    engine.screen_mut().set_size(rows, cols);
                    did.push(format!("{rows} by {cols}"));
                }
                let oldest = oldest_number(&mut engine);
                if next > first {
                    assert!(oldest.is_some(), "seed {seed}: {did:?}");
                }
                let is_lost = oldest.is_some_and(|n| n != first);
                let says = engine.screen().has_lost_rows();
                let told = format!("seed {seed}: {oldest:?}, not {first}, after {did:?}");
                assert_eq!(says, is_lost, "{told}");
                if is_lost { lost += 1 } else { whole += 1 }
            }
        }
        assert!(lost > 20 && whole > 20, "{lost} lost, {whole} whole");
    }
}
