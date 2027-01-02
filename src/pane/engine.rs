//! The terminal-engine seam: what spyc needs from a VT state machine, and
//! nothing about which one it is.
//!
//! Introduced by the engine series (`docs/archive/V2_2_PLAN.md` §8) to swap
//! vt100 for libghostty-vt as one impl rather than a change of six files.
//! libghostty-vt (`engine_ghostty`) is the one engine behind it.
//!
//! ## Why the cell API looks like this
//!
//! Both cell walkers — `pane::widget`'s render and `ui::scrollback`'s span
//! merge — want the same two things per cell and hold neither beyond the
//! immediate push: the text, and a comparable style. So [`TerminalScreen`]
//! offers a `Copy` [`CellStyle`] plus a text call that **appends into a
//! caller-owned buffer**.
//!
//! That shape is not a stylistic preference. A borrowed `&str` per cell works
//! for an engine that stores UTF-8 inline and does not for one that hands back
//! codepoints needing assembly, so a borrowing accessor would quietly commit
//! the seam to the incumbent's storage layout — the thing this module exists to
//! stop. Appending also costs no allocation per cell.
//!
//! A whole row goes through [`TerminalScreen::read_row`] instead, which lends
//! each cell's text for the length of a call: an engine that has to assemble
//! it does so in a buffer of its own.

use super::modes::SharedModes;

/// The rows of history a pane keeps above its screen, the newest.
pub const HISTORY_ROWS: usize = 10_000;

/// A colour in the model spyc's renderer consumes.
///
/// Exactly the three cases `pane::widget` maps onto ratatui. An engine with a
/// richer colour model narrows to this at the seam rather than widening the
/// seam to it.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Color {
    #[default]
    Default,
    Idx(u8),
    Rgb(u8, u8, u8),
}

/// A cell's role in a double-width glyph.
///
/// The two walkers treat continuations differently — the render writes them,
/// the span merge skips them — so the seam has to distinguish a continuation
/// from a genuinely blank cell rather than reporting both as empty.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Wide {
    #[default]
    Narrow,
    /// First half of a double-width glyph; carries the text.
    Head,
    /// Second half; carries no text of its own.
    Tail,
}

/// Everything spyc draws about one cell except its text.
///
/// `Copy` and `PartialEq` on purpose: `ui::scrollback` merges adjacent cells
/// into one span by comparing styles, and that comparison is the hot inner
/// loop of building a scrollback pager.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct CellStyle {
    pub fg: Color,
    pub bg: Color,
    pub bold: bool,
    /// SGR 2. Read since #452 — the engine reported it and the adapter used to
    /// drop it.
    pub dim: bool,
    pub italic: bool,
    pub underline: bool,
    /// SGR 7. Named `reverse` rather than the incumbent's `inverse` because
    /// that is what ratatui and the ECMA-48 text call it.
    pub reverse: bool,
    pub wide: Wide,
}

/// Mouse-reporting mode the child asked for (DECSET 9 / 1000 / 1002 / 1003).
///
/// The gate on forwarding: `None` means the child never opted in, and the
/// escape bytes would land as literal input at its prompt (#170).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum MouseMode {
    #[default]
    None,
    /// DECSET 9 — X10 compatibility, press only.
    Press,
    /// DECSET 1000 — press and release.
    PressRelease,
    /// DECSET 1002 — plus motion while a button is held.
    ButtonMotion,
    /// DECSET 1003 — plus motion with no button held.
    AnyMotion,
}

/// How the child wants mouse events encoded (DECSET 1005 / 1006).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum MouseEncoding {
    /// X10: a single byte per coordinate, offset by 32. Cannot address past
    /// column 223.
    #[default]
    Default,
    /// DECSET 1005 — UTF-8 coordinates.
    Utf8,
    /// DECSET 1006 — SGR. The only one that addresses a wide terminal.
    Sgr,
}

/// What a program says it is doing, in a program status report (OSC 7501).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ProgramState {
    Idle,
    Working,
    Done,
    /// Waiting on the user, for the reason in [`ProgramStatus::blocked_on`].
    Blocked,
    Error,
    /// Remove the record with this id and every record beneath it.
    Clear,
}

/// What a blocked program needs from the user.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum BlockedOn {
    Permission,
    Question,
    Auth,
}

