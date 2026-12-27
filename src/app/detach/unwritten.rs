//! The question `^d` and `:upgrade` ask before they drop an archive's
//! unwritten changes, or input a program hasn't read (`unread`), or end a copy or
//! other work on files half done (`app::cooking`), which runs in this process and
//! not in a jar. The changes live in this process and its staging
//! folders, and a saved session carries no mount, so the spyc that takes the
//! session has none of them. In spyc's own jar a `^d` only frees the
//! terminal, so it asks nothing; an upgrade in place does. `:upgrade` asks
//! once it has looked at the installed spyc, which can take seconds, so only a
//! key read after the question was drawn answers it (#2580).

use crossterm::event::{KeyCode, KeyEvent};

use super::super::{App, Effect, Mode, Prompt, PromptKind};

/// What would drop them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Leaving {
    /// `^d` in a plain spyc.
    Detach,
    /// `:upgrade`.
    Upgrade,
}

impl Leaving {
    pub(super) const fn verb(self) -> &'static str {
        match self {
            Self::Detach => "detach",
            Self::Upgrade => "upgrade",
        }
    }

    /// What the user types for it.
    pub(super) const fn key(self) -> &'static str {
        match self {
            Self::Detach => "^d",
            Self::Upgrade => ":upgrade",
        }
    }
}

impl App {
    /// Ask whether `leaving` may drop an archive's unwritten changes, in
    /// `:q`'s words, and cut short what is still done to the user's files, and
    /// what a program hasn't read. Whether it must wait:
    /// `false` with nothing to drop.
    /// Another prompt already open isn't replaced (only a terminal below the
    /// size a frame fits lets a key past one): it is refused, saying why.
    pub(super) fn asks_about_unwritten(&mut self, leaving: Leaving) -> bool {
        let unwritten = self.ask_about_unwritten();
        let what = [unwritten, self.files_cut_short(), self.unread_input()];
        let what: Vec<String> = what.into_iter().flatten().collect();
        if what.is_empty() {
            return false;
        }
        let what = what.join("; ");
        let verb = leaving.verb();
        match &self.state.mode {
            Mode::Prompting(p) if !matches!(p.kind, PromptKind::LeaveConfirm(_)) => {
                self.state.flash_error(format!("can't {verb}: {what}"));
            }
            _ => {
                let question = Prompt::simple(
                    PromptKind::LeaveConfirm(leaving),
                    format!("{what} — {verb} anyway? [y/N] "),
                );
                self.state.mode = Mode::Prompting(match leaving {
                    Leaving::Detach => question,
                    Leaving::Upgrade => question.answered_once_drawn(),
                });
            }
        }
        true
    }

    /// The question's answer: `y`/`Y` goes ahead, anything else stays.
    pub(in crate::app) fn handle_leave_confirm_key(&mut self, key: KeyEvent) -> Vec<Effect> {
        let prev = std::mem::replace(&mut self.state.mode, Mode::Normal);
        self.view.needs_full_repaint = true;
        if let Mode::Prompting(Prompt {
            kind: PromptKind::LeaveConfirm(leaving),
            ..
        }) = prev
            && matches!(key.code, KeyCode::Char('y' | 'Y'))
        {
            match leaving {
                Leaving::Detach => self.detach_answered(),
                Leaving::Upgrade => {
                    self.runtime.handover_state.drop_unwritten = true;
                    self.runtime.upgrade_pending = true;
                }
            }
        }
        Vec::new()
    }

    /// Whether the frame's one line, on a terminal too small for more, should
    /// say that the question waits.
    pub(in crate::app) const fn leave_question_waits(&self) -> bool {
        matches!(
            &self.state.mode,
            Mode::Prompting(Prompt {
                kind: PromptKind::LeaveConfirm(_),
                ..
            })
        )
    }
}
