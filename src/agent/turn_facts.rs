//! What a Claude Code session file says of its turns and their tool calls, and
//! what that makes of the tab's dot.
//!
//! The status hooks leave gaps: none runs as a queued prompt's own turn
//! starts, when a question is answered, or at an interruption. The file has a
//! line for each. A key says only what the user may have done, so a number
//! pressed at a question changes nothing by itself: it says from where in the
//! file one answer may come ([`Answered`]).
//!
//! A red dot is taken off only by a call of the tool asked about that starts,
//! ends or is refused after that key, one for each question asked. A dot that hides a waiting agent is
//! worse than one that is red for too long, so whatever can't be placed after
//! the key leaves it red.
//!
//! The lines come some time after what they say, so no rule reads a time: a
//! turn is known by its prompt's id, which the hooks name too, and a call by
//! its own.

use std::collections::VecDeque;

use jiff::Timestamp;

use crate::agent::status_hook::asked_about;
use crate::pane::{AgentActivity, ReportedStatus};

/// The most call lines kept, the latest.
const MAX_CALLS: usize = 32;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TurnState {
    Open,
    Ended,
    Interrupted,
}

/// The file's latest turn.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Turn {
    /// The id of the prompt that started it, `prompt_id` in the hooks.
    pub prompt: String,
    pub state: TurnState,
    /// The time its latest line bears.
    pub at: Timestamp,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CallState {
    Started,
    Finished,
    /// The user said no.
    Refused,
}

/// One line about a tool call.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CallLine {
    pub id: String,
    pub tool: String,
    pub state: CallState,
    pub at: Timestamp,
}

/// The latest turn and the latest call lines, in the file's order.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TurnFacts {
    pub turn: Option<Turn>,
    pub calls: VecDeque<CallLine>,
}

/// The numbers the user pressed at the questions a tab is red for, and from
/// where in the file their answers may come.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Answered {
    from: Place,
    /// How many were pressed and have no answer in the file yet.
    presses: u32,
    /// The file had an answer to one.
    given: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Place {
    /// The file hadn't been read, so its next read is where.
    Unread,
    /// After this call's line, or after none.
    After(Option<(String, CallState)>),
}

impl Answered {
    /// One more number, pressed while `facts` is what has been read.
    pub fn pressed(before: Option<Self>, facts: Option<&TurnFacts>) -> Self {
        let (presses, given) = before.map_or((0, false), |b| (b.presses, b.given));
        Self {
            from: facts.map_or(Place::Unread, TurnFacts::here),
            presses: presses.saturating_add(1),
            given,
        }
    }
}

/// What the file makes of the dot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Said {
    pub activity: AgentActivity,
    /// The turn it is about.
    pub prompt: Option<String>,
    /// The time its line bears.
    pub at: Timestamp,
    /// Every question the dot was red for has its answer.
    pub answered: bool,
}

impl TurnFacts {
    pub fn began(&mut self, prompt: String, at: Timestamp) {
        self.turn = Some(Turn {
            prompt,
            state: TurnState::Open,
            at,
        });
    }

    /// The latest turn's end, which names no prompt.
    pub fn ended(&mut self, at: Timestamp) {
        if let Some(turn) = self.turn.as_mut().filter(|t| t.state == TurnState::Open) {
            turn.state = TurnState::Ended;
            turn.at = at;
        }
    }

    pub fn interrupted(&mut self, prompt: String, at: Timestamp) {
        if self.turn.as_ref().is_none_or(|turn| turn.prompt == prompt) {
            self.turn = Some(Turn {
                prompt,
                state: TurnState::Interrupted,
                at,
            });
        }
    }

    pub fn call(&mut self, line: CallLine) {
        self.calls.push_back(line);
        if self.calls.len() > MAX_CALLS {
            self.calls.pop_front();
        }
    }

    fn here(&self) -> Place {
        Place::After(self.calls.back().map(CallLine::key))
    }