impl BlockedOn {
    /// What the ping and `Space !` say it waits on.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Permission => "permission",
            Self::Question => "a question",
            Self::Auth => "sign-in",
        }
    }
}

/// One program status report (OSC 7501), decoded by the engine.
///
/// Only what spyc acts on: the record's id, its state and kind, and the
/// program's stable name. A report's title and message are untrusted text
/// that nothing in spyc shows, so the seam doesn't carry them.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct ProgramStatus {
    /// The record the report replaces; empty for the program itself, and `/`
    /// nests one record under another (`build/test` under `build`).
    pub id: String,
    pub state: ProgramState,
    /// What the report's kind names, whenever the program gave one, whatever
    /// its state.
    pub blocked_on: Option<BlockedOn>,
    /// A stable name a machine can match, such as `cargo` or `claude-code`.
    pub app: String,
}

/// Something the program running in a pane told the terminal about itself.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum ProgramEvent {
    /// A program status report (OSC 7501).
    Status(ProgramStatus),
    /// The shell started a new prompt (OSC 133), so whatever it ran has ended.
    PromptStart,
}

/// The read surface spyc's renderer and adapters need from a terminal screen.
///
/// `&mut self` on the scrollback pair is not an accident: an engine whose
/// history is reachable only by moving a view offset cannot offer it any other
/// way, and `ui::scrollback` is built around exactly that. An engine that
/// addresses history by coordinate satisfies these trivially.
pub trait TerminalScreen {
    /// `(rows, cols)`.
    fn size(&self) -> (u16, u16);
    /// `(row, col)` of the cursor.
    fn cursor_position(&self) -> (u16, u16);
    /// Child asked to hide the cursor (DECTCEM `?25l`).
    fn hide_cursor(&self) -> bool;
    /// Child is on the xterm alternate screen (`?1049h` / `?47h`).
    fn alternate_screen(&self) -> bool;
    /// Child enabled bracketed paste (DECSET 2004).
    fn bracketed_paste(&self) -> bool;
    /// Child switched cursor keys to application mode (DECCKM `?1h`).
    fn application_cursor(&self) -> bool;
    /// Mouse reporting the child asked for, and in which encoding.
    fn mouse_protocol(&self) -> (MouseMode, MouseEncoding);
    /// Style of one cell, or `None` past the grid edge.
    fn cell_style(&self, row: u16, col: u16) -> Option<CellStyle>;
    /// Append one cell's text to `out`. Returns `false` past the grid edge.
    ///
    /// Appends nothing for a blank cell, so a caller's blank-to-space policy
    /// stays the caller's.
    fn cell_text(&self, row: u16, col: u16, out: &mut String) -> bool;
    /// Hand `cell` each cell of `row` from the left: its column, its style and
    /// its text, empty for a blank one. Nothing for a row past the grid edge.
    ///
    /// For whoever reads whole rows: the screen is gone to once a row and not
    /// for each cell.
    fn read_row(&self, row: u16, cell: impl FnMut(u16, CellStyle, &str));

    /// Visible screen as plain text, one line per row.
    fn contents(&self) -> String;
    /// Plain text from `(start_row, start_col)` up to, not including,
    /// `(end_row, end_col)`: the end column is exclusive.
    ///
    /// Honouring soft wraps is the implementation's job, not the caller's:
    /// `Pane::selection_text` needs a newline at a hard line end and none at a
    /// wrap, and an engine knows which its rows are. The immutable drag snapshot
    /// preserves both the row boundaries and the engine's empty-cell copy policy.
    fn contents_between(
        &self,
        start_row: u16,
        start_col: u16,
        end_row: u16,
        end_col: u16,
    ) -> String;

    /// Whether this visible row continues into the next row without a newline.
    fn row_wrapped(&self, row: u16) -> bool;

    /// Current scrollback view offset in rows.
    fn scrollback(&self) -> usize;
    /// Move the scrollback view. Implementations clamp to the real length, so
    /// asking for `usize::MAX` and reading back is how the length is
    /// discovered.
    fn set_scrollback(&mut self, rows: usize);
}

/// A VT state machine: bytes in, a screen out.
///
/// `Send` because `pane::Pane` hands the parser to a dedicated worker thread
/// and locks it from the render pass. An engine that cannot satisfy this
/// forces the pane to a different threading shape, which is a decision for the
/// implementation swap rather than something to paper over here.
pub trait Engine: Send {
    /// The screen type this engine exposes.
    type Screen: TerminalScreen;

