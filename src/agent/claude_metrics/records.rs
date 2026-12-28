//! The metrics projection of one Claude Code transcript record. Only labels,
//! token counts, bounded ids and a call's hash leave it: no prompt, response,
//! reasoning, tool input or tool result.
//!
//! The structs below name every field that is read; nothing else of a line is
//! built.

use jiff::Timestamp;
use serde::Deserialize;
use serde::de::{MapAccess, value::MapAccessDeserializer};
use serde_json::Value;

use super::{Compaction, Plan, Usage};
use crate::agent::call_hash::CallHash;
use crate::agent::lenient::{Field, read, records};

/// At most this many tool calls, or results, are taken from one record.
const MAX_BLOCKS: usize = 64;
/// The model a record names when no request produced it, such as a Code Mode
/// script's own tool call: its usage is zero, not a request's.
const SYNTHETIC_MODEL: &str = "<synthetic>";
/// How far into an envelope its opening tag may end.
const MAX_TAG_BYTES: usize = 256;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolCall {
    pub id: String,
    pub name: Option<String>,
    pub background: bool,
    /// Made by a Code Mode script, not by the model directly.
    pub in_script: bool,
    /// `TodoWrite`'s list, when this call is one.
    pub plan: Option<Plan>,
    /// What it is to do.
    pub hash: Option<CallHash>,
}

/// `TaskCreate` and `TaskUpdate` share `TodoWrite`'s three-state enum
/// (`pending`/`in_progress`/`completed`): `TaskList`'s own tool description
/// names it, and no other value has been observed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TaskOutcome {
    /// A task is created `pending`; `TaskCreate`'s result never says a status.
    Created,
    StatusChanged {
        from: String,
        to: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    /// One assistant record. Claude Code writes one per content block, each
    /// repeating its message's id and usage.
    Assistant {
        at: Timestamp,
        message_id: String,
        model: Option<String>,
        effort: Option<String>,
        /// `None` for a [`SYNTHETIC_MODEL`] record.
        usage: Option<Usage>,
        calls: Vec<ToolCall>,
    },
    /// A user record's tool results, as `(tool_use_id, is_error)`, plus what a
    /// `TaskCreate`/`TaskUpdate` result said happened, if either is this one.
    Results {
        at: Timestamp,
        results: Vec<(String, bool)>,
        task: Option<TaskOutcome>,
        /// The script a `REPL` call started in the background, by its eval id.
        dispatched: Option<u64>,
    },
    /// A `permission-mode` record. It has no timestamp: its place in the file
    /// dates it.
    PermissionMode(String),
    /// A `repl-mode` record, untimed like `permission-mode`.
    CodeMode(bool),
    /// A script's result was queued, so it has finished.
    ScriptEnded {
        at: Timestamp,
        eval: u64,
        ms: Option<u64>,
    },
    Compaction {
        at: Timestamp,
        compaction: Compaction,
    },
    /// The line of a prompt that starts a turn: one typed, one that was queued
    /// or one of Claude Code's own.
    TurnBegan {
        at: Timestamp,
        prompt: String,
    },
    TurnEnded {
        at: Timestamp,
    },
    /// The user stopped the turn, or refused a call with nothing to say.
    TurnInterrupted {
        at: Timestamp,
        prompt: String,
    },
    /// A call began to run, so it needs no answer or has it.
    CallStarted {
        at: Timestamp,
        id: String,
    },
}