    /// Take from `asked`, what the tab's open questions are about, those the
    /// file has an answer to: one for each number pressed. Claude Code can ask
    /// a second question while the first is on the screen, so one answer isn't
    /// all of them. Returns the last answer's line.
    pub fn answer(&self, asked: &mut Vec<String>, answered: &mut Answered) -> Option<&CallLine> {
        if answered.from == Place::Unread {
            answered.from = self.here();
            return None;
        }
        let mut last = None;
        while answered.presses > 0
            && let Place::After(from) = &answered.from
            && let Some((line, n)) = self.next_answer(from.as_ref(), asked)
        {
            asked.remove(n);
            answered.from = Place::After(Some(line.key()));
            answered.presses -= 1;
            answered.given = true;
            last = Some(line);
        }
        last
    }

    /// The first line after `from` that answers one of `asked`, and which. A
    /// `from` that is gone from the lines kept places nothing, and the end of a
    /// call that had started before it answers nothing.
    fn next_answer(
        &self,
        from: Option<&(String, CallState)>,
        asked: &[String],
    ) -> Option<(&CallLine, usize)> {
        let next = match from {
            None => 0,
            Some(key) => 1 + self.calls.iter().rposition(|line| line.key() == *key)?,
        };
        let had_started = |id: &str| self.calls.iter().take(next).any(|line| line.id == id);
        self.calls.iter().skip(next).find_map(|line| {
            let about = asked_about(&line.tool);
            // A question's own call may start as it is shown.
            let shown = line.state == CallState::Started && matches!(&*about, "question" | "plan");
            let n = asked.iter().position(|asked| *asked == about)?;
            (!shown && !had_started(&line.id)).then_some((line, n))
        })
    }

    /// What the file says that `live`, the tab's report, doesn't. `answer`: the
    /// last answer just found to the questions it is red for ([`Self::answer`]).
    /// `named`: whether a hook has named a prompt.
    pub fn say(
        &self,
        live: &ReportedStatus,
        answered: Option<&Answered>,
        answer: Option<&CallLine>,
        named: impl Fn(&str) -> bool,
    ) -> Option<Said> {
        let turn = self.turn.as_ref();
        let own = turn.filter(|turn| live.prompt.as_ref() == Some(&turn.prompt));
        let interrupted = own.filter(|turn| turn.state == TurnState::Interrupted);
        let said = |activity, prompt: Option<&String>, at, answered| Said {
            activity,
            prompt: prompt.cloned(),
            at,
            answered,
        };
        match live.status {
            AgentActivity::Blocked => {
                // The interruption that a refusal makes takes every question.
                if let Some(turn) = interrupted.filter(|_| answered.is_some_and(|a| a.given)) {
                    return Some(said(AgentActivity::Idle, Some(&turn.prompt), turn.at, true));
                }
                let line = answer.filter(|_| live.asked.is_empty())?;
                let prompt = live.prompt.as_ref();
                Some(said(AgentActivity::Working, prompt, line.at, true))
            }
            AgentActivity::Working => {
                if let Some(turn) = interrupted {
                    return Some(said(
                        AgentActivity::Idle,
                        Some(&turn.prompt),
                        turn.at,
                        false,
                    ));
                }
                // A turn that a hook opened is ended by its `Stop`, which says
                // whether work is pending.
                let turn =
                    own.filter(|t| t.state == TurnState::Ended && live.file_lag.is_some())?;
                Some(said(
                    AgentActivity::Done,
                    Some(&turn.prompt),
                    turn.at,
                    false,
                ))
            }
            AgentActivity::Done | AgentActivity::Idle | AgentActivity::Waiting => {
                live.prompt.as_ref()?;
                let turn = turn.filter(|t| t.state == TurnState::Open && !named(&t.prompt))?;
                Some(said(
                    AgentActivity::Working,
                    Some(&turn.prompt),
                    turn.at,
                    false,
                ))
            }
            _ => None,
        }
    }
}

impl CallLine {
    fn key(&self) -> (String, CallState) {
        (self.id.clone(), self.state)
    }
}
