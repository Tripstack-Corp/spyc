//! The lifecycle metadata a status hook reports, bounded and sanitized for
//! diagnostics: event names, tools and ids, never hook arguments or response
//! content. A pane keeps its last [`HISTORY_LIMIT`] events. The one piece of
//! tool input, a [`BlockedDetail`], rides the event to spyc, which takes it off
//! on arrival and keeps it only under `[notify] blocked_detail`. A question's
//! event has the hash of its call too ([`CallHash`]), which spyc keeps while
//! the question is open.

mod input;

pub use input::read_payload;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::call_hash::CallHash;

pub const HISTORY_LIMIT: usize = 8;
/// Cap on normalized metadata, not on raw hook arguments or responses.
pub const PAYLOAD_LIMIT: usize = 8192;
/// The most columns of a [`BlockedDetail`], the cut's count included.
const DETAIL_CHARS: usize = 60;

/// What the tool a blocked agent asks to use acts on, for `[notify]
/// blocked_detail` (off by default): Bash's own description of its command, or
/// the name of the file an edit or write is for. It is tool input, so spyc
/// holds it in memory only, while that option is on, and its `Debug` prints
/// none of it.
#[derive(Clone, PartialEq, Eq)]
pub struct BlockedDetail(String);

impl BlockedDetail {
    /// What `tool` acts on, from its input's `description` and file path:
    /// one line, at most [`DETAIL_CHARS`] long. Any other tool has none.
    pub fn of(tool: &str, description: Option<&str>, file: Option<&str>) -> Option<Self> {
        let text = match tool {
            "Bash" => description?,
            "Edit" | "MultiEdit" | "Write" | "NotebookEdit" => {
                std::path::Path::new(file?).file_name()?.to_str()?
            }
            _ => return None,
        };
        Self::from_text(text)
    }

    /// `text`'s first line, cleaned where it is made (#1868), since it
    /// reaches the HUD and a notification: [`spyc_jar::clean::shown`] in at
    /// most [`DETAIL_CHARS`] columns. `None` when nothing is left.
    pub fn from_text(text: &str) -> Option<Self> {
        let line = spyc_jar::clean::shown(text.lines().next()?, DETAIL_CHARS);
        (!line.is_empty()).then_some(Self(line))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for BlockedDetail {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("BlockedDetail(..)")
    }
}

impl Serialize for BlockedDetail {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}

/// Why agy's `Stop` ended the turn (`exa.hooks_pb.StopHookArgs` on agy 1.4.5:
/// `NO_TOOL_CALL`, `USER_CANCELED`, `ERROR`, `MAX_ITERATIONS`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum TerminationReason {
    #[serde(rename = "NO_TOOL_CALL")]
    NoToolCall,
    #[serde(rename = "USER_CANCELED")]
    UserCancelled,
    #[serde(rename = "ERROR")]
    Error,
    #[serde(rename = "MAX_ITERATIONS")]
    MaxIterations,
}

/// The API error Claude Code's `StopFailure` says ended the turn, from its
/// closed set (2.1.302).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StopError {
    AuthenticationFailed,
    OauthOrgNotAllowed,
    AccountOnHold,
    VerificationRequired,
    BillingError,
    RateLimit,
    Overloaded,
    InvalidRequest,
    ModelNotFound,
    ServerError,
    Unknown,
    MaxOutputTokens,
    CloudCredentialError,
}

impl StopError {
    pub fn from_wire(name: &str) -> Option<Self> {
        Self::deserialize(serde_json::Value::from(name)).ok()
    }

    const fn label(self) -> &'static str {
        match self {
            Self::AuthenticationFailed => "authentication failed",
            Self::OauthOrgNotAllowed => "organization not allowed",
            Self::AccountOnHold => "account on hold",
            Self::VerificationRequired => "verification required",
            Self::BillingError => "billing error",
            Self::RateLimit => "rate limit",
            Self::Overloaded => "API overloaded",
            Self::InvalidRequest => "invalid request",
            Self::ModelNotFound => "model not found",
            Self::ServerError => "API server error",
            Self::Unknown => "API error",
            Self::MaxOutputTokens => "output token limit",
            Self::CloudCredentialError => "cloud credentials",
        }
    }
}

/// How much work an agent says it has running in the background, by kind:
/// counts alone, never what any of it is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Background {
    pub shells: u32,
    /// Subagents.
    pub helpers: u32,
    /// The rest: monitors, or work whose kind the agent didn't say.
    pub other: u32,
}