records! {
    struct Record {
        "type" => kind: Option<String>,
        "sessionId" => session: Option<String>,
        "isSidechain" => sidechain: Option<bool>,
        "timestamp" => timestamp: Option<String>,
        "effort" => effort: Option<String>,
        "permissionMode" => permission_mode: Option<String>,
        "replMode" => repl_mode: Option<bool>,
        "subtype" => subtype: Option<String>,
        "compactMetadata" => compacted: CompactMetadata,
        "operation" => operation: Option<String>,
        "content" => content: ScriptEnd,
        "message" => message: Message,
        "toolUseResult" => result: ToolUseResult,
        "turnPromptId" => turn_prompt: Option<String>,
        "promptId" => prompt: Option<String>,
        "toolUseId" => tool_use_id: Option<String>,
    }

    struct CompactMetadata {
        "trigger" => trigger: Option<String>,
        "preTokens" => pre_tokens: Option<u64>,
    }

    struct Message {
        "id" => id: Option<String>,
        "model" => model: Option<String>,
        "usage" => usage: Counts,
        "content" => content: Option<Vec<Block>>,
    }

    struct Counts {
        "input_tokens" => input: Option<u64>,
        "cache_creation_input_tokens" => cache_write: Option<u64>,
        "cache_read_input_tokens" => cache_read: Option<u64>,
        "output_tokens" => output: Option<u64>,
    }

    /// A tool call or a tool result.
    struct Block {
        "type" => kind: Option<String>,
        "id" => id: Option<String>,
        "name" => name: Option<String>,
        "input" => input: Input,
        "tool_use_id" => tool_use_id: Option<String>,
        "is_error" => is_error: Option<bool>,
    }

    struct Input {
        "run_in_background" => background: Option<bool>,
        "todos" => todos: Option<Vec<Todo>>,
    }

    struct Todo {
        "status" => status: Option<String>,
    }

    struct ToolUseResult {
        "success" => success: Option<bool>,
        "task" => task: Task,
        "statusChange" => status_change: StatusChange,
        "asyncDispatched" => async_dispatched: Option<bool>,
        "evalId" => eval: Option<u64>,
    }

    struct Task {
        "id" => id: Option<String>,
    }

    struct StatusChange {
        "from" => from: Option<String>,
        "to" => to: Option<String>,
    }
}

records! {
    /// A user record's texts, read only where one may be an [`Interruption`]: a
    /// broken character in a text fails the read of the whole line, which
    /// [`Record`] skips.
    struct Texts {
        "message" => message: TextMessage,
    }

    struct TextMessage {
        "content" => content: Option<Vec<TextBlock>>,
    }

    struct TextBlock {
        "text" => text: Interruption,
    }
}

records! {
    /// What the calls on a line are to do. Apart from [`Record`] for the reason
    /// [`Texts`] is.
    struct Inputs {
        "message" => message: InputMessage,
    }

    struct InputMessage {
        "content" => content: Option<Vec<InputBlock>>,
    }

    struct InputBlock {
        "id" => id: Option<String>,
        "name" => name: Option<String>,
        "input" => input: Option<Value>,
    }
}

/// An object whole.
impl Field for Option<Value> {
    fn object<'de, A: MapAccess<'de>>(object: A) -> Result<Self, A::Error> {
        Value::deserialize(MapAccessDeserializer::new(object)).map(Some)
    }
}

/// Give each of `calls`, read from `line`, its hash.
fn hash_calls(calls: &mut [ToolCall], line: &[u8]) {
    if calls.is_empty() {
        return;
    }
    let blocks = read::<Inputs>(line).and_then(|inputs| inputs.message.content);
    for block in blocks.into_iter().flatten() {
        let call = calls
            .iter_mut()
            .find(|call| Some(&call.id) == block.id.as_ref());
        if let Some(call) = call {
            call.hash = block
                .name
                .zip(block.input)
                .and_then(|(name, input)| CallHash::of(&name, input));
        }
    }
}

/// Whether a text is the one Claude Code puts where the user stopped a turn;
/// nothing else of it is kept.
#[derive(Default)]
struct Interruption(bool);

impl Field for Interruption {
    fn text(text: &str) -> Self {
        Self(matches!(
            text,
            "[Request interrupted by user]" | "[Request interrupted by user for tool use]"
        ))
    }
}

/// Whether the user record on `line` is where the user stopped a turn.
fn interruption(line: &[u8]) -> bool {
    const WORDS: &[u8] = b"[Request interrupted by user";
    line.windows(WORDS.len()).any(|part| part == WORDS)
        && read::<Texts>(line)
            .and_then(|texts| texts.message.content)
            .is_some_and(|blocks| blocks.iter().any(|block| block.text.0))
}

