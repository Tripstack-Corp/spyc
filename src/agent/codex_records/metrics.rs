//! Metrics projection of the shared rollout vocabulary. No conversation content
//! is copied: callers retain only these bounded numeric fields and labels. The
//! structs below name every field that is read; nothing else of a line is built.

use jiff::Timestamp;

use crate::agent::codex_metrics::{LimitState, Mode, Tokens, Tool, ToolStatus};
use crate::agent::lenient::{Object, Skipped, read, records};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    Usage {
        at: Timestamp,
        turn_id: String,
        request: Option<Tokens>,
        turn: Option<Tokens>,
        thread: Option<Tokens>,
    },
    Legacy {
        at: Timestamp,
        last: Option<Tokens>,
        thread: Option<Tokens>,
        window: Option<u64>,
        bucket: Option<String>,
        limits: Option<LimitState>,
    },
    Context {
        at: Timestamp,
        turn_id: Option<String>,
        mode: Mode,
    },
    Compacted {
        at: Timestamp,
        number: Option<u64>,
    },
    Tool {
        id: String,
        tool: Tool,
    },
}

records! {
    struct Record {
        "type" => kind: Option<String>,
        "timestamp" => timestamp: Option<String>,
        "payload" => payload: Payload,
    }

    /// The fields of every record kind that is read.
    struct Payload {
        "type" => kind: Option<String>,
        "thread_id" => thread_id: Option<String>,
        "session_id" => session_id: Option<String>,
        "turn_id" => turn_id: Option<String>,
        "usage" => usage: Counts,
        "turn_token_usage" => turn_usage: Counts,
        "thread_token_usage" => thread_usage: Counts,
        "info" => info: Info,
        "rate_limits" => rate_limits: Object<RateLimits>,
        "model" => model: Option<String>,
        "effort" => effort: Option<String>,
        "approval_policy" => approval: Option<String>,
        "sandbox_policy" => sandbox: Sandbox,
        "window_number" => window_number: Option<u64>,
        "item" => item: Item,
        "call_id" => call_id: Option<String>,
        "id" => id: Option<String>,
        "name" => name: Option<String>,
    }

    struct Counts {
        "input_tokens" => input: Option<u64>,
        "cached_input_tokens" => cached_input: Option<u64>,
        "cache_write_input_tokens" => cache_write_input: Option<u64>,
        "output_tokens" => output: Option<u64>,
        "reasoning_output_tokens" => reasoning_output: Option<u64>,
        "total_tokens" => total: Option<u64>,
    }

    struct Info {
        "last_token_usage" => last: Counts,
        "total_token_usage" => total: Counts,
        "model_context_window" => window: Option<u64>,
    }

    struct RateLimits {
        "limit_id" => limit_id: Option<String>,
        "primary" => primary: Object<Skipped>,
        "secondary" => secondary: Object<Skipped>,
    }

    struct Sandbox {
        "type" => kind: Option<String>,
    }

    struct Item {
        "type" => kind: Option<String>,
        "call_id" => call_id: Option<String>,
        "id" => id: Option<String>,
        "server" => server: Option<String>,
        "tool" => tool: Option<String>,
        "status" => status: Option<String>,
        "error" => error: Object<Skipped>,
        "exit_code" => exit_code: Option<i64>,
        "started_at_ms" => started_at_ms: Option<u64>,
        "completed_at_ms" => completed_at_ms: Option<u64>,
    }
}

