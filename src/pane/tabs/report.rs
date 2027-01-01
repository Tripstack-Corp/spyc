//! A tab's semantic activity reports ([`ReportedStatus`]) and its time out of
//! view ([`Away`]).

use super::AgentActivity;
use crate::agent::status_hook::{StatusHookEvent, asks_itself};
use crate::agent::turn_facts::{Asking, Followed};

/// Why a previously live [`ReportedStatus`] yielded before its TTL backstop.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RetiredReason {
    /// The pane remained quiet for the agent's [`crate::agent::AgentProfile::working_quiet_window`].
    PaneQuiet(std::time::Duration),
}

/// How a tab on another host is kept from flooding the user with notices.
#[derive(Clone, Copy, Debug, Default)]
pub struct FarNotices {
    /// No other goes out before this.
    pub quiet_until: Option<std::time::Instant>,
    /// One is held until then.
    pub held: bool,
}

/// A tab's time out of view: when it left, and the turns its agent finished
/// since, the last when.
#[derive(Clone, Copy, Debug)]
pub struct Away {
    pub left: std::time::Instant,
    pub turns: u32,
    pub last_done: Option<std::time::Instant>,
}

/// A semantic activity self-report from a cooperative agent via the
/// `report_status` MCP tool — the channel that supersedes output timing.
///
/// Authority model (`App::effective_activity`): a report wins over the timing
/// fallback until it expires (`expiry`, a backstop against a crashed agent's
/// stale report). Visible approval prompts in Codex and agy temporarily
/// override a non-blocked report without discarding it. Every report survives
/// redraws and silent tool waits, except as [`Self::yields_to_timing`] says.
#[derive(Clone, Debug)]
pub struct ReportedStatus {
    /// The reported state.
    pub status: AgentActivity,
    /// When the report was received (monotonic).
    pub at: std::time::Instant,
    /// Non-blocked backstop expiry (five minutes at most, an hour for
    /// `waiting`); blocked remains latched until settled while the pane is alive.
    pub expiry: std::time::Instant,
    /// Base instant for [`crate::agent::AgentProfile::working_quiet_window`];
    /// starts at `at` and advances when a visible approval override holds or is
    /// answered so time spent at the prompt does not consume the post-answer
    /// quiet grace.
    pub quiet_since: std::time::Instant,
    /// True while a visible approval prompt overrides this report, or until the
    /// first activity settle after that prompt clears stamps its timestamp into
    /// [`Self::quiet_since`].
    pub overridden_by_approval: bool,
    /// Why a previously live report yielded before TTL expiry, for `:why-status`.
    pub retired_reason: Option<RetiredReason>,
    /// What the agent said it is doing, bounded and its control and format
    /// characters escaped (`mcp_cmd::report_note`). For a hook-inferred `waiting`, what
    /// it waits on.
    pub note: Option<String>,
    /// The note isn't the agent's own words but what a hook's `Stop` listed as
    /// pending, which the next turn end's list replaces.
    pub note_is_hooks: bool,
    /// What a hook's `blocked` report waits on, from the event's metadata
    /// alone (`agent::waiting::blocked_on`): the tool, `question`, `plan`, or
    /// why the turn failed.
    pub blocked_on: Option<String>,
    /// What the tool it waits on acts on, held only while `[notify]
    /// blocked_detail` is on (`agent::waiting::blocked_detail`).
    pub blocked_detail: Option<crate::agent::status_hook::BlockedDetail>,
    /// A `waiting` report has absorbed the hook `done` that ended the turn
    /// which reported it (`agent::waiting::meet`).
    pub turn_end_absorbed: bool,
    /// The prompt whose turn it is about, when Claude Code's hook or session
    /// file named one.
    pub prompt: Option<String>,
    /// Read from the session file (`agent::turn_facts`), this long after the
    /// time its line bears. For the diagnostics.
    pub file_lag: Option<std::time::Duration>,
    /// A `working` report since which Claude Code itself said that it is idle
    /// (OSC 7501), and not that it is at work again: the turn was interrupted.
    pub said_idle: bool,
}