/// The script a queued result names, and how long it ran, from the opening
/// tag of the `repl-eval` envelope the result is in: never what the script
/// printed or returned, and never an envelope quoted after the start.
#[derive(Default)]
struct ScriptEnd(Option<(u64, Option<u64>)>);

impl Field for ScriptEnd {
    fn text(content: &str) -> Self {
        Self(script_tag(content))
    }
}

fn script_tag(content: &str) -> Option<(u64, Option<u64>)> {
    let tag = content.strip_prefix("<event ")?;
    let end = tag.bytes().take(MAX_TAG_BYTES).position(|b| b == b'>')?;
    let tag = &tag[..end];
    let attribute = |name: &str| {
        tag.split(' ').find_map(|pair| {
            pair.strip_prefix(name)?
                .strip_prefix("=\"")?
                .strip_suffix('"')
        })
    };
    if attribute("kind")? != "repl-eval" {
        return None;
    }
    let ms = attribute("ms").and_then(|ms| ms.parse().ok());
    Some((attribute("eval")?.parse().ok()?, ms))
}

/// The event the record on `line` contributes, when it belongs to
/// `expected_session`'s main thread. A subagent's (`isSidechain`) records
/// describe its own context, not the session's, so they contribute nothing.
pub fn decode(line: &[u8], expected_session: &str) -> Option<Event> {
    let record: Record = read(line)?;
    if record.session.as_deref() != Some(expected_session) || record.sidechain == Some(true) {
        return None;
    }
    match record.kind.as_deref()? {
        "permission-mode" => label(record.permission_mode).map(Event::PermissionMode),
        "repl-mode" => record.repl_mode.map(Event::CodeMode),
        "queue-operation" => script_ended(&record),
        "assistant" => assistant(record, line),
        "user" => user(record, line),
        "call-started" => call_started(record),
        "system" if record.subtype.as_deref() == Some("turn_duration") => Some(Event::TurnEnded {
            at: timestamp(&record)?,
        }),
        "system" if record.subtype.as_deref() == Some("compact_boundary") => {
            Some(Event::Compaction {
                at: timestamp(&record)?,
                compaction: Compaction {
                    trigger: label(record.compacted.trigger),
                    pre_tokens: record.compacted.pre_tokens,
                },
            })
        }
        _ => None,
    }
}

/// A user record starts a turn, has a call's results or, with neither, may stop
/// the turn.
fn user(record: Record, line: &[u8]) -> Option<Event> {
    let at = timestamp(&record);
    if let Some(prompt) = bounded_id(record.turn_prompt.clone()) {
        return Some(Event::TurnBegan { at: at?, prompt });
    }
    let prompt = bounded_id(record.prompt.clone());
    results(record).or_else(|| {
        let (at, prompt) = at.zip(prompt).filter(|_| interruption(line))?;
        Some(Event::TurnInterrupted { at, prompt })
    })
}

/// The event a subagent's own record contributes to what that subagent is
/// doing: its tool calls, their starts and their results.
///
/// Only a sidechain record counts, but a start's line doesn't say which it is.
pub fn decode_sidechain(line: &[u8]) -> Option<Event> {
    let record: Record = read(line)?;
    if record.kind.as_deref() == Some("call-started") {
        return call_started(record);
    }
    if record.sidechain != Some(true) {
        return None;
    }
    match record.kind.as_deref()? {
        "assistant" => assistant(record, line),
        "user" => results(record),
        _ => None,
    }
}

fn call_started(record: Record) -> Option<Event> {
    Some(Event::CallStarted {
        at: timestamp(&record)?,
        id: bounded_id(record.tool_use_id)?,
    })
}

fn assistant(record: Record, line: &[u8]) -> Option<Event> {
    let at = timestamp(&record)?;
    let message = record.message;
    let synthetic = message.model.as_deref() == Some(SYNTHETIC_MODEL);
    let mut calls: Vec<ToolCall> = blocks(message.content, "tool_use")
        .filter_map(|block| tool_call(block, synthetic))
        .take(MAX_BLOCKS)
        .collect();
    hash_calls(&mut calls, line);
    Some(Event::Assistant {
        at,
        message_id: bounded_id(message.id)?,
        model: label(message.model),
        effort: label(record.effort),
        usage: (!synthetic).then(|| usage(&message.usage)).flatten(),
        calls,
    })
}

