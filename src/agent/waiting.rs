//! How a live `waiting` report meets the reports that follow it.
//!
//! `waiting` is "not your turn, not finished": the agent ended its turn while
//! background work it started is still running, and resumes when that work
//! wakes it. Every agent's `Stop` hook reports `done` at a turn end, so without
//! a rule here the hook would erase a `waiting` as soon as the turn that
//! reported it ended. Claude Code's and agy's `Stop` say whether work is
//! pending, and the reporter turns that `done` into `waiting` itself
//! (`mcp::effective_report_state`). Codex's `Stop` can't say, so a
//! self-reported `waiting` absorbs the one `done` that ends its own turn.
//!
//! A `waiting` the agent reports while its turn is still open (starting a
//! background watch and carrying on) is held until that turn ends: until
//! then the agent is working. The hooks say when a turn opens and ends, so an
//! agent without them has no open turn and its `waiting` applies at once.
//!
//! A cancel ends the turn too: Codex's `Interrupt` and agy's cancelled `Stop`
//! report `idle`. Cancelling a turn stops nothing running in the background,
//! so a cancel meets a `waiting` as the turn's `done` would. Claude Code
//! reports no cancel (`Stop` doesn't fire on an interrupt), so its turn ends
//! at its next `Stop`.

use std::time::Instant;

use crate::agent::status_hook::{BlockedDetail, StatusHookEvent};
use crate::pane::{AgentActivity, ReportedStatus};

/// Where a report came from.
#[derive(Clone, Copy, Debug)]
pub enum Origin<'a> {
    /// The agent's own `report_status` call, or a Lua script's.
    Agent,
    /// spyc's status hook, with the event's metadata when the payload named it.
    Hook(Option<&'a StatusHookEvent>),
}

/// What a report does to a live `waiting` report.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// It replaces the live report.
    Apply,
    /// It ends the turn that reported `waiting`. The live report stays,
    /// marked so that the next turn's end applies.
    AbsorbTurnEnd,
    /// It says nothing new about the pending work, so the live report stays.
    Absorb,
}

impl Verdict {
    /// Why the report was recorded but not applied, for the diagnostics.
    pub const fn ignored_because(self) -> Option<&'static str> {
        match self {
            Self::Apply => None,
            Self::AbsorbTurnEnd => Some("ends the turn that reported waiting"),
            Self::Absorb => Some("background work is still pending"),
        }
    }
}

/// Whether the agent's turn is open after a hook report of `incoming`: a
/// prompt opens it, the turn's end or a cancel's `idle` closes it, and
/// anything in between, a question or Claude Code's idle nudge, leaves it as
/// it was.
pub fn turn_open_after(
    open: bool,
    incoming: AgentActivity,
    event: Option<&StatusHookEvent>,
) -> bool {
    if event.is_some_and(|e| e.hook_event_name == "Notification") {
        return open;
    }
    if event.is_some_and(StatusHookEvent::is_stop_failure) {
        return false;
    }
    match incoming {
        AgentActivity::Working => true,
        AgentActivity::Done | AgentActivity::Waiting | AgentActivity::Idle => false,
        _ => open,
    }
}

/// Why a `StopFailure` that ended no turn is recorded but not applied.
pub const OUTSIDE_A_TURN: &str = "an API error outside a turn";

/// Whether a `StopFailure` arrived after the turn already ended, so a request
/// outside any turn failed and nothing waits on the user. A tab with no report
/// yet may be in a turn spyc never saw start, so its `StopFailure` counts.
pub fn failed_outside_a_turn(
    live: Option<&ReportedStatus>,
    turn_open: bool,
    event: Option<&StatusHookEvent>,
) -> bool {
    event.is_some_and(StatusHookEvent::is_stop_failure)
        && !turn_open
        && live.is_some_and(|r| {
            matches!(
                r.status,
                AgentActivity::Done | AgentActivity::Idle | AgentActivity::Waiting
            )
        })
}

/// Whether a report is the agent's own `waiting` sent while its turn is open,
/// which is held until the turn ends rather than shown at once.
pub fn held_for_turn_end(incoming: AgentActivity, origin: Origin<'_>, turn_open: bool) -> bool {
    turn_open && incoming == AgentActivity::Waiting && matches!(origin, Origin::Agent)
}

/// The tab's report, when it is a `waiting` that hasn't expired.
fn live_waiting(live: Option<&ReportedStatus>, now: Instant) -> Option<&ReportedStatus> {
    live.filter(|r| r.status == AgentActivity::Waiting && now < r.expiry)
}