impl Background {
    /// `2 shells, 1 helper`, and the rest as `1 other task`, or with neither as
    /// `1 background task`. `None` with nothing running.
    pub fn words(self) -> Option<String> {
        let rest = if self.shells == 0 && self.helpers == 0 {
            "background task"
        } else {
            "other task"
        };
        let parts: Vec<String> = [
            (self.shells, "shell"),
            (self.helpers, "helper"),
            (self.other, rest),
        ]
        .into_iter()
        .filter_map(|(n, one)| counted(n, one))
        .collect();
        (!parts.is_empty()).then(|| parts.join(", "))
    }
}

/// `1 shell`, `2 shells`; `None` for none.
fn counted(n: u32, one: &str) -> Option<String> {
    match n {
        0 => None,
        1 => Some(format!("1 {one}")),
        _ => Some(format!("{n} {one}s")),
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct StatusHookEvent {
    pub hook_event_name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub turn_id: Option<String>,
    /// The prompt whose turn Claude Code's event is from: a queued one's is
    /// the turn that runs as it is queued.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prompt_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_use_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub notification_type: Option<String>,
    /// Why agy's `Stop` ended the turn.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub termination_reason: Option<TerminationReason>,
    /// Whether agy's `Stop` payload reported the session as completely idle
    /// (`true`) or still waiting on background subagents, tasks or scheduled
    /// timers (`false`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fully_idle: Option<bool>,
    /// How many entries Claude Code's `Stop` payload listed as in-flight
    /// background work (shells, subagents, monitors); `None` when the payload
    /// has no such list, which is not the same as an empty one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub background_tasks: Option<u32>,
    /// How many of those are shells, and how many subagents; `None` for none.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub background_shells: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub background_helpers: Option<u32>,
    /// The ids of those subagents, when they can all be told ([`Self::helpers`]).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub helper_ids: Option<Vec<String>>,
    /// How many session-scoped wakeups (`CronCreate`, `ScheduleWakeup`,
    /// `/loop`) the same payload listed; `None` when it has no such list.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_crons: Option<u32>,
    /// The API error a Claude `StopFailure` ended the turn on.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<StopError>,
    /// What the tool acts on ([`BlockedDetail`]), carried from the hook to
    /// spyc, which takes it off the event on arrival and keeps it only while
    /// `[notify] blocked_detail` is on.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<BlockedDetail>,
    /// The subagent Claude Code's event is from; `None` for the main agent's,
    /// and where the payload doesn't say.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent_id: Option<String>,
    /// The call that a question's event is about. An older reporter sends none.
    #[serde(rename = "call_hash", skip_serializing_if = "Option::is_none")]
    pub call: Option<CallHash>,
}

impl StatusHookEvent {
    pub fn from_payload(payload: &str) -> Option<Self> {
        if payload.len() > PAYLOAD_LIMIT {
            return None;
        }
        Self::from_value(&serde_json::from_str::<Value>(payload).ok()?)
    }

    pub fn from_value(value: &Value) -> Option<Self> {
        let count = |key: &str| {
            value[key]
                .as_u64()
                .map(|n| u32::try_from(n).unwrap_or(u32::MAX))
        };
        Some(Self {
            hook_event_name: identifier(&value["hook_event_name"], 64)?,
            tool_name: identifier(&value["tool_name"], 128),
            turn_id: identifier(&value["turn_id"], 128),
            prompt_id: identifier(&value["prompt_id"], 128),
            tool_use_id: identifier(&value["tool_use_id"], 128),
            notification_type: identifier(&value["notification_type"], 64),
            termination_reason: TerminationReason::deserialize(&value["termination_reason"]).ok(),
            fully_idle: value["fully_idle"].as_bool(),
            background_tasks: count("background_tasks"),
            background_shells: count("background_shells"),
            background_helpers: count("background_helpers"),
            helper_ids: identifiers(&value["helper_ids"]),
            session_crons: count("session_crons"),
            error: StopError::deserialize(&value["error"]).ok(),
            detail: value["detail"].as_str().and_then(BlockedDetail::from_text),
            agent_id: identifier(&value["agent_id"], 128),
            call: value["call_hash"].as_str().and_then(CallHash::from_wire),
        })
    }

    /// Whether this is Claude Code's turn end on an API error.
    pub fn is_stop_failure(&self) -> bool {
        self.hook_event_name == "StopFailure"
    }

    /// Why a turn that ended on an API error stopped: "stopped: rate limit".
    pub fn failure_note(&self) -> Option<String> {
        self.is_stop_failure().then(|| {
            format!(
                "stopped: {}",
                self.error.unwrap_or(StopError::Unknown).label()
            )
        })
    }

    /// What a `blocked` report from this event waits on: why the turn failed,
    /// else the tool it names ([`asked_about`]).
    pub fn blocked_on(&self) -> Option<String> {
        self.failure_note()
            .or_else(|| self.tool_name.as_deref().map(asked_about))
    }

    /// Whether agy's `Stop` ended because the user cancelled the turn.
    pub fn user_cancelled(&self) -> bool {
        self.termination_reason == Some(TerminationReason::UserCancelled)
    }

    /// Whether the agent said work it started will wake it again: `Some(true)`
    /// when Claude Code's lists have an entry or agy reported `fullyIdle:
    /// false`, `Some(false)` when the payload carried those fields and nothing
    /// is pending, `None` when it carried neither.
    pub fn wakes_pending(&self) -> Option<bool> {
        match (self.background_tasks, self.session_crons) {
            (None, None) => self.fully_idle.map(|idle| !idle),
            (tasks, crons) => Some(tasks.unwrap_or(0) > 0 || crons.unwrap_or(0) > 0),
        }
    }

    /// The background work the payload listed; `None` when it had no such list.
    pub fn background(&self) -> Option<Background> {
        let tasks = self.background_tasks?;
        let shells = self.background_shells.unwrap_or(0);
        let helpers = self.background_helpers.unwrap_or(0);
        Some(Background {
            shells,
            helpers,
            other: tasks.saturating_sub(shells.saturating_add(helpers)),
        })
    }

    /// The ids of the subagents the payload listed as running; `None` when it
    /// had no such list, or they can't all be told.
    pub fn helpers(&self) -> Option<&[String]> {
        self.background_tasks?;
        let ids = self.helper_ids.as_deref().unwrap_or_default();
        (ids.len() == self.background_helpers.unwrap_or(0) as usize).then_some(ids)
    }

    /// What the pending wakes are, for a hook-inferred `waiting`'s note:
    /// "2 shells, 1 helper", "1 scheduled wakeup", both, or "background work"
    /// when agy reports `fullyIdle: false`.
    pub fn wakes_summary(&self) -> Option<String> {
        let parts: Vec<String> = [
            self.background().and_then(Background::words),
            counted(self.session_crons.unwrap_or(0), "scheduled wakeup"),
        ]
        .into_iter()
        .flatten()
        .collect();
        if !parts.is_empty() {
            Some(parts.join(", "))
        } else if self.fully_idle == Some(false) {
            Some("background work".to_string())
        } else {
            None
        }
    }
}

/// Whether `tool` is itself a question to the user, so that a call of it may
/// start before it is answered.
pub fn asks_itself(tool: &str) -> bool {
    matches!(&*asked_about(tool), "question" | "plan")
}

/// What a question about `tool` is said to be about. `question` and `plan`
/// stand for the tools that ask, and `mcp` for another server's tool, as in the
/// HUD's tools row.
pub fn asked_about(tool: &str) -> String {
    match tool {
        "AskUserQuestion" | "request_user_input" | "ask_question" => "question".into(),
        "ExitPlanMode" => "plan".into(),
        _ => crate::agent::claude_metrics::records::tool_name(tool.to_owned()),
    }
}

fn identifier(value: &Value, limit: usize) -> Option<String> {
    let text = value.as_str()?;
    (!text.is_empty()
        && text.len() <= limit
        && text
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"_.:/-".contains(&byte)))
    .then(|| text.to_string())
}

fn identifiers(value: &Value) -> Option<Vec<String>> {
    let each = value.as_array()?.iter();
    each.map(|id| identifier(id, 128)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// #1868: what a blocked tool acts on reaches the HUD and a desktop or
    /// OSC 9 notification, so it is cleaned where it is made.
    #[test]
    fn a_blocked_detail_escapes_format_characters() {
        let detail = BlockedDetail::from_text("Run \u{202e}tset eht\u{200b}\nsecond line")
            .expect("a first line");
        assert_eq!(detail.as_str(), r"Run \u{202e}tset eht\u{200b}");
    }

    /// Each kind of background work is counted by itself, the rest together. A
    /// count nobody gave is none at all, not a 0.
    #[test]
    fn background_work_is_counted_by_kind() {
        let words = |tasks: Value, shells: Value, helpers: Value| {
            let event = StatusHookEvent::from_value(&json!({
                "hook_event_name": "Stop", "background_tasks": tasks,
                "background_shells": shells, "background_helpers": helpers
            }));
            let work = event.expect("an event").background();
            work.map(|work| work.words().unwrap_or_default())
        };
        let none = Value::Null;
        for (tasks, shells, helpers, says) in [
            (json!(1), json!(1), none.clone(), Some("1 shell")),
            (
                json!(5),
                json!(2),
                json!(1),
                Some("2 shells, 1 helper, 2 other tasks"),
            ),
            (json!(3), none.clone(), json!(3), Some("3 helpers")),
            (
                json!(2),
                none.clone(),
                none.clone(),
                Some("2 background tasks"),
            ),
            (json!(0), none.clone(), none.clone(), Some("")),
            (none.clone(), json!(2), none, None),
        ] {
            let found = words(tasks, shells, helpers);
            assert_eq!(found.as_deref(), says);
        }
    }

    #[test]
    fn status_hook_metadata_preserves_correlation_fields_without_content() {
        let payload = json!({
            "hook_event_name": "PostToolUse", "tool_name": "request_user_input",
            "turn_id": "turn-1", "tool_use_id": "call_1",
            "tool_input": {"questions": ["private-question"]},
            "tool_response": "private-answer", "prompt": "private-prompt",
            "cwd": "/private/project", "last_assistant_message": "private-response"
        });
        let event = StatusHookEvent::from_payload(&payload.to_string()).unwrap();
        assert_eq!(
            serde_json::to_value(event).unwrap(),
            json!({
                "hook_event_name": "PostToolUse", "tool_name": "request_user_input",
                "turn_id": "turn-1", "tool_use_id": "call_1"
            })
        );
    }

    #[test]
    fn status_hook_metadata_does_not_invent_permission_call_ids() {
        let event = StatusHookEvent::from_value(&json!({
            "hook_event_name": "PermissionRequest", "tool_name": "Bash", "turn_id": "turn-1",
            "tool_input": {"command": "private-command"}
        }))
        .unwrap();
        assert_eq!(event.tool_use_id, None);
        assert_eq!(event.tool_name.as_deref(), Some("Bash"));
    }

    #[test]
    fn status_hook_metadata_bounds_and_sanitizes_untrusted_fields() {
        for value in [
            json!(null),
            json!([]),
            json!({}),
            json!({"hook_event_name": 7}),
            json!({"hook_event_name": "Stop\u{1b}[31m"}),
            json!({"hook_event_name": "x".repeat(65)}),
        ] {
            assert!(StatusHookEvent::from_value(&value).is_none(), "{value}");
        }
        let event = StatusHookEvent::from_value(&json!({
            "hook_event_name": "FutureEvent", "tool_name": "\u{1b}[31m", "turn_id": "x".repeat(129),
            "tool_use_id": "has\nnewline", "notification_type": "idle_prompt"
        }))
        .unwrap();
        assert_eq!(event.tool_name, None);
        assert_eq!(event.turn_id, None);
        assert_eq!(event.tool_use_id, None);
        assert_eq!(event.notification_type.as_deref(), Some("idle_prompt"));
        assert!(StatusHookEvent::from_payload("{partial").is_none());
        assert!(StatusHookEvent::from_payload(&" ".repeat(PAYLOAD_LIMIT + 1)).is_none());
    }

    #[test]
    fn agy_hook_metadata_infers_event_names_and_roundtrips_through_wire_json() {
        let parse = |raw: &str| {
            let normalized = read_payload(raw.as_bytes()).unwrap();
            let event = StatusHookEvent::from_payload(&normalized).unwrap();
            let wire = serde_json::to_value(&event).unwrap();
            assert_eq!(StatusHookEvent::from_value(&wire).as_ref(), Some(&event));
            (event, wire)
        };

        let (pre, wire) = parse(
            r#"{"conversationId":"conv-1","invocationNum":3,"initialNumSteps":10,"modelName":"auto"}"#,
        );
        assert_eq!(wire, json!({"hook_event_name": "PreInvocation"}));
        assert_eq!(pre.wakes_pending(), None);

        let (_, wire) = parse(
            r#"{"conversationId":"conv-1","toolCall":{"name":"ask_question","args":{"questions":["private"]}},"stepIdx":19}"#,
        );
        assert_eq!(
            wire,
            json!({"hook_event_name": "PreToolUse", "tool_name": "ask_question"})
        );

        let (waiting_stop, wire) = parse(
            r#"{"conversationId":"conv-1","executionNum":1,"terminationReason":"NO_TOOL_CALL","error":"","fullyIdle":false}"#,
        );
        assert_eq!(
            wire,
            json!({
                "hook_event_name": "Stop",
                "termination_reason": "NO_TOOL_CALL",
                "fully_idle": false
            })
        );
        assert_eq!(waiting_stop.wakes_pending(), Some(true));
        assert!(!waiting_stop.user_cancelled());
        assert_eq!(
            waiting_stop.wakes_summary().as_deref(),
            Some("background work")
        );

        let (idle_stop, _) = parse(
            r#"{"conversationId":"conv-1","executionNum":1,"terminationReason":"USER_CANCELED","error":"cancelled","fullyIdle":true}"#,
        );
        assert!(idle_stop.user_cancelled());
        assert_eq!(idle_stop.wakes_pending(), Some(false));
        assert_eq!(idle_stop.wakes_summary(), None);
    }
}
