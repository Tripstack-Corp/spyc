//! What the `Esc` guard (`app::esc_guard`) asks of a tab: the mode of Claude
//! Code's vim prompt and whether its turn runs, each past the point where the
//! report that says so falls behind.

use super::{AgentActivity, TabInfo};
use crate::agent::claude_statusline::{Statusline, VimMode};
use crate::state::sessions::AgentKind;

/// What spyc knows that the tab's reports don't say. Never saved.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct EscWatch {
    /// An `Esc` left INSERT mode, and since then the tab was sent nothing but
    /// `Esc` and no statusline reported another mode.
    left_insert: bool,
    /// The turn's `working` report ran out, not the turn: nothing has been
    /// reported and no interrupt sent since.
    outlasted: bool,
}

impl EscWatch {
    /// The tab was sent an interrupt.
    pub const fn interrupted(&mut self) {
        self.outlasted = false;
    }

    /// A report landed, which speaks for the turn again.
    pub(super) const fn reported(&mut self) {
        self.outlasted = false;
    }

    /// The `working` report of an open turn ran out.
    pub(super) const fn report_ran_out(&mut self) {
        self.outlasted = true;
    }
}

impl TabInfo {
    /// The mode of the tab's vim prompt: its newest statusline's, but NORMAL
    /// from the `Esc` that left INSERT mode on, though a statusline that was
    /// under way still says INSERT.
    pub fn vim_mode(&self) -> Option<VimMode> {
        let mode = self.statusline.as_ref()?.0.vim_mode?;
        Some(match mode {
            VimMode::Insert if self.esc.left_insert => VimMode::Normal,
            mode => mode,
        })
    }

    /// Whether an `Esc` now only takes the prompt out of INSERT mode: a
    /// question on the screen would take it first.
    pub fn esc_leaves_insert(&self) -> bool {
        self.agent().kind() == AgentKind::Claude
            && self.activity != AgentActivity::Blocked
            && self.vim_mode() == Some(VimMode::Insert)
    }

    /// The tab was sent input: one `Esc` byte alone, or anything else, which
    /// may have gone back to INSERT mode.
    pub fn follow_prompt(&mut self, lone_esc: bool) {
        self.esc.left_insert = lone_esc && (self.esc.left_insert || self.esc_leaves_insert());
    }

    /// Whether the agent's turn runs, so that an interrupt would stop it. The
    /// dot falls back to output once a `working` report runs out, and a silent
    /// tool puts out none.
    pub const fn turn_runs(&self) -> bool {
        match self.activity {
            AgentActivity::Working => true,
            AgentActivity::Idle => self.turn_open && self.esc.outlasted,
            _ => false,
        }
    }

    /// Take the statusline its agent sent at `at`.
    pub fn land_statusline(&mut self, line: Statusline, at: jiff::Timestamp) {
        self.esc.left_insert &= line.vim_mode == Some(VimMode::Insert);
        self.statusline = Some((line, at));
    }
}
