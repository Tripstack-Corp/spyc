//! What a Claude Code session file says of its turns and their tool calls, and
//! what that makes of the tab's dot.
//!
//! The status hooks leave gaps: none runs as a queued prompt's own turn
//! starts, when a question is answered, or at an interruption. The file has a
//! line for each. A key says only what the user may have done, so a number
//! pressed at a question counts for nothing.
//!
//! A red dot is taken off only by the calls asked about ([`Questions`]). A dot
//! that hides a waiting agent is worse than one that is red for too long, so
//! whatever can't be tied to its call leaves it red.
//!
//! The lines come some time after what they say, so no rule reads a time: a
//! turn is known by its prompt's id, which the hooks name too, and a call by
//! its own. A queued prompt's turn is one that began after the tab's in the
//! file. An older one that is still open there was cut off.

mod questions;

pub use questions::{Asking, Questions};

use std::collections::VecDeque;

use jiff::Timestamp;

use crate::agent::call_hash::CallHash;
use crate::agent::claude_metrics::subagents::Subagent;
use crate::agent::status_hook::asks_itself;
use crate::pane::{AgentActivity, ReportedStatus};

/// The most calls kept, the latest to begin.
const MAX_CALLS: usize = 32;
/// The most prompts kept of the turns before the latest.
const MAX_EARLIER: usize = 32;

/// What has been read of a followed session.
#[derive(Clone, Copy)]
pub struct Followed<'a> {
    /// Its main agent's file.
    pub main: &'a TurnFacts,
    pub subagents: &'a [Subagent],
}

impl<'a> Followed<'a> {
    fn calls_of(self, agent: Option<&str>) -> Option<&'a TurnFacts> {
        let Some(agent) = agent else {
            return Some(self.main);
        };
        let found = self.subagents.iter().find(|sub| sub.id == agent);
        found.map(|sub| &sub.calls)
    }
}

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

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum CallState {
    /// The model made it: it may wait for the user's answer.
    Made,
    Started,
    /// It has its result, the user said no, or its turn was interrupted.
    Ended,
}

/// A tool call, by what its lines have said so far.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Call {
    pub id: String,
    /// Its tool asks the user something itself.
    asks: bool,
    /// What it is to do, when that could be read.
    hash: Option<CallHash>,
    state: CallState,
    /// The time its latest line bears.
    pub at: Timestamp,
}

impl Call {
    /// Whether nothing waits for the user's answer to it any more. One that
    /// asks something itself may start as its question is shown.
    const fn is_answered(&self) -> bool {
        match self.state {
            CallState::Made => false,
            CallState::Started => !self.asks,
            CallState::Ended => true,
        }
    }
}

/// The latest turn and the latest calls, in the file's order.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TurnFacts {
    pub turn: Option<Turn>,
    /// The prompts of the turns before it, the oldest first.
    earlier: VecDeque<String>,
    /// A turn whose first line wasn't read ended since the latest one began.
    unseen_ended: bool,
    /// The latest turn began after such a one.
    after_unseen: bool,
    pub calls: VecDeque<Call>,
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
        let turn = Turn {
            prompt,
            state: TurnState::Open,
            at,
        };
        let before = self.turn.replace(turn).map(|turn| turn.prompt);
        let now = self.turn.as_ref().map(|turn| &turn.prompt);
        if before.as_ref() == now {
            return;
        }
        self.after_unseen = std::mem::take(&mut self.unseen_ended);
        if let Some(before) = before {
            if self.earlier.len() == MAX_EARLIER {
                self.earlier.pop_front();
            }
            self.earlier.push_back(before);
        }
    }

    /// Whether the latest turn began after that of `prompt`: one read before
    /// it, or any other where a turn whose first line wasn't read (one over
    /// 256 KB) ended just before it, as that turn may be `prompt`'s.
    fn began_after(&self, prompt: &String) -> bool {
        let latest = self.turn.as_ref().is_some_and(|t| t.prompt == *prompt);
        self.earlier.contains(prompt) || (self.after_unseen && !latest)
    }

    /// The latest turn's end, which names no prompt. With no turn open, and
    /// none interrupted, the turn that ended wasn't seen to begin.
    pub fn ended(&mut self, at: Timestamp) {
        match self.turn.as_mut() {
            Some(turn) if turn.state == TurnState::Open => {
                turn.state = TurnState::Ended;
                turn.at = at;
            }
            Some(turn) if turn.state == TurnState::Interrupted => {}
            _ => self.unseen_ended = true,
        }
    }

    /// The turn was stopped, and with it every call it had made.
    pub fn interrupted(&mut self, prompt: String, at: Timestamp) {
        if self.turn.as_ref().is_none_or(|turn| turn.prompt == prompt) {
            for call in &mut self.calls {
                if call.state != CallState::Ended {
                    call.state = CallState::Ended;
                    call.at = at;
                }
            }
            self.turn = Some(Turn {
                prompt,
                state: TurnState::Interrupted,
                at,
            });
        }
    }

    /// The model's line of a call, always the first of its lines: one whose
    /// line wasn't read, or is no longer kept, is not known.
    pub fn call_made(&mut self, id: String, tool: &str, hash: Option<CallHash>, at: Timestamp) {
        if self.calls.iter().any(|call| call.id == id) {
            return;
        }
        self.calls.push_back(Call {
            id,
            asks: asks_itself(tool),
            hash,
            state: CallState::Made,
            at,
        });
        if self.calls.len() > MAX_CALLS {
            self.calls.pop_front();
        }
    }

    /// A later line of a call: it started, or it has its result or the user's
    /// no.
    pub fn call_went_on(&mut self, id: &str, state: CallState, at: Timestamp) {
        let call = self.calls.iter_mut().find(|call| call.id == id);
        if let Some(call) = call.filter(|call| state > call.state) {
            call.state = state;
            call.at = at;
        }
    }

    fn last_call(&self) -> Option<String> {
        self.calls.back().map(|call| call.id.clone())
    }

    /// The calls that do what `hash` says.
    fn same_as<'a>(&'a self, hash: &'a CallHash) -> impl Iterator<Item = &'a Call> {
        self.calls
            .iter()
            .filter(move |call| call.hash.as_ref() == Some(hash))
    }

    /// What the file says that `live`, the tab's report, doesn't. `answered`:
    /// when the last of the questions it is red for was, if this read said so.
    /// `named`: whether a hook has named a prompt.
    pub fn say(
        &self,
        live: &ReportedStatus,
        answered: Option<Timestamp>,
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
                let at = answered?;
                // A refusal with nothing to say interrupts the turn.
                Some(match interrupted {
                    Some(turn) => said(AgentActivity::Idle, Some(&turn.prompt), turn.at, true),
                    None => said(AgentActivity::Working, live.prompt.as_ref(), at, true),
                })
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
                let last = live.prompt.as_ref()?;
                let turn = turn.filter(|t| t.state == TurnState::Open && !named(&t.prompt))?;
                if !self.began_after(last) {
                    return None;
                }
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

#[cfg(test)]
mod orders;
