//! Whether what runs in a tab asks something now, and so what spyc types there
//! for the user, with no `Enter` after it, could answer that.

use super::program_ended;
use crate::agent::{AgentProfile, chrome, detect_rules};
use crate::app::{App, PaneInput, PaneTarget};
use crate::pane::{AgentActivity, TabEntry, TabInfo};
use crate::state::sessions::AgentKind;

/// The agent that the tab runs, as its screen and its keys go. Of one on another
/// host, the command alone tells.
pub(in crate::app) fn agent_there(info: &TabInfo) -> &'static dyn AgentProfile {
    match info.agent() {
        agent if agent.kind() == AgentKind::Other => info.named_agent(),
        agent => agent,
    }
}

/// Why something typed into `tab` now could answer a question there: a hook or the
/// program said that it asks, its screen shows that, or its input box isn't on it.
/// Of a program that spyc has no rule for only a list of choices tells. It is the
/// live screen that is read, wherever the tab is scrolled to.
///
/// An agent with its box on the screen and no question there asks nothing, whatever
/// was reported: a question takes the box's place, and a report can outlive the
/// question it was of. Nor does an agent's own report that it waits count, which a
/// hook's tells apart by what it waits on: it may have asked in words, and the path
/// be the answer.
pub(in crate::app) fn question_in(tab: &TabEntry) -> Option<&'static str> {
    let info = &tab.info;
    let agent = agent_there(info);
    let blocked = |said| said == Some(AgentActivity::Blocked);
    let lines = tab.pane.live_lines();
    let on_screen = detect_rules::scan(&lines, agent.detection_rules()).map(|(state, _)| state);
    if !blocked(on_screen) && agent.box_shown(&lines) {
        return None;
    }
    let by_hook = (info.reported.as_ref())
        .is_some_and(|report| blocked(Some(report.status)) && report.blocked_on.is_some());
    if by_hook || blocked(info.program.activity()) || blocked(on_screen) {
        return Some("the agent is asking something, and this could answer it");
    }
    if agent.kind() == AgentKind::Claude {
        return Some("the agent's input box isn't on the screen, and this could answer a question");
    }
    // Of what spyc has no rule for, or doesn't know for an agent, as in a tab
    // of `cd api && claude`.
    chrome::choices_shown(&lines)
        .then_some("a list of choices is on the screen, and this could pick one")
}

/// How spyc says that `input` isn't typed, when it is text that spyc puts in for
/// the user. What the user types or pastes is theirs to send, whatever is asked.
const fn not_typed(input: &PaneInput) -> Option<&'static str> {
    match input {
        PaneInput::Paths(paths) if paths.len() == 1 => Some("the path wasn't sent"),
        PaneInput::Paths(_) => Some("the paths weren't sent"),
        PaneInput::Prompt(_) => Some("the prompt wasn't typed"),
        PaneInput::ConfirmedPipe { .. } => Some(FILES_NOT_SENT),
        PaneInput::Bytes(_)
        | PaneInput::Key(_)
        | PaneInput::KeyRelease(_)
        | PaneInput::Paste { .. }
        | PaneInput::Held => None,
    }
}

const FILES_NOT_SENT: &str = "the files weren't sent";

impl App {
    /// [`question_in`] the tab in front. A program that has ended asks nothing.
    fn question_in_front(&self) -> Option<&'static str> {
        let tabs = self.runtime.project().pane_tabs.as_ref()?;
        let (_, tab) = self.runtime.tab_of_pane(&tabs.active_info().id)?;
        if program_ended(&tab.pane) {
            return None;
        }
        question_in(tab)
    }

    /// Say that `what`, and why, when the tab in front asks something. Whether it
    /// does.
    fn kept_from_a_question(&mut self, what: &str) -> bool {
        let why = self.question_in_front();
        if let Some(why) = why {
            self.state.flash_error(format!("{what}: {why}"));
        }
        why.is_some()
    }

    /// [`Self::kept_from_a_question`], of `input` about to go to `target`.
    pub(in crate::app) fn input_would_answer(
        &mut self,
        target: &PaneTarget,
        input: &PaneInput,
    ) -> bool {
        matches!(target, PaneTarget::Active)
            && not_typed(input).is_some_and(|what| self.kept_from_a_question(what))
    }

    /// The same of the files that `^a P` or `^a i` read.
    pub(in crate::app) fn files_would_answer(&mut self) -> bool {
        self.kept_from_a_question(FILES_NOT_SENT)
    }
}