impl ReportedStatus {
    pub const fn new(
        status: AgentActivity,
        at: std::time::Instant,
        expiry: std::time::Instant,
    ) -> Self {
        Self {
            status,
            at,
            expiry,
            quiet_since: at,
            overridden_by_approval: false,
            retired_reason: None,
            note: None,
            note_is_hooks: false,
            blocked_on: None,
            blocked_detail: None,
            turn_end_absorbed: false,
            prompt: None,
            file_lag: None,
            said_idle: false,
        }
    }

    /// When a `Working` report's per-agent quiet grace ends (`None` for other
    /// statuses or agents without [`crate::agent::AgentProfile::working_quiet_window`]).
    pub fn working_quiet_expiry(
        &self,
        last_output_at: Option<std::time::Instant>,
        kind: crate::state::sessions::AgentKind,
    ) -> Option<std::time::Instant> {
        (self.status == AgentActivity::Working)
            .then(|| crate::agent::profile_for(kind).working_quiet_window())
            .flatten()
            .map(|window| {
                last_output_at.map_or(self.quiet_since, |o| o.max(self.quiet_since)) + window
            })
    }

    /// Keep [`Self::quiet_since`] pinned to `now` while a visible approval
    /// prompt overrides this report, and on the first settle after that prompt
    /// clears.
    pub fn settle_approval_override(&mut self, scrape_overrides: bool, now: std::time::Instant) {
        if scrape_overrides || self.overridden_by_approval {
            self.quiet_since = self.quiet_since.max(now);
            self.overridden_by_approval = scrape_overrides;
        }
    }

    /// Whether this report has given way to output timing. Only a `Working`
    /// report from an agent with a
    /// [`crate::agent::AgentProfile::working_quiet_window`] (agy) yields, once
    /// the pane has been quiet that long, so a missing `Stop` can't pulse for
    /// the whole TTL. Every other report holds through prompt redraws, footer
    /// flushes after `Stop` and background-task updates until a newer report
    /// or its TTL, and `Blocked` is latched until settled (`Enter`, `Esc`, `^c`
    /// in `run_effects`, or a matching tool completion for a Codex question).
    pub fn yields_to_timing(
        &self,
        last_output_at: Option<std::time::Instant>,
        kind: crate::state::sessions::AgentKind,
        now: std::time::Instant,
    ) -> bool {
        self.working_quiet_expiry(last_output_at, kind)
            .is_some_and(|exp| now >= exp)
    }
}

impl super::TabInfo {
    fn is_blocked(&self) -> bool {
        (self.reported.as_ref()).is_some_and(|r| r.status == AgentActivity::Blocked)
    }

    /// Take over what the agent of `was` said and asked, this being the same
    /// tab after its program's time as a task.
    pub fn go_on_from(&mut self, was: Self) {
        self.running = was.running;
        self.fg_job = was.fg_job;
        self.agent_hint = was.agent_hint;
        self.reported = was.reported;
        self.last_reported = was.last_reported;
        self.last_report_ignored = was.last_report_ignored;
        self.turn_open = was.turn_open;
        self.held_waiting = was.held_waiting;
        self.questions = was.questions;
        self.behind = was.behind;
        self.scrape_status = was.scrape_status;
        self.scrape_waits_on = was.scrape_waits_on;
        self.scrape_dirty = was.scrape_dirty;
        self.recent_hook_events = was.recent_hook_events;
        self.status_hooks_at_spawn = was.status_hooks_at_spawn;
        self.program.go_on_from(was.program);
        self.claude_credential = was.claude_credential;
        if was.live_session_id.is_some() {
            self.live_session_id = was.live_session_id;
            self.claude_home = was.claude_home;
        }
        if was.codex_session_id.is_some() {
            self.codex_session_id = was.codex_session_id;
        }
    }

