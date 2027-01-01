//! An agent put off from the board (`<`, #2426): "later" is about the state it
//! was given for, and ends with it.

use super::{AgentActivity, ReportedStatus, TabInfo};
use crate::agent::status_hook::StatusHookEvent;
use crate::agent::turn_facts::Followed;
use crate::agent::waiting::says_something_new;
use crate::pane::engine::{ProgramEvent, ProgramState};
use crate::state::sessions::AgentKind;

/// Which of an agent's states the user has put off, by a count of what the
/// agent has had to say: each new state, and each request or finish that
/// follows another like it. A second request, worded as the first was, is so
/// never taken for the one put off. No clock is in it. Never saved.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Later {
    news: u64,
    put_off: Option<u64>,
    /// The agent said its turn is done before the turn ended.
    done_early: bool,
}

impl Later {
    /// The agent has something new to say, which ends what was put off.
    pub const fn heard(&mut self) {
        self.news += 1;
    }

    /// What the agent last said, by its count.
    pub const fn news(&self) -> u64 {
        self.news
    }

    /// Put the agent off until it says something new.
    pub const fn put_off(&mut self) {
        self.put_off = Some(self.news);
    }

    pub const fn bring_back(&mut self) {
        self.put_off = None;
    }

    pub fn is_put_off(&self) -> bool {
        self.put_off == Some(self.news)
    }
}

impl TabInfo {
    /// The user has seen the tab's finished turn without going to it: what
    /// going there clears, and nothing of it is recapped on the next visit.
    pub const fn mark_seen(&mut self) {
        self.unseen_done = None;
        self.has_activity = false;
        self.away = None;
    }

    /// Whether the agent shows as blocked for what its screen asks, with no
    /// report of a wait: another question there is news.
    pub fn blocked_by_its_screen(&self) -> bool {
        let reported = self.reported.as_ref().map(|r| r.status);
        self.activity == AgentActivity::Blocked && reported != Some(AgentActivity::Blocked)
    }

    /// Take `report`, from the hook's `event` if a hook sent it, as the live
    /// one, or behind a subagent's question that still waits. `read` is what
    /// has been read of the tab's session, while it is followed. A turn the
    /// agent itself called done finishes once: its end says nothing new.
    pub fn land_report(
        &mut self,
        report: ReportedStatus,
        event: Option<&StatusHookEvent>,
        read: Option<Followed<'_>>,
    ) {
        let blocked = report.status == AgentActivity::Blocked;
        if !blocked {
            self.main_agent_went_on(event, read.is_some());
        }
        let done = report.status == AgentActivity::Done;
        let same_finish = self.later.done_early && done;
        // One behind a question is news once that is answered.
        let hidden = !blocked && self.waits_on_a_subagent();
        if !same_finish
            && !hidden
            && says_something_new(self.reported.as_ref(), report.status, event)
        {
            self.later.heard();
        }
        self.later.done_early = done && self.turn_open;
        self.esc.reported();
        if blocked {
            self.note_question(&report, event, read);
            self.reported = Some(report);
        } else {
            self.put_report(report);
        }
    }

    /// Keep what the tab's program said about itself (OSC 7501). Claude Code
    /// runs no hook when it is interrupted, but says that it is idle. A record
    /// older than the live report says nothing of that report's turn.
    pub fn program_said(&mut self, event: &ProgramEvent) {
        if self.program.apply(event) {
            self.later.heard();
        }
        let ProgramEvent::Status(said) = event else {
            return;
        };
        if self.agent().kind() != AgentKind::Claude {
            return;
        }
        let now = self.program.activity();
        let Some(own) = self.own_report_mut() else {
            match now {
                Some(AgentActivity::Idle | AgentActivity::Done) => self.esc.said_over(),
                Some(AgentActivity::Working) if self.turn_open => self.esc.report_ran_out(),
                _ => {}
            }
            return;
        };
        if own.status == AgentActivity::Working {
            match now {
                Some(AgentActivity::Idle) => own.said_idle |= said.state == ProgramState::Idle,
                // Any other word is newer than the report too, and shows.
                Some(AgentActivity::Working) => own.said_idle = false,
                _ => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pane::engine::ProgramStatus;

    /// A program that says its error again hasn't failed again; one that went
    /// back to work between has, though no walk saw it work.
    #[test]
    fn a_program_ends_later_by_failing_again_not_by_repeating_itself() {
        use ProgramState::{Error, Working};
        let mut info = TabInfo::new("make", "/tmp");
        let say = |info: &mut TabInfo, id: &str, state| {
            info.program_said(&ProgramEvent::Status(ProgramStatus {
                id: id.to_owned(),
                state,
                blocked_on: None,
                app: String::new(),
            }));
        };
        say(&mut info, "build", Error);
        info.later.put_off();
        say(&mut info, "build", Error);
        say(&mut info, "docs", Working);
        assert!(info.later.is_put_off());
        say(&mut info, "build", Working);
        say(&mut info, "build", Error);
        assert!(!info.later.is_put_off());
    }
}