/// The event the record on `line` contributes to `expected_thread`.
pub fn decode(line: &[u8], expected_thread: &str) -> Option<Event> {
    let record: Record = read(line)?;
    let at = record.timestamp?.parse::<Timestamp>().ok()?;
    let payload = record.payload;
    let (thread, session) = (payload.thread_id.as_deref(), payload.session_id.as_deref());
    if [thread, session]
        .into_iter()
        .flatten()
        .any(|id| id != expected_thread)
    {
        return None;
    }
    match (record.kind.as_deref()?, payload.kind.as_deref()) {
        ("token_usage_record", _) => {
            // Any other id was refused above.
            thread.and(session)?;
            Some(Event::Usage {
                at,
                turn_id: bounded_id(payload.turn_id)?,
                request: tokens(&payload.usage),
                turn: tokens(&payload.turn_usage),
                thread: tokens(&payload.thread_usage),
            })
        }
        ("event_msg", Some("token_count")) => {
            let limits = payload.rate_limits.0;
            Some(Event::Legacy {
                at,
                last: tokens(&payload.info.last),
                thread: tokens(&payload.info.total),
                window: number(payload.info.window).filter(|n| *n > 0),
                limits: limits.as_ref().map(|limits| {
                    if limits.primary.0.is_some() || limits.secondary.0.is_some() {
                        LimitState::UnsupportedWindow
                    } else {
                        LimitState::NotReported
                    }
                }),
                bucket: label(limits.and_then(|limits| limits.limit_id)),
            })
        }
        ("turn_context", _) => Some(Event::Context {
            at,
            turn_id: bounded_id(payload.turn_id),
            mode: Mode {
                model: label(payload.model),
                effort: label(payload.effort),
                approval: label(payload.approval),
                sandbox: label(payload.sandbox.kind),
            },
        }),
        ("compacted", _) => Some(Event::Compacted {
            at,
            number: number(payload.window_number),
        }),
        ("event_msg", Some("item_completed")) => completed(payload.item, at),
        ("response_item", Some("function_call" | "custom_tool_call")) => Some(Event::Tool {
            id: identity(payload.call_id, payload.id)?,
            tool: Tool {
                name: label(payload.name),
                status: ToolStatus::Started,
                at,
                elapsed_ms: None,
            },
        }),
        ("response_item", Some("function_call_output" | "custom_tool_call_output")) => {
            Some(Event::Tool {
                id: identity(payload.call_id, payload.id)?,
                tool: Tool {
                    name: None,
                    status: ToolStatus::Completed,
                    at,
                    elapsed_ms: None,
                },
            })
        }
        _ => None,
    }
}

/// A call's own id, else its record's, as `codex_records::identity_ref` picks.
fn identity(call_id: Option<String>, id: Option<String>) -> Option<String> {
    let given = |id: &String| !id.is_empty();
    bounded_id(call_id.filter(given).or(id))
}

fn bounded_id(id: Option<String>) -> Option<String> {
    id.filter(|s| !s.is_empty() && s.len() <= 128 && !s.chars().any(char::is_control))
}

fn completed(item: Item, at: Timestamp) -> Option<Event> {
    let name = match item.kind.as_deref()? {
        "CommandExecution" => Some("shell".to_owned()),
        "McpToolCall" => label(item.server)
            .zip(label(item.tool))
            .map(|(s, t)| format!("{s}.{t}")),
        _ => return None,
    };
    let failed = item.status.as_deref() == Some("Failed")
        || item.error.0.is_some()
        || item.exit_code.is_some_and(|code| code != 0);
    let elapsed_ms = number(item.started_at_ms)
        .zip(number(item.completed_at_ms))
        .and_then(|(start, end)| end.checked_sub(start));
    Some(Event::Tool {
        id: identity(item.call_id, item.id)?,
        tool: Tool {
            name,
            status: if failed {
                ToolStatus::Failed
            } else {
                ToolStatus::Completed
            },
            at,
            elapsed_ms,
        },
    })
}

fn label(text: Option<String>) -> Option<String> {
    text.filter(|s| {
        !s.is_empty()
            && s.len() <= 80
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_.:/ -".contains(&b))
    })
}

/// Codex's counts are `i64`s: one past that is no count of its.
fn number(count: Option<u64>) -> Option<u64> {
    count.filter(|n| i64::try_from(*n).is_ok())
}

fn tokens(counts: &Counts) -> Option<Tokens> {
    let result = Tokens {
        input: number(counts.input),
        cached_input: number(counts.cached_input),
        cache_write_input: number(counts.cache_write_input),
        output: number(counts.output),
        reasoning_output: number(counts.reasoning_output),
        total: number(counts.total),
    };
    (result != Tokens::default()).then_some(result)
}
