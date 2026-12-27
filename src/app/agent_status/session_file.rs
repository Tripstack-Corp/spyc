//! The dot of the Claude Code tab whose session file the strip follows, put
//! right by what that file says (`agent::turn_facts`). Any other tab's dot
//! rests on its hooks, its keys and its output.

use jiff::Timestamp;

use super::App;
use crate::agent::claude_metrics::Availability;
use crate::agent::turn_facts::{Said, TurnFacts};
use crate::agent::waiting::Origin;
use crate::app::state::agent_hud::{AgentHudState, Binding, Update};
use crate::pane::{AgentActivity, ReportedStatus, TabInfo};

/// The tab whose session file is followed and what the file says, once read.
fn followed(hud: &AgentHudState) -> Option<(&str, &TurnFacts)> {
    let binding = hud.binding.as_ref()?;
    let Some(Update::Claude(update)) = hud.update.as_ref().filter(|u| u.is_for(binding)) else {
        return None;
    };
    let read = update.availability == Availability::Available;
    let Binding::Claude(bound) = binding else {
        return None;
    };
    read.then_some((bound.pane_id.as_str(), &update.snapshot.turns))
}

/// What the session file of tab `pane` says, while it is followed.
pub(in crate::app) fn facts_of<'a>(hud: &'a AgentHudState, pane: &str) -> Option<&'a TurnFacts> {
    followed(hud)
        .filter(|(followed, _)| *followed == pane)
        .map(|(_, facts)| facts)
}

impl App {
    /// A read of the followed session file landed: put its tab's report right.
    pub(in crate::app) fn hear_session_file(&mut self, wall: Timestamp) {
        let hud = &self.state.active_project().pane.agent_hud;
        let Some((pane, facts)) = followed(hud) else {
            return;
        };
        let tabs = self.runtime.project_mut().pane_tabs.as_mut();
        let entry = tabs.and_then(|tabs| tabs.tabs_mut().iter_mut().find(|t| t.info.id == pane));
        if let Some(entry) = entry.filter(|entry| !entry.pane.is_closed()) {
            hear(&mut entry.info, facts, wall);
        }
    }
}

fn hear(info: &mut TabInfo, facts: &TurnFacts, wall: Timestamp) {
    let named = |prompt: &str| {
        info.recent_hook_events
            .iter()
            .any(|(event, ..)| event.prompt_id.as_deref() == Some(prompt))
    };
    let live = info.reported.as_ref();
    let questions = &mut info.questions;
    if live.is_none_or(|live| live.status != AgentActivity::Blocked) {
        questions.settle();
    }
    let answered = questions.answer(facts).filter(|_| questions.none_open());
    if let Some(said) = live.and_then(|live| facts.say(live, answered, named)) {
        apply(info, said, wall);
    }
}

fn apply(info: &mut TabInfo, said: Said, wall: Timestamp) {
    let activity = said.activity;
    // A question asked once the turn was over, by a subagent, say: what runs
    // now has no end the hooks report, so output decides, as after Enter.
    if said.answered && !info.turn_open {
        info.reported = None;
        info.questions.clear();
        return;
    }
    // A wait the agent reported for this turn's end takes over at that end.
    if crate::app::mcp::follow_turn(info, activity, Origin::Hook(None)).0 {
        return;
    }
    let now = std::time::Instant::now();
    let expiry = now + crate::app::mcp::report_ttl(activity, None);
    let mut report = ReportedStatus::new(activity, now, expiry);
    report.prompt = said.prompt;
    let lag = wall
        .as_millisecond()
        .saturating_sub(said.at.as_millisecond());
    report.file_lag = Some(std::time::Duration::from_millis(
        lag.try_into().unwrap_or(0),
    ));
    info.land_report(report, None, None);
}
