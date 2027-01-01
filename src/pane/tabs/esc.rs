//! What the `Esc` guard (`app::esc_guard`) asks of a tab: the mode of Claude
//! Code's vim prompt and whether its turn runs, each past the point where the
//! report that says so falls behind.

use super::{AgentActivity, TabInfo};
use crate::agent::claude_statusline::{Statusline, VimMode};
use crate::state::sessions::{AgentKind, SavedVim};

/// What spyc knows that the tab's reports don't say. A handover saves what the
/// next spyc needs of it ([`TabInfo::vim_to_carry`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct EscWatch {
    /// An `Esc` left INSERT mode, and since then the tab was sent nothing but
    /// `Esc` and no statusline reported another mode.
    left_insert: bool,
    /// The turn's `working` report ran out, not the turn: nothing has been
    /// reported, no interrupt sent and no end told by Claude itself since.
    outlasted: bool,
    /// The mode the spyc that handed the tab over knew, which counts until this
    /// one's first statusline.
    carried: Option<VimMode>,
    /// All that says the turn runs is the handover: this spyc has heard no
    /// report of it, nor sent it an interrupt.
    turn_as_saved: bool,
}

impl EscWatch {
    /// The tab was sent an interrupt.
    pub const fn interrupted(&mut self) {
        self.outlasted = false;
        self.turn_as_saved = false;
    }

    /// A report landed, which speaks for the turn again.
    pub(super) const fn reported(&mut self) {
        self.outlasted = false;
        self.turn_as_saved = false;
    }

    /// Claude Code said itself that it is idle or done, once the report had
    /// run out.
    pub(super) const fn said_over(&mut self) {
        self.outlasted = false;
    }

    /// The `working` report of an open turn ran out.
    pub(super) const fn report_ran_out(&mut self) {
        self.outlasted = true;
    }
}

impl TabInfo {
    /// The mode of the tab's vim prompt: its newest statusline's, or before
    /// the first the mode it was handed over in, but NORMAL from the `Esc` that
    /// left INSERT mode on, though a statusline that was under way still says
    /// INSERT.
    pub fn vim_mode(&self) -> Option<VimMode> {
        let mode = match &self.statusline {
            Some((line, _)) => line.vim_mode,
            None => self.esc.carried,
        }?;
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

    /// What a handover saves of a Claude tab's vim prompt: nothing while its
    /// mode isn't known, as with `/vim` off. A turn the user interrupted is
    /// over, though no report has said so.
    pub fn vim_to_carry(&self) -> Option<SavedVim> {
        if self.agent().kind() != AgentKind::Claude {
            return None;
        }
        Some(SavedVim {
            mode: Some(self.vim_mode()?),
            turn_open: self.turn_open
                && (self.esc.outlasted || self.reported.as_ref().is_some_and(|r| !r.said_idle)),
        })
    }

    /// The tab landed, its program taken back (`adopted`) or started again,
    /// which starts in a mode of its own. A turn whose `working` report isn't
    /// carried beside this had outlasted it, and one this spyc has heard
    /// of is as its own reports say. Before the carried report lands.
    pub fn land_carried_vim(&mut self, adopted: bool) {
        let Some(vim) = self.carried_vim.take().filter(|_| adopted) else {
            return;
        };
        self.esc.carried = vim.mode;
        if vim.turn_open && self.last_reported.is_none() {
            self.turn_open = true;
            self.esc.outlasted = self.carried_live.is_none();
            self.esc.turn_as_saved = true;
        }
    }

    /// The session file says that its latest turn is over. That ends one known
    /// only from the handover, whose `Stop` no spyc was there to hear; any
    /// other is its hooks' to end.
    pub fn end_turn_as_saved(&mut self) {
        if !std::mem::take(&mut self.esc.turn_as_saved) {
            return;
        }
        self.turn_open = false;
        self.esc.outlasted = false;
        self.reported
            .take_if(|live| live.status == AgentActivity::Working);
    }
}