/// How a report of `incoming` from `origin` meets the tab's `live` report.
///
/// Only a hook's turn end, its `done` or a cancel's `idle`, is held back,
/// since only a hook reports a turn end the agent didn't choose to. The
/// agent's own reports always apply, and so does any other hook state: a new
/// prompt (`working`) means the agent woke, and a question (`blocked`) needs
/// the user more than the wait does.
pub fn meet(
    live: Option<&ReportedStatus>,
    incoming: AgentActivity,
    origin: Origin<'_>,
    now: Instant,
) -> Verdict {
    let Some(live) = live_waiting(live, now) else {
        return Verdict::Apply;
    };
    let Origin::Hook(event) = origin else {
        return Verdict::Apply;
    };
    if !matches!(incoming, AgentActivity::Done | AgentActivity::Idle) {
        return Verdict::Apply;
    }
    // Claude's idle nudge, which the reporter turns from `blocked` into `done`.
    if event.is_some_and(|e| e.hook_event_name == "Notification") {
        return Verdict::Absorb;
    }
    match event.and_then(StatusHookEvent::wakes_pending) {
        // The agent itself says nothing will wake it.
        Some(false) => Verdict::Apply,
        Some(true) => Verdict::Absorb,
        None if live.turn_end_absorbed => Verdict::Apply,
        None => Verdict::AbsorbTurnEnd,
    }
}

/// The agent's own words on the tab's live `waiting`, not a hook's count.
fn own_words(live: Option<&ReportedStatus>, now: Instant) -> Option<String> {
    let live = live_waiting(live, now).filter(|r| !r.note_is_hooks)?;
    live.note.clone()
}

/// Give `received` its note ([`note_for`]), whose words it is and the prompt it
/// is about: the hook's, else the live report's.
pub fn take_note(
    received: &mut ReportedStatus,
    live: Option<&ReportedStatus>,
    note: Option<String>,
    event: Option<&StatusHookEvent>,
    now: Instant,
) {
    received.note_is_hooks = note.is_none() && own_words(live, now).is_none();
    received.note = note_for(live, received.status, note, event, now);
    received.prompt = event
        .and_then(|event| event.prompt_id.clone())
        .or_else(|| live?.prompt.clone());
}

/// The note an applied report keeps: its own, else, for a `waiting` that
/// follows a live `waiting`, the agent's own words there, else what the hook
/// said is pending, else what an earlier one did; for a turn that ended on an
/// API error, which error. The agent's words outrank the hook's, and a hook's
/// newer count the one before it.
pub fn note_for(
    live: Option<&ReportedStatus>,
    incoming: AgentActivity,
    note: Option<String>,
    event: Option<&StatusHookEvent>,
    now: Instant,
) -> Option<String> {
    if note.is_some() {
        return note;
    }
    match incoming {
        AgentActivity::Waiting => own_words(live, now)
            .or_else(|| event.and_then(StatusHookEvent::wakes_summary))
            .or_else(|| live_waiting(live, now)?.note.clone()),
        AgentActivity::Blocked => event.and_then(StatusHookEvent::failure_note),
        _ => None,
    }
}

/// What a hook's `blocked` report waits on, from the event's metadata alone:
/// a desktop ping can leave the machine, so the agent's own note never names
/// it. An event that names nothing, as Claude's `permission_prompt`
/// notification, follows the request it is about, so it keeps the live
/// block's label. Only a `blocked` report has one.
pub fn blocked_on(
    live: Option<&ReportedStatus>,
    incoming: AgentActivity,
    event: Option<&StatusHookEvent>,
) -> Option<String> {
    let event = event.filter(|_| incoming == AgentActivity::Blocked)?;
    event.blocked_on().or_else(|| live?.blocked_on.clone())
}

/// Whether an applied report of `incoming` is news to the user, so that it
/// ends the "later" they gave the agent's last one: a request or a finish,
/// though worded as the `live` report is, or any other state. A
/// `Notification` is about what came before it, so it isn't.
pub fn says_something_new(
    live: Option<&ReportedStatus>,
    incoming: AgentActivity,
    event: Option<&StatusHookEvent>,
) -> bool {
    let notice = event.is_some_and(|e| e.hook_event_name == "Notification");
    let asks = matches!(incoming, AgentActivity::Blocked | AgentActivity::Done);
    !notice && (asks || live.is_none_or(|live| live.status != incoming))
}