    /// Build an engine at `rows` x `cols` with a scrollback budget in **rows**.
    fn new(rows: u16, cols: u16, scrollback_rows: usize) -> Self
    where
        Self: Sized;
    /// Feed bytes from the child.
    fn process(&mut self, bytes: &[u8]);
    /// The child has a synchronized update open (DEC mode 2026): it is partway
    /// through a redraw it asked to have shown whole.
    fn synchronized_update(&self) -> bool;
    /// Close the child's open synchronized update, for a child that never
    /// closes its own.
    fn end_synchronized_update(&mut self);
    /// Take the replies to the child's queries that `process` produced, for the
    /// caller to write to the child once it no longer holds the engine.
    fn take_replies(&mut self) -> Vec<u8>;
    /// The kitty keyboard flags the program pushed on the current screen, `0`
    /// while it has asked for none (#1176).
    fn kitty_keyboard_flags(&self) -> u8;
    /// Whether the program asked for modified keys, xterm's `modifyOtherKeys`
    /// mode 2.
    fn modify_other_keys(&self) -> bool;
    /// `key` encoded by the kitty keyboard protocol, with the flags and modes
    /// in force; `None` for a key the engine has no name for.
    fn encode_kitty_key(&self, key: crossterm::event::KeyEvent) -> Option<Vec<u8>>;
    /// Pop every kitty keyboard flag on the current screen, for a program
    /// that ended without popping its own.
    fn end_kitty_keyboard(&mut self);
    /// Take what the program said about itself while `process` ran, oldest
    /// first.
    fn take_program_events(&mut self) -> Vec<ProgramEvent>;
    /// The modes as published at the end of the last change to them, each
    /// change publishing its own before the engine's lock is let go: for a
    /// reader that mustn't wait for it ([`super::modes`]).
    fn modes(&self) -> &SharedModes;
    /// Publish in `modes` from now on, starting with the modes as they are:
    /// an engine put in another's place answers its readers.
    fn publish_in(&mut self, modes: SharedModes);
    fn screen(&self) -> &Self::Screen;
    fn screen_mut(&mut self) -> &mut Self::Screen;
}

/// The seam's contract, as tests, generic over the engine behind it.
///
/// Every engine that claims to satisfy [`Engine`] runs these, so a candidate
/// engine is judged against the same contract the current one meets. What the
/// current engine does beyond the contract is pinned in its own tests
/// (`engine_ghostty::issue_34_engine_defects`), not here.
#[cfg(test)]
pub mod conformance {
    use super::{Color, Engine, MouseEncoding, MouseMode, TerminalScreen, Wide};

    /// Attributes, colours and wide-glyph roles reach the seam intact.
    pub fn reports_what_the_engine_holds<E: Engine>() {
        // SGR 1 and SGR 2 are the SAME intensity channel — "increased" and
        // "decreased" — so a cell cannot be both, and setting one replaces the
        // other. They get separate cells here rather than one combined run,
        // which an earlier version of this test got wrong.
        let mut e = E::new(2, 12, 0);
        e.process("\x1b[1;3;4;7;31;42mX\x1b[0m\x1b[2mD\x1b[0m\u{3042}".as_bytes());
        let screen = e.screen();

        let styled = screen.cell_style(0, 0).expect("cell 0,0");
        assert!(styled.bold, "SGR 1");
        assert!(styled.italic, "SGR 3");
        assert!(styled.underline, "SGR 4");
        assert!(styled.reverse, "SGR 7");
        assert_eq!(styled.fg, Color::Idx(1), "SGR 31");
        assert_eq!(styled.bg, Color::Idx(2), "SGR 42");
        assert!(
            !styled.dim,
            "SGR 1 and SGR 2 share a channel; this cell asked for bold"
        );

        let dimmed = screen.cell_style(0, 1).expect("cell 0,1");
        assert!(
            dimmed.dim,
            "SGR 2 — dropped by the adapter before #452, and the seam must not re-drop it"
        );
        assert!(!dimmed.bold, "and dim is not bold");

        // The wide pair: head carries the glyph, tail carries nothing.
        let head = screen.cell_style(0, 2).expect("cell 0,2");
        let tail = screen.cell_style(0, 3).expect("cell 0,3");
        assert_eq!(head.wide, Wide::Head);
        assert_eq!(tail.wide, Wide::Tail);

        let mut text = String::new();
        assert!(screen.cell_text(0, 2, &mut text));
        assert_eq!(text, "\u{3042}", "the head carries the glyph");
        text.clear();
        assert!(screen.cell_text(0, 3, &mut text));
        assert!(text.is_empty(), "the tail carries no text of its own");
    }