    /// What the main agent last said of itself, behind the red of a subagent's
    /// question too.
    pub fn own_report(&self) -> Option<&ReportedStatus> {
        self.behind.as_ref().or(self.reported.as_ref())
    }

    /// The report that one of `activity` comes after: a question's is the live
    /// one, and any other the main agent's own.
    pub fn met_by(&self, activity: AgentActivity) -> Option<&ReportedStatus> {
        if activity == AgentActivity::Blocked {
            self.reported.as_ref()
        } else {
            self.own_report()
        }
    }

    pub const fn own_report_mut(&mut self) -> Option<&mut ReportedStatus> {
        match &mut self.behind {
            Some(behind) => Some(behind),
            None => self.reported.as_mut(),
        }
    }

    /// Whether the dot is red for a subagent's question, among others perhaps.
    pub fn waits_on_a_subagent(&self) -> bool {
        self.is_blocked() && self.questions.a_subagent_waits()
    }

    /// Make `report`, which isn't `blocked`, the live one, or, while a
    /// subagent's question waits, the one behind it. Whether it is live.
    pub fn put_report(&mut self, report: ReportedStatus) -> bool {
        if self.waits_on_a_subagent() {
            self.behind = Some(report);
            return false;
        }
        self.behind = None;
        self.reported = Some(report);
        true
    }

    /// The red of `blocked` is off as far as `questions` goes: show the
    /// question that is in front now, or else what the main agent last said,
    /// `None` when that isn't known.
    pub fn after_a_question(&mut self) {
        if self.questions.none_open() {
            self.reported = self.behind.take();
            if self.reported.is_some() {
                self.later.heard();
            }
        } else if let Some(front) = self.questions.front() {
            self.reported = Some(front.clone());
        }
    }

    /// The main agent's report, from the hook's `event` if a hook sent it, says
    /// that none of its own questions waits
    /// ([`Questions::main_went_on`](crate::agent::turn_facts::Questions::main_went_on)).
    /// `followed`: whether the tab's session is.
    pub fn main_agent_went_on(&mut self, event: Option<&StatusHookEvent>, followed: bool) {
        // A `Stop` with no list at all can't name one that runs on.
        let listless =
            |e: &&StatusHookEvent| e.hook_event_name == "Stop" && e.background_tasks.is_none();
        let running = match event.filter(listless) {
            Some(_) => Some(&[][..]),
            None => event.and_then(StatusHookEvent::helpers),
        };
        self.questions.main_went_on(running, followed);
        let still_red = !self.questions.none_open();
        if self.is_blocked() && (still_red || self.behind.is_some()) {
            self.after_a_question();
        }
    }

    /// Count the question `report` asks beside those still open. A
    /// `Notification` is about one asked before it. A key that took the live
    /// report off settled them all. What the main agent last said stays behind
    /// a subagent's.
    pub(super) fn note_question(
        &mut self,
        report: &ReportedStatus,
        event: Option<&StatusHookEvent>,
        read: Option<Followed<'_>>,
    ) {
        // Only Claude Code's subagents are known to end. A failed turn asks
        // nothing for the subagent it was.
        let claude = self.agent().kind() == crate::state::sessions::AgentKind::Claude;
        let agent = event
            .filter(|event| claude && !event.is_stop_failure())
            .and_then(|event| event.agent_id.clone());
        if !self.is_blocked() {
            self.questions.settle();
            self.behind = self.reported.take().filter(|_| agent.is_some());
        }
        if event.is_none_or(|e| e.hook_event_name != "Notification") {
            let call = event.and_then(|event| event.call.clone());
            let tool = event.and_then(|event| event.tool_name.as_deref());
            // A form or a plan can run two hooks for its one call.
            let twice = tool.is_some_and(asks_itself)
                && self.questions.has(agent.as_deref(), call.as_ref());
            if !twice {
                let report = Some(report.clone());
                let asking = Asking {
                    agent,
                    call,
                    report,
                };
                self.questions.ask(asking, read);
            }
        }
    }
}