/// Take the detail off a hook's `event` as it arrives, so the tab's hook
/// history never holds it, and return it only when `keep` (`[notify]
/// blocked_detail`) says to: tool input, kept in memory only.
pub fn take_detail(event: Option<&mut StatusHookEvent>, keep: bool) -> Option<BlockedDetail> {
    event?.detail.take().filter(|_| keep)
}

/// What the tool a `blocked` report waits on acts on, when `[notify]
/// blocked_detail` let the report keep it (`detail`): the event's own, or for
/// an event that names nothing, as [`blocked_on`] does, the live block's.
pub fn blocked_detail(
    live: Option<&ReportedStatus>,
    incoming: AgentActivity,
    event: Option<&StatusHookEvent>,
    detail: Option<BlockedDetail>,
) -> Option<BlockedDetail> {
    let event = event.filter(|_| incoming == AgentActivity::Blocked)?;
    if event.blocked_on().is_some() {
        detail
    } else {
        live?.blocked_detail.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::{AgentActivity, Origin, ReportedStatus, StatusHookEvent, Verdict, meet, note_for};
    use crate::agent::status_hook::TerminationReason;
    use std::time::{Duration, Instant};

    use AgentActivity::{Blocked, Done, Idle, Waiting, Working};

    fn report(status: AgentActivity, now: Instant) -> ReportedStatus {
        ReportedStatus::new(status, now, now + Duration::from_secs(3600))
    }

    fn event(name: &str, tasks: Option<u32>, crons: Option<u32>) -> StatusHookEvent {
        StatusHookEvent {
            hook_event_name: name.into(),
            tool_name: None,
            turn_id: None,
            prompt_id: None,
            tool_use_id: None,
            notification_type: None,
            termination_reason: None,
            fully_idle: None,
            background_tasks: tasks,
            background_shells: None,
            background_helpers: None,
            helper_ids: None,
            session_crons: crons,
            error: None,
            detail: None,
            agent_id: None,
            call: None,
        }
    }

    #[test]
    fn a_prompt_opens_the_turn_its_end_closes_it_and_nothing_between_moves_it() {
        use super::turn_open_after;
        let prompt = event("UserPromptSubmit", None, None);
        let stop = event("Stop", Some(1), Some(0));
        let nudge = event("Notification", None, None);
        let question = event("PreToolUse", None, None);
        assert!(turn_open_after(false, Working, Some(&prompt)));
        assert!(turn_open_after(false, Working, None), "unattributed hook");
        for end in [Done, Waiting] {
            assert!(!turn_open_after(true, end, Some(&stop)), "{end:?}");
            assert!(!turn_open_after(true, end, None), "{end:?}: unattributed");
        }
        for open in [true, false] {
            assert_eq!(turn_open_after(open, Blocked, Some(&question)), open);
            assert_eq!(
                turn_open_after(open, Done, Some(&nudge)),
                open,
                "Claude Code's idle nudge, reported as done, ends no turn"
            );
            assert_eq!(turn_open_after(open, Blocked, Some(&nudge)), open);
        }
    }

    /// A `StopFailure` after a turn end ended nothing; one during a turn, on a
    /// question, or before spyc has any report for the tab still applies.
    #[test]
    fn only_a_stop_failure_after_a_turn_end_is_outside_a_turn() {
        use super::failed_outside_a_turn;
        let at = Instant::now();
        let live = |status| ReportedStatus::new(status, at, at);
        let failure = StatusHookEvent::from_value(&serde_json::json!({
            "hook_event_name": "StopFailure", "error": "server_error"
        }))
        .unwrap();
        let stop =
            StatusHookEvent::from_value(&serde_json::json!({"hook_event_name": "Stop"})).unwrap();
        for status in [Done, Idle, Waiting] {
            assert!(
                failed_outside_a_turn(Some(&live(status)), false, Some(&failure)),
                "{status:?}"
            );
            assert!(
                !failed_outside_a_turn(Some(&live(status)), true, Some(&failure)),
                "{status:?}: open"
            );
        }
        assert!(!failed_outside_a_turn(
            Some(&live(Blocked)),
            false,
            Some(&failure)
        ));
        assert!(!failed_outside_a_turn(
            Some(&live(Working)),
            false,
            Some(&failure)
        ));
        assert!(
            !failed_outside_a_turn(None, false, Some(&failure)),
            "no report yet"
        );
        assert!(!failed_outside_a_turn(
            Some(&live(Done)),
            false,
            Some(&stop)
        ));
        assert!(!failed_outside_a_turn(Some(&live(Done)), false, None));
    }

    /// A turn that ends on an API error is over, though it reports `blocked`;
    /// its note names the error, or says only that one ended it.
    #[test]
    fn a_failed_turn_ends_the_turn_and_its_note_names_the_error() {
        let failed = |error: Option<&str>| {
            StatusHookEvent::from_value(&serde_json::json!({
                "hook_event_name": "StopFailure", "error": error
            }))
            .unwrap()
        };
        let rate_limit = failed(Some("rate_limit"));
        assert!(!super::turn_open_after(true, Blocked, Some(&rate_limit)));
        let now = Instant::now();
        assert_eq!(
            note_for(None, Blocked, None, Some(&rate_limit), now).as_deref(),
            Some("stopped: rate limit")
        );
        assert_eq!(
            note_for(None, Blocked, None, Some(&failed(None)), now).as_deref(),
            Some("stopped: API error")
        );
        assert_eq!(
            note_for(
                None,
                Blocked,
                Some("my words".into()),
                Some(&rate_limit),
                now
            )
            .as_deref(),
            Some("my words"),
            "the agent's own note outranks the hook's"
        );
        let question = event("PreToolUse", None, None);
        assert_eq!(note_for(None, Blocked, None, Some(&question), now), None);
    }

    fn agy_cancel(fully_idle: Option<bool>) -> StatusHookEvent {
        StatusHookEvent {
            termination_reason: Some(TerminationReason::UserCancelled),
            fully_idle,
            ..event("Stop", None, None)
        }
    }

    #[test]
    fn a_cancel_ends_the_turn() {
        use super::turn_open_after;
        let interrupt = event("Interrupt", None, None);
        for cancel in [Some(&interrupt), Some(&agy_cancel(Some(true))), None] {
            assert!(!turn_open_after(true, Idle, cancel), "{cancel:?}");
            assert!(!turn_open_after(false, Idle, cancel), "{cancel:?}");
        }
    }

    /// Cancelling a turn stops nothing running in the background, so a cancel
    /// meets a live wait as the turn's `done` does.
    #[test]
    fn a_cancel_meets_a_live_wait_as_its_turn_end() {
        let now = Instant::now();
        let interrupt = event("Interrupt", None, None);
        let mut live = report(Waiting, now);
        assert_eq!(
            meet(Some(&live), Idle, Origin::Hook(Some(&interrupt)), now),
            Verdict::AbsorbTurnEnd,
            "Codex's Interrupt can't say whether work is pending"
        );
        assert_eq!(
            meet(Some(&live), Idle, Origin::Hook(None), now),
            Verdict::AbsorbTurnEnd,
            "unattributed"
        );
        assert_eq!(
            meet(
                Some(&live),
                Idle,
                Origin::Hook(Some(&agy_cancel(Some(true)))),
                now
            ),
            Verdict::Apply,
            "agy's cancelled Stop says nothing will wake it"
        );
        assert_eq!(
            meet(
                Some(&live),
                Idle,
                Origin::Hook(Some(&agy_cancel(Some(false)))),
                now
            ),
            Verdict::Absorb,
            "work is still pending"
        );
        live.turn_end_absorbed = true;
        assert_eq!(
            meet(Some(&live), Idle, Origin::Hook(Some(&interrupt)), now),
            Verdict::Apply,
            "the wait already outlasted its own turn's end"
        );
    }

    #[test]
    fn only_the_agents_own_waiting_inside_an_open_turn_is_held() {
        use super::held_for_turn_end;
        let stop = event("Stop", Some(1), Some(0));
        assert!(held_for_turn_end(Waiting, Origin::Agent, true));
        assert!(
            !held_for_turn_end(Waiting, Origin::Agent, false),
            "no turn open"
        );
        assert!(
            !held_for_turn_end(Waiting, Origin::Hook(Some(&stop)), true),
            "a hook's waiting is the turn's end"
        );
        for other in [Working, Blocked, Done, Idle] {
            assert!(!held_for_turn_end(other, Origin::Agent, true), "{other:?}");
        }
    }

    /// The case the state exists for: a codex `Stop` (or an older agy `Stop`
    /// without `fullyIdle`), which can't say whether work is pending, arrives
    /// right after the agent reported `waiting`. That one is held; the next
    /// turn's `Stop` is not.
    #[test]
    fn a_waiting_report_absorbs_the_turn_end_that_follows_it_once() {
        let now = Instant::now();
        let stop = event("Stop", None, None);
        let mut live = report(Waiting, now);
        assert_eq!(
            meet(Some(&live), Done, Origin::Hook(Some(&stop)), now),
            Verdict::AbsorbTurnEnd
        );
        live.turn_end_absorbed = true;
        assert_eq!(
            meet(Some(&live), Done, Origin::Hook(Some(&stop)), now),
            Verdict::Apply,
            "a later Stop means the agent resumed and finished"
        );
        live.turn_end_absorbed = false;
        assert_eq!(
            meet(Some(&live), Done, Origin::Hook(None), now),
            Verdict::AbsorbTurnEnd,
            "a hook payload with no event name is still a turn end"
        );
    }

    #[test]
    fn claude_code_stop_decides_for_itself_whether_work_is_pending() {
        let now = Instant::now();
        let live = report(Waiting, now);
        for (tasks, crons) in [(Some(0), Some(0)), (Some(0), None), (None, Some(0))] {
            assert_eq!(
                meet(
                    Some(&live),
                    Done,
                    Origin::Hook(Some(&event("Stop", tasks, crons))),
                    now
                ),
                Verdict::Apply,
                "empty lists ({tasks:?}, {crons:?}): nothing will wake it"
            );
        }
        assert_eq!(
            meet(
                Some(&live),
                Done,
                Origin::Hook(Some(&event("Stop", Some(1), Some(0)))),
                now
            ),
            Verdict::Absorb
        );
        assert_eq!(
            meet(
                Some(&live),
                Done,
                Origin::Hook(Some(&event("Notification", None, None))),
                now
            ),
            Verdict::Absorb,
            "Claude's idle nudge is not a turn end"
        );
    }

    #[test]
    fn only_a_hook_turn_end_against_a_live_waiting_is_held_back() {
        let now = Instant::now();
        let stop = event("Stop", None, None);
        let live = report(Waiting, now);
        assert_eq!(meet(Some(&live), Done, Origin::Agent, now), Verdict::Apply);
        assert_eq!(meet(Some(&live), Idle, Origin::Agent, now), Verdict::Apply);
        for incoming in [Working, Blocked, Waiting] {
            assert_eq!(
                meet(Some(&live), incoming, Origin::Hook(Some(&stop)), now),
                Verdict::Apply,
                "{incoming:?}"
            );
        }
        for other in [Working, Done, Idle, Blocked] {
            assert_eq!(
                meet(
                    Some(&report(other, now)),
                    Done,
                    Origin::Hook(Some(&stop)),
                    now
                ),
                Verdict::Apply,
                "a live {other:?} report"
            );
        }
        assert_eq!(
            meet(None, Done, Origin::Hook(Some(&stop)), now),
            Verdict::Apply
        );
        let expired = ReportedStatus::new(Waiting, now, now);
        assert_eq!(
            meet(Some(&expired), Done, Origin::Hook(Some(&stop)), now),
            Verdict::Apply,
            "an expired waiting holds nothing back"
        );
    }

    #[test]
    fn a_waiting_note_is_the_agents_words_before_the_hooks_count() {
        let now = Instant::now();
        let stop = event("Stop", Some(2), Some(1));
        let mut live = report(Waiting, now);
        live.note = Some("CI on #641".into());
        let note = |live: Option<&ReportedStatus>, incoming, own: Option<&str>| {
            note_for(live, incoming, own.map(String::from), Some(&stop), now)
        };

        assert_eq!(
            note(Some(&live), Waiting, Some("deploy")).as_deref(),
            Some("deploy")
        );
        assert_eq!(
            note(Some(&live), Waiting, None).as_deref(),
            Some("CI on #641")
        );
        assert_eq!(
            note(None, Waiting, None).as_deref(),
            Some("2 background tasks, 1 scheduled wakeup")
        );
        assert_eq!(note(Some(&live), Done, None), None, "only waiting inherits");
        assert_eq!(
            note_for(
                None,
                Waiting,
                None,
                Some(&event("Stop", Some(1), None)),
                now
            )
            .as_deref(),
            Some("1 background task")
        );
        assert_eq!(note_for(None, Waiting, None, None, now), None);
    }
}
