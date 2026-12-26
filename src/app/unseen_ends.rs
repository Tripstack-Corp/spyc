//! A tab whose terminal closed with its program's end unseen reads
//! `[exited ?]`: the program may have let go of its terminal and run on.
//! Closing the tab ends it (#1936), so each road that closes one asks first,
//! naming the program and saying it is ended: `^a x` and the tab's menu,
//! `:pane-to-task`, which closes a tab whose terminal has closed, `Space x`,
//! and `:q`. A program whose end was seen is asked about by none of them. A tab
//! that lost its link to another host, whose program may run on there, is
//! asked about the same (`remote_tabs`).
//!
//! Such a tab looks ended, so the user expects no question: only input read
//! after the frame that first showed the question answers it ([`AnsweredBy`]).
//!
//! So it is with every question a pass of the loop raises from what landed or
//! came due rather than from a key ([`App::hold_raised_question`]): the user
//! was typing something else, or no terminal was there to show it.

use super::{App, Mode, PaneTabs, Prompt, PromptKind};
use crate::pane::tabs::strip_exit_suffix;

/// Which input a question takes for its answer, by how many inputs the reader
/// had sent when a frame first showed it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AnsweredBy {
    /// Any, typed ahead of it too.
    #[default]
    Any,
    /// None yet: no frame has shown it.
    NoneYet,
    /// What the reader sent after this many.
    After(u64),
}

impl AnsweredBy {
    /// A frame that shows the question was written, after which the reader
    /// had sent `inputs_seen`.
    pub(super) const fn note_drawn(&mut self, inputs_seen: u64) {
        if matches!(self, Self::NoneYet) {
            *self = Self::After(inputs_seen);
        }
    }

    /// Whether the input the loop is taking, its `handled`th, may answer.
    pub(super) const fn takes(self, handled: u64) -> bool {
        match self {
            Self::Any => true,
            Self::NoneYet => false,
            Self::After(sent) => handled > sent,
        }
    }
}

/// What closing `tabs` would end unseen, for a question to say: `None` when
/// each program still runs on its terminal or was seen to end.
fn said_of<'a>(tabs: impl Iterator<Item = &'a mut PaneTabs>) -> Option<String> {
    let names: Vec<String> = tabs
        .flat_map(|t| t.tabs_mut().iter_mut())
        .filter_map(|t| {
            (t.pane.outlived_its_terminal() || t.may_run_unseen_on().is_some())
                .then(|| strip_exit_suffix(&t.info.shown_label()))
        })
        .collect();
    match names.as_slice() {
        [] => None,
        [one] => Some(format!("'{one}' may still run, and this ends it")),
        [first, rest @ ..] => Some(format!(
            "'{first}' and {} more may still run, and this ends them",
            rest.len()
        )),
    }
}

impl App {
    /// What the question up now says: noted as the loop's pass begins, before
    /// anything lands.
    pub(super) fn question_up(&self) -> Option<String> {
        match &self.state.mode {
            Mode::Prompting(p) => Some(p.prefix.clone()),
            Mode::Normal => None,
        }
    }

    /// The pass ends. A question that wasn't up as it began (`before`) is
    /// answered once drawn; one a key raised was up, and takes what was typed
    /// ahead.
    pub(super) fn hold_raised_question(&mut self, before: Option<&String>) {
        if let Mode::Prompting(p) = &mut self.state.mode
            && before != Some(&p.prefix)
        {
            p.hold_until_drawn();
        }
    }

    /// A terminal attached: what is typed there before a frame shows it the
    /// question up now, whoever saw it on the last terminal, answers nothing.
    pub(super) const fn hold_question_for_new_terminal(&mut self) {
        if let Mode::Prompting(p) = &mut self.state.mode {
            p.hold_until_drawn();
        }
        self.runtime.orphan_jars.shown_after = None;
    }

    /// Ask before closing the active tab when its program's end wasn't seen
    /// and it may run: whether it asked.
    pub(super) fn asked_to_end_unseen(&mut self) -> bool {
        let Some(tabs) = self.runtime.project_mut().pane_tabs.as_mut() else {
            return false;
        };
        if !tabs.active_mut().outlived_its_terminal() {
            return false;
        }
        let name = strip_exit_suffix(&self.active_tab_label());
        self.state.mode = Mode::Prompting(
            Prompt::simple(
                PromptKind::ClosePane,
                format!("close tab '{name}'? its program may still run, and this ends it [y/N] "),
            )
            .answered_once_drawn(),
        );
        true
    }

    /// What closing the project in view would end unseen.
    pub(super) fn unseen_in_view(&mut self) -> Option<String> {
        said_of(self.runtime.project_mut().pane_tabs.iter_mut())
    }

    /// What quitting would end unseen, in every project.
    pub(super) fn unseen_everywhere(&mut self) -> Option<String> {
        said_of(self.runtime.every_tab_set_mut().map(|(_, tabs)| tabs))
    }
}

#[cfg(test)]
mod tests {
    use super::AnsweredBy;

    #[test]
    fn only_input_sent_after_the_first_frame_that_showed_it_answers() {
        let mut by = AnsweredBy::NoneYet;
        assert!(!by.takes(u64::MAX), "undrawn, nothing answers it");
        by.note_drawn(3);
        assert!(!by.takes(3), "read before it was drawn");
        assert!(by.takes(4));
        by.note_drawn(9);
        assert!(by.takes(4), "a later frame changes nothing");
    }

    #[test]
    fn a_question_that_takes_any_input_keeps_taking_it() {
        let mut by = AnsweredBy::Any;
        by.note_drawn(3);
        assert!(by.takes(1));
    }
}
