//! The question `^d` and `:upgrade` ask before they drop an archive's
//! unwritten changes, or input a program hasn't read (`unread`), or end a copy or
//! other work on files half done (`app::cooking`), which runs in this process and
//! not in a jar. The changes live in this process and its staging
//! folders, and a saved session carries no mount, so the spyc that takes the
//! session has none of them. In spyc's own jar a `^d` only frees the
//! terminal, so it asks nothing; an upgrade in place does. `:upgrade` asks
//! once it has looked at the installed spyc, which can take seconds, so only a
//! key read after the question was drawn answers it (#2580). A copy it names can
//! end while it is up, and a program too: it is then asked again in place, a quit's
//! with it (#2811). With nothing left to lose it says that and stays, as a `y`
//! typed for the question that was up would otherwise reach the list or the
//! agent.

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

    /// The command for it, which asks for no second press as `^d` does (#2866).
    pub(super) const fn command(self) -> &'static str {
        match self {
            Self::Detach => ":detach",
            Self::Upgrade => ":upgrade",
        }
    }

    /// What the user types for it where one `^d` is enough.
    pub(super) const fn key(self) -> &'static str {
        match self {
            Self::Detach => "^d",
            Self::Upgrade => ":upgrade",
        }
    }
}

/// What of the things a question about leaving names can end by itself, cheap
/// enough to look at before every wait.
#[derive(Debug, PartialEq, Eq)]
pub struct AskedOver {
    cut_short: Option<String>,
    running: usize,
}

/// The question whether to `verb`, `what` being lost.
pub(in crate::app) fn leave_question(what: Option<&str>, verb: &str) -> String {
    what.map_or_else(
        || format!("{NOTHING_LOST} — {verb}? [y/N] "),
        |what| format!("{what} — {verb} anyway? [y/N] "),
    )
}

const NOTHING_LOST: &str = "nothing would be lost now";

impl App {
    /// Ask whether `leaving` may drop an archive's unwritten changes, in
    /// `:q`'s words, cut short a Lua script or work on the user's files, and drop
    /// what a program hasn't read. Whether it must wait: `false` with nothing to drop.
    /// Another prompt already open isn't replaced (only a terminal below the
    /// size a frame fits lets a key past one): it is refused, saying why.
    pub(super) fn asks_about_unwritten(&mut self, leaving: Leaving) -> bool {
        self.note_asked_over();
        let Some(what) = self.what_leaving_drops() else {
            return false;
        };
        let verb = leaving.verb();
        match &self.state.mode {
            Mode::Prompting(p) if !matches!(p.kind, PromptKind::LeaveConfirm(_)) => {
                self.state.flash_error(format!("can't {verb}: {what}"));
            }
            _ => {
                let question = Prompt::simple(
                    PromptKind::LeaveConfirm(leaving),
                    leave_question(Some(&what), verb),
                );
                self.state.mode = Mode::Prompting(match leaving {
                    Leaving::Detach => question,
                    Leaving::Upgrade => question.answered_once_drawn(),
                });
            }
        }
        true
    }

    /// What `^d` or `:upgrade` would drop or cut short, for its question to name.
    fn what_leaving_drops(&mut self) -> Option<String> {
        let unwritten = self.ask_about_unwritten();
        let what = [unwritten, self.work_cut_short(), self.unread_input()];
        let what: Vec<String> = what.into_iter().flatten().collect();
        (!what.is_empty()).then(|| what.join("; "))
    }

    /// Whether [`Self::what_leaving_drops`] would name anything, which asks
    /// about nothing yet.
    pub(super) fn a_handover_drops_something(&self) -> bool {
        !self.dirty_mounts().is_empty()
            || !self.runtime.archive_held.is_empty()
            || self.work_cut_short().is_some()
            || self.unread_input().is_some()
    }

    fn asked_over(&self) -> AskedOver {
        AskedOver {
            cut_short: self.work_cut_short(),
            running: self.running_programs(),
        }
    }

    /// A question about leaving is about to be put in words: what ends from here
    /// on is told apart from what had by then.
    pub(in crate::app) fn note_asked_over(&mut self) {
        self.runtime.handover_state.asked_over = Some(self.asked_over());
    }

    /// Ask the question about leaving that is up again, in place, once something
    /// it may name has ended or begun. Whether it says something else now, which
    /// a frame has to show before it is answered (`App::hold_raised_question`).
    pub(in crate::app) fn settle_leave_question(&mut self) -> bool {
        let Mode::Prompting(Prompt { kind, .. }) = &self.state.mode else {
            return false;
        };
        let leaving = match kind {
            PromptKind::LeaveConfirm(leaving) => Some(*leaving),
            PromptKind::QuitConfirm => None,
            _ => return false,
        };
        if self.runtime.handover_state.asked_over.as_ref() == Some(&self.asked_over()) {
            return false;
        }
        self.note_asked_over();
        let named = self.runtime.handover_state.unwritten.take_named();
        let question = match leaving {
            Some(leaving) => leave_question(self.what_leaving_drops().as_deref(), leaving.verb()),
            None => leave_question(self.what_quitting_ends().as_deref(), "quit"),
        };
        // Its words count the archives, so one changed since would go unseen: a yes
        // is to what they were as it was first asked, and the rest is kept.
        self.runtime.handover_state.unwritten.put_back_named(named);
        match &mut self.state.mode {
            Mode::Prompting(up) if up.prefix != question => {
                up.prefix = question;
                true
            }
            _ => false,
        }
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