/// A `<synthetic>` record's calls are a Code Mode script's.
fn tool_call(block: Block, in_script: bool) -> Option<ToolCall> {
    let name = label(block.name).map(tool_name);
    Some(ToolCall {
        id: bounded_id(block.id)?,
        background: block.input.background == Some(true),
        in_script,
        plan: if name.as_deref() == Some("TodoWrite") {
            block.input.todos.map(|todos| plan(&todos))
        } else {
            None
        },
        name,
        hash: None,
    })
}

/// An MCP tool's name carries its server's, which can be private: only
/// spyc's own server keeps its name.
pub fn tool_name(name: String) -> String {
    match name.strip_prefix("mcp__") {
        Some(rest) if !rest.starts_with("spyc__") => "mcp".to_owned(),
        _ => name,
    }
}

fn plan(todos: &[Todo]) -> Plan {
    let mut plan = Plan::default();
    for todo in todos {
        let slot = match todo.status.as_deref() {
            Some("pending") => &mut plan.pending,
            Some("in_progress") => &mut plan.in_progress,
            Some("completed") => &mut plan.completed,
            _ => continue,
        };
        *slot = slot.saturating_add(1);
    }
    plan
}

fn results(record: Record) -> Option<Event> {
    let at = timestamp(&record);
    let results: Vec<(String, bool)> = blocks(record.message.content, "tool_result")
        .filter_map(|block| Some((bounded_id(block.tool_use_id)?, block.is_error == Some(true))))
        .take(MAX_BLOCKS)
        .collect();
    let result = record.result;
    let dispatched = result
        .eval
        .filter(|_| result.async_dispatched == Some(true));
    // An errored call's result isn't trusted for a task transition either.
    let errored = results.iter().any(|(_, failed)| *failed);
    let task = (!errored).then(|| task_outcome(result)).flatten();
    if results.is_empty() && task.is_none() {
        return None;
    }
    Some(Event::Results {
        at: at?,
        results,
        task,
        dispatched,
    })
}

/// A finished script, once its result is queued.
fn script_ended(record: &Record) -> Option<Event> {
    if record.operation.as_deref() != Some("enqueue") {
        return None;
    }
    let (eval, ms) = record.content.0?;
    Some(Event::ScriptEnded {
        at: timestamp(record)?,
        eval,
        ms,
    })
}

/// What a `TaskCreate`/`TaskUpdate` result says happened, from `toolUseResult`
/// — never the task's own subject or description. Matched by shape, not by
/// which tool ran: `Monitor`'s result also carries a `taskId` (an unrelated
/// background-job id), but neither a nested `task.id` nor a `from`/`to` pair,
/// so it never matches either arm.
fn task_outcome(result: ToolUseResult) -> Option<TaskOutcome> {
    if result.success == Some(false) {
        return None;
    }
    if bounded_id(result.task.id).is_some() {
        return Some(TaskOutcome::Created);
    }
    Some(TaskOutcome::StatusChanged {
        from: label(result.status_change.from)?,
        to: label(result.status_change.to)?,
    })
}

fn blocks(content: Option<Vec<Block>>, kind: &str) -> impl Iterator<Item = Block> {
    content
        .into_iter()
        .flatten()
        .filter(move |block| block.kind.as_deref() == Some(kind))
}

/// All four counts, or none: a usage missing one is not a measurement.
fn usage(counts: &Counts) -> Option<Usage> {
    Some(Usage {
        input: counts.input?,
        cache_write: counts.cache_write?,
        cache_read: counts.cache_read?,
        output: counts.output?,
    })
}

fn timestamp(record: &Record) -> Option<Timestamp> {
    record.timestamp.as_deref()?.parse().ok()
}

fn bounded_id(id: Option<String>) -> Option<String> {
    id.filter(|s| !s.is_empty() && s.len() <= 128 && !s.chars().any(char::is_control))
}

fn label(text: Option<String>) -> Option<String> {
    text.filter(|s| {
        !s.is_empty()
            && s.len() <= 80
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_.:/ -".contains(&b))
    })
}