    /// Past the grid edge both cell accessors report absence rather than
    /// inventing a blank — the distinction `line_from_visible_row` breaks on.
    pub fn past_the_edge_is_absence_not_blankness<E: Engine>() {
        let e = E::new(2, 4, 0);
        let s = e.screen();
        assert!(s.cell_style(0, 4).is_none());
        let mut t = String::from("kept");
        assert!(!s.cell_text(0, 4, &mut t));
        assert_eq!(t, "kept", "a failed read must not disturb the buffer");
    }

    /// A row read whole is the row read cell by cell.
    pub fn a_row_reads_as_its_cells_do<E: Engine>() {
        let mut e = E::new(3, 9, 0);
        e.process("\x1b[31mab\x1b[42m\u{3042}e\u{301}\x1b[K\r\n\r\nx".as_bytes());
        let s = e.screen();
        for row in 0..4 {
            let mut whole = Vec::new();
            s.read_row(row, |col, style, text| {
                whole.push((col, style, text.to_owned()));
            });
            let cells: Vec<_> = (0..9)
                .filter_map(|col| {
                    let mut text = String::new();
                    s.cell_text(row, col, &mut text);
                    Some((col, s.cell_style(row, col)?, text))
                })
                .collect();
            assert_eq!(whole, cells, "row {row}");
            assert_eq!(whole.len(), if row < 3 { 9 } else { 0 });
        }
    }

    /// Mouse mode and encoding round-trip through the model enums, since these
    /// gate whether spyc forwards mouse bytes at all (#170).
    pub fn mouse_protocol_maps_through_the_model_enums<E: Engine>() {
        let mut e = E::new(2, 8, 0);
        assert_eq!(
            e.screen().mouse_protocol(),
            (MouseMode::None, MouseEncoding::Default),
            "a child that never asked must report None, or spyc forwards bytes it shouldn't"
        );
        e.process(b"\x1b[?1002h\x1b[?1006h");
        assert_eq!(
            e.screen().mouse_protocol(),
            (MouseMode::ButtonMotion, MouseEncoding::Sgr)
        );
    }

    /// `set_scrollback` clamps, which is how the adapter discovers the real
    /// length. Pinned because the whole scrollback walk depends on it.
    pub fn set_scrollback_clamps_to_the_real_length<E: Engine>() {
        let mut e = E::new(2, 8, 100);
        for _ in 0..20 {
            e.process(b"line\r\n");
        }
        let s = e.screen_mut();
        s.set_scrollback(usize::MAX);
        let len = s.scrollback();
        assert!(len > 0 && len < usize::MAX, "clamped to {len}");
    }

    /// `contents_between` stops before its end column. A copy widens a
    /// selection's inclusive end by one for that, so an engine that included
    /// the column would copy one cell too many.
    pub fn contents_between_stops_before_its_end_column<E: Engine>() {
        let mut e = E::new(2, 8, 0);
        e.process(b"abcdef\r\nghij");
        let s = e.screen();
        assert_eq!(s.contents_between(0, 0, 0, 3), "abc", "within a row");
        // Engines differ on trailing blanks, which a copy trims anyway.
        let across: Vec<_> = s
            .contents_between(0, 4, 1, 2)
            .lines()
            .map(str::trim_end)
            .map(str::to_owned)
            .collect();
        assert_eq!(across, ["ef", "gh"], "across a hard line end");
    }

    /// The modes the pane branches on before forwarding anything.
    pub fn reports_the_modes_the_pane_branches_on<E: Engine>() {
        let mut e = E::new(4, 20, 0);
        assert!(!e.screen().bracketed_paste());
        assert!(!e.screen().application_cursor());
        assert!(!e.screen().alternate_screen());
        e.process(b"\x1b[?2004h\x1b[?1h");
        assert!(e.screen().bracketed_paste(), "DECSET 2004");
        assert!(e.screen().application_cursor(), "DECCKM");
        let mut alt = E::new(4, 20, 0);
        alt.process(b"\x1b[?1049h");
        assert!(alt.screen().alternate_screen(), "?1049h");
    }
}
