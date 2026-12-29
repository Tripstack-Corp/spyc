//! Read complete hook JSON without retaining tool arguments or responses, save
//! a question's `tool_input` for as long as its hash takes to make
//! ([`CallHash`]).
//!
//! serde's `IgnoredAny` validates and skips the document without allocating its
//! strings. This reader observes only root metadata fields, `toolCall.name`,
//! the entry count of two root arrays, how many entries of one are of two
//! kinds and the ids of its subagents, and the two `tool_input` strings a
//! [`BlockedDetail`](super::BlockedDetail) is made of, while bytes pass by.
//! Fixed field slots, a bounded token buffer and a depth limit also bound memory
//! for huge keys, oversized metadata and deeply nested ignored content.

use std::io::{self, Read};

use serde::{Deserialize, de::IgnoredAny};
use serde_json::{Map, Value};

use crate::agent::call_hash::CallHash;

#[derive(Clone, Copy)]
#[repr(usize)]
enum Field {
    HookEventName,
    ToolName,
    TurnId,
    PromptId,
    ToolUseId,
    NotificationType,
    SessionId,
    ConversationId,
    TerminationReason,
    Error,
    AgentId,
}

impl Field {
    const ALL: [Self; 11] = [
        Self::HookEventName,
        Self::ToolName,
        Self::TurnId,
        Self::PromptId,
        Self::ToolUseId,
        Self::NotificationType,
        Self::SessionId,
        Self::ConversationId,
        Self::TerminationReason,
        Self::Error,
        Self::AgentId,
    ];

    fn from_key(key: &str) -> Option<Self> {
        match key {
            "hook_event_name" => Some(Self::HookEventName),
            "tool_name" => Some(Self::ToolName),
            "turn_id" => Some(Self::TurnId),
            "prompt_id" => Some(Self::PromptId),
            "tool_use_id" => Some(Self::ToolUseId),
            "notification_type" => Some(Self::NotificationType),
            "session_id" => Some(Self::SessionId),
            "conversationId" => Some(Self::ConversationId),
            "terminationReason" => Some(Self::TerminationReason),
            "error" => Some(Self::Error),
            "agent_id" => Some(Self::AgentId),
            _ => None,
        }
    }

    const fn wire_name(self) -> &'static str {
        match self {
            Self::HookEventName => "hook_event_name",
            Self::ToolName => "tool_name",
            Self::TurnId => "turn_id",
            Self::PromptId => "prompt_id",
            Self::ToolUseId => "tool_use_id",
            Self::NotificationType => "notification_type",
            Self::SessionId => "session_id",
            Self::ConversationId => "conversationId",
            Self::TerminationReason => "termination_reason",
            Self::Error => "error",
            Self::AgentId => "agent_id",
        }
    }
}

/// Root non-negative integer fields from agy's mutually exclusive
/// `exa.hooks_pb.HookArgs` `oneof` (`PreInvocationHookArgs.invocationNum`,
/// `StopHookArgs.executionNum`, `PreToolHookArgs.stepIdx`; confirmed by probe
/// on agy 1.4.5), which identify the hook event when `hook_event_name` is
/// absent.
#[derive(Clone, Copy)]
#[repr(usize)]
enum IntField {
    InvocationNum,
    ExecutionNum,
    StepIdx,
}

impl IntField {
    const COUNT: usize = 3;

    fn from_key(key: &str) -> Option<Self> {
        match key {
            "invocationNum" => Some(Self::InvocationNum),
            "executionNum" => Some(Self::ExecutionNum),
            "stepIdx" => Some(Self::StepIdx),
            _ => None,
        }
    }
}

/// Root arrays kept as their count of object entries, never their content:
/// Claude Code's `Stop` lists in-flight background work and scheduled wakeups.
const COUNTED: [&str; 2] = ["background_tasks", "session_crons"];

/// The `type`s of `background_tasks` entries counted by themselves, and the
/// wire's key for each count.
const KINDS: [(&str, &str); 2] = [
    ("shell", "background_shells"),
    (HELPER, "background_helpers"),
];
const HELPER: &str = "subagent";
/// The most subagents whose ids are read: with more, none is.
const MAX_HELPERS: usize = 32;

/// How Claude Code describes the connections it keeps open on an artifact: the
/// page watch, requested or armed on publish, and its presence. Neither is work
/// a turn waits on; `Stop` lists both as a `monitor` without the `ambient` flag
/// Claude's task events give them (anthropics/claude-code#98816), and a
/// `Monitor` the model starts is a `monitor` too.
// SPYC-TRAP(claude-page-watch): Claude Code's wording, not a contract.
const PAGE_WATCH: [&str; 2] = ["live updates for artifact ", "presence on artifact "];

const TOKEN_LIMIT: usize = 1024; // Includes quotes and up to six bytes per ASCII escape.
const STRING_LIMIT: usize = 128;
const DEPTH_LIMIT: usize = 128;
/// A longer `tool_input` gets no hash.
const INPUT_LIMIT: usize = 1024 * 1024;

/// Returns only bounded metadata from a valid root object, normalized to the
/// wire's field names. Content is never retained, including when parsing fails.
/// `PAYLOAD_LIMIT` applies to this small normalized result, rather than to the
/// hook's potentially large stdin body.
pub fn read_payload(reader: impl Read) -> Option<String> {
    let mut input = MetadataReader::new(reader);
    {
        let mut parser = serde_json::Deserializer::from_reader(&mut input);
        IgnoredAny::deserialize(&mut parser).ok()?;
        parser.end().ok()?;
    }
    if !input.root_object {
        return None;
    }
    let agy_tool_call = input.tool_call_name.is_some();
    if !input.has_field(Field::ToolName) {
        *input.field_mut(Field::ToolName) = input.tool_call_name.take();
    }
    let detail = input.fields[Field::ToolName as usize]
        .as_deref()
        .and_then(|tool| {
            super::BlockedDetail::of(
                tool,
                input.tool_description.as_deref(),
                input.tool_file.as_deref(),
            )
        });
    if !input.has_field(Field::HookEventName) {
        *input.field_mut(Field::HookEventName) = if input.has_field(Field::TerminationReason)
            || input.fully_idle.is_some()
            || input.int(IntField::ExecutionNum).is_some()
        {
            Some("Stop".to_owned())
        } else if agy_tool_call || input.int(IntField::StepIdx).is_some() {
            Some("PreToolUse".to_owned())
        } else if input.int(IntField::InvocationNum).is_some() {
            Some("PreInvocation".to_owned())
        } else {
            None
        };
    }
    let mut fields: Map<String, Value> = Field::ALL
        .into_iter()
        .filter_map(|field| {
            input.fields[field as usize]
                .take()
                .map(|value| (field.wire_name().to_owned(), Value::String(value)))
        })
        .chain(
            COUNTED
                .into_iter()
                .zip(input.counts)
                .filter_map(|(key, count)| count.map(|count| (key.to_owned(), Value::from(count)))),
        )
        .collect();
    if input.counts[0].is_some() {
        for ((_, key), count) in KINDS.into_iter().zip(input.kinds) {
            if count > 0 {
                fields.insert(key.to_owned(), Value::from(count));
            }
        }
        if let Some(ids) = input.helpers.take().filter(|ids| !ids.is_empty()) {
            fields.insert("helper_ids".to_owned(), Value::from(ids));
        }
    }
    if let Some(idle) = input.fully_idle {
        fields.insert("fully_idle".to_owned(), Value::Bool(idle));
    }
    if let Some(call) = input.call(&fields) {
        fields.insert("call_hash".to_owned(), Value::String(call.to_string()));
    }
    if let Some(detail) = detail {
        fields.insert(
            "detail".to_owned(),
            Value::String(detail.as_str().to_owned()),
        );
    }
    serde_json::to_string(&fields).ok()
}

/// Which root metadata slot the current root key's value populates.
#[derive(Clone, Copy)]
enum RootSlot {
    Field(Field),
    Int(IntField),
    Counted(usize),
    Nested(Nested),
    FullyIdle,
}

/// A root object one of whose strings is read: agy's `toolCall`, for its
/// `name`, and a tool's `tool_input`, for what a detail is made of.
#[derive(Clone, Copy)]
enum Nested {
    ToolCall,
    ToolInput,
}

/// The string of a [`Nested`] object read.
#[derive(Clone, Copy)]
enum NestedField {
    Name,
    Description,
    File,
}

impl Nested {
    fn from_key(key: &str) -> Option<Self> {
        match key {
            "toolCall" => Some(Self::ToolCall),
            "tool_input" => Some(Self::ToolInput),
            _ => None,
        }
    }

    fn field(self, key: &str) -> Option<NestedField> {
        match (self, key) {
            (Self::ToolCall, "name") => Some(NestedField::Name),
            (Self::ToolInput, "description") => Some(NestedField::Description),
            (Self::ToolInput, "file_path" | "notebook_path") => Some(NestedField::File),
            _ => None,
        }
    }
}

#[derive(Clone, Copy)]
enum Token {
    Ignored,
    Key,
    Field(Field),
    NestedKey,
    NestedValue(NestedField),
    EntryKey,
    EntryValue(EntryField),
}

/// The keys of a counted entry read to tell ambient work from work.
#[derive(Clone, Copy, PartialEq, Eq)]
enum EntryField {
    Id,
    Label,
    Description,
    Ambient,
}

/// The counted-list entry being read: its `id`, its `type`, its `ambient` flag and
/// whether its description names a page watch, never the description itself.
#[derive(Default)]
struct Entry {
    value_next: bool,
    field: Option<EntryField>,
    id: Option<String>,
    label: Option<String>,
    page_watch: bool,
    ambient: bool,
}

impl Entry {
    /// Not work a turn waits on.
    fn is_ambient(&self) -> bool {
        self.ambient || (self.page_watch && self.label.as_deref() == Some("monitor"))
    }
}

struct MetadataReader<R> {
    inner: R,
    fields: [Option<String>; Field::ALL.len()],
    ints: [Option<u32>; IntField::COUNT],
    counts: [Option<u32>; COUNTED.len()],
    /// How many of the first list's entries are of each of [`KINDS`].
    kinds: [u32; KINDS.len()],
    /// The ids of its subagents, `None` once one can't be told.
    helpers: Option<Vec<String>>,
    tool_call_name: Option<String>,
    tool_description: Option<String>,
    tool_file: Option<String>,
    /// `tool_input`'s own bytes, `None` once past [`INPUT_LIMIT`].
    tool_input: Option<Vec<u8>>,
    fully_idle: Option<bool>,
    slot: Option<RootSlot>,
    counting: Option<usize>,
    entry: Option<Entry>,
    int_acc: Option<u32>,
    int_invalid: bool,
    nested: Option<Nested>,
    nested_key_next: bool,
    nested_field: Option<NestedField>,
    awaiting_colon: bool,
    started: bool,
    root_object: bool,
    depth: usize,
    key_next: bool,
    in_string: bool,
    escaped: bool,
    token: Token,
    bytes: Vec<u8>,
    overflow: bool,
}

impl<R> MetadataReader<R> {
    fn new(inner: R) -> Self {
        Self {
            inner,
            fields: std::array::from_fn(|_| None),
            ints: [None; IntField::COUNT],
            counts: [None; COUNTED.len()],
            kinds: [0; KINDS.len()],
            helpers: Some(Vec::new()),
            tool_call_name: None,
            tool_description: None,
            tool_file: None,
            tool_input: Some(Vec::new()),
            fully_idle: None,
            slot: None,
            counting: None,
            entry: None,
            int_acc: None,
            int_invalid: false,
            nested: None,
            nested_key_next: false,
            nested_field: None,
            awaiting_colon: false,
            started: false,
            root_object: false,
            depth: 0,
            key_next: true,
            in_string: false,
            escaped: false,
            token: Token::Ignored,
            bytes: Vec::with_capacity(TOKEN_LIMIT),
            overflow: false,
        }
    }

    const fn has_field(&self, field: Field) -> bool {
        self.fields[field as usize].is_some()
    }

    const fn field_mut(&mut self, field: Field) -> &mut Option<String> {
        &mut self.fields[field as usize]
    }

    const fn int(&self, field: IntField) -> Option<u32> {
        self.ints[field as usize]
    }

    const fn nested_slot(&mut self, field: NestedField) -> &mut Option<String> {
        match field {
            NestedField::Name => &mut self.tool_call_name,
            NestedField::Description => &mut self.tool_description,
            NestedField::File => &mut self.tool_file,
        }
    }

    /// The hash of the call that a hook of a question is about.
    fn call(&mut self, fields: &Map<String, Value>) -> Option<CallHash> {
        let field = |field: Field| fields.get(field.wire_name())?.as_str();
        let asks = ["PermissionRequest", "PreToolUse"].contains(&field(Field::HookEventName)?);
        let input = self.tool_input.take().filter(|_| asks)?;
        CallHash::of(
            field(Field::ToolName)?,
            serde_json::from_slice(&input).ok()?,
        )
    }

    /// One more subagent in the list, by its `id`.
    fn helper(&mut self, id: Option<String>) {
        self.helpers = self.helpers.take().zip(id).and_then(|(mut ids, id)| {
            ids.push(id);
            (ids.len() <= MAX_HELPERS).then_some(ids)
        });
    }

    const fn in_tool_input(&self) -> bool {
        matches!(self.nested, Some(Nested::ToolInput))
    }

    fn keep_input(&mut self, byte: u8) {
        if let Some(input) = &mut self.tool_input {
            input.push(byte);
            if input.len() > INPUT_LIMIT {
                self.tool_input = None;
            }
        }
    }

    fn capture(&mut self, byte: u8) {
        if matches!(self.token, Token::Ignored) || self.overflow {
            return;
        }
        if self.bytes.len() == TOKEN_LIMIT {
            self.bytes.clear();
            self.overflow = true;
        } else {
            self.bytes.push(byte);
        }
    }

    fn select_root_key(&mut self, key: Option<&str>) {
        self.key_next = false;
        self.awaiting_colon = true;
        self.slot = key.and_then(|key| {
            if let Some(field) = Field::from_key(key) {
                Some(RootSlot::Field(field))
            } else if let Some(field) = IntField::from_key(key) {
                Some(RootSlot::Int(field))
            } else if let Some(idx) = COUNTED.iter().position(|counted| *counted == key) {
                Some(RootSlot::Counted(idx))
            } else if let Some(nested) = Nested::from_key(key) {
                Some(RootSlot::Nested(nested))
            } else if key == "fullyIdle" {
                Some(RootSlot::FullyIdle)
            } else {
                None
            }
        });
        // Match JSON's last-key-wins behaviour even when the later
        // value has an invalid type or exceeds the metadata limit.
        match self.slot {
            Some(RootSlot::Field(field)) => *self.field_mut(field) = None,
            Some(RootSlot::Int(field)) => {
                self.ints[field as usize] = None;
                self.int_acc = None;
                self.int_invalid = false;
            }
            Some(RootSlot::Counted(counted)) => self.counts[counted] = None,
            Some(RootSlot::Nested(Nested::ToolCall)) => self.tool_call_name = None,
            Some(RootSlot::Nested(Nested::ToolInput)) => {
                self.tool_description = None;
                self.tool_file = None;
                self.tool_input = Some(Vec::new());
            }
            Some(RootSlot::FullyIdle) => self.fully_idle = None,
            None => {}
        }
    }

    fn finish_string(&mut self) {
        let decoded = (!self.overflow)
            .then(|| serde_json::from_slice::<String>(&self.bytes).ok())
            .flatten();
        match self.token {
            Token::Key => self.select_root_key(decoded.as_deref()),
            Token::Field(field) => {
                *self.field_mut(field) = decoded.filter(|value| {
                    value.len() <= STRING_LIMIT
                        // Only Claude's error names: agy's `error` is its message.
                        && (!matches!(field, Field::Error) || super::StopError::from_wire(value).is_some())
                });
            }
            Token::NestedKey => {
                self.nested_key_next = false;
                self.nested_field = self
                    .nested
                    .zip(decoded.as_deref())
                    .and_then(|(nested, key)| nested.field(key));
                // Last key wins, whatever type its value turns out to be.
                if let Some(field) = self.nested_field {
                    *self.nested_slot(field) = None;
                }
            }
            Token::NestedValue(field) => {
                // A name is metadata; a detail's text is cut to one line later,
                // and the token buffer bounds it here.
                *self.nested_slot(field) = decoded.filter(|value| {
                    !matches!(field, NestedField::Name) || value.len() <= STRING_LIMIT
                });
                self.nested_field = None;
            }
            Token::EntryKey => {
                if let Some(entry) = &mut self.entry {
                    entry.value_next = true;
                    entry.field = match decoded.as_deref() {
                        Some("id") => Some(EntryField::Id),
                        Some("type") => Some(EntryField::Label),
                        Some("description") => Some(EntryField::Description),
                        Some("ambient") => Some(EntryField::Ambient),
                        _ => None,
                    };
                    // Last key wins, whatever type its value turns out to be.
                    match entry.field {
                        Some(EntryField::Id) => entry.id = None,
                        Some(EntryField::Label) => entry.label = None,
                        Some(EntryField::Description) => entry.page_watch = false,
                        Some(EntryField::Ambient) => entry.ambient = false,
                        None => {}
                    }
                }
            }
            Token::EntryValue(field) => {
                if let Some(entry) = &mut self.entry {
                    match field {
                        EntryField::Id => {
                            entry.id = decoded.filter(|value| value.len() <= STRING_LIMIT);
                        }
                        EntryField::Label => {
                            entry.label = decoded.filter(|value| value.len() <= STRING_LIMIT);
                        }
                        EntryField::Description => {
                            entry.page_watch = decoded.is_some_and(|value| {
                                PAGE_WATCH.iter().any(|prefix| value.starts_with(prefix))
                            });
                        }
                        EntryField::Ambient => {}
                    }
                    entry.field = None;
                }
            }
            Token::Ignored => {}
        }
        self.in_string = false;
    }

    fn observe_root_scalar(&mut self, byte: u8) {
        if self.depth != 1 || self.key_next {
            return;
        }
        if self.awaiting_colon {
            if byte == b':' {
                self.awaiting_colon = false;
            }
            return;
        }
        if byte.is_ascii_whitespace() || matches!(byte, b',' | b'}') {
            return;
        }
        match self.slot {
            Some(RootSlot::FullyIdle) => {
                self.fully_idle = match byte {
                    b't' => Some(true),
                    b'f' => Some(false),
                    _ => None,
                };
                self.slot = None;
            }
            Some(RootSlot::Int(_)) => {
                if byte.is_ascii_digit()
                    && !self.int_invalid
                    && let Some(next) = self
                        .int_acc
                        .unwrap_or(0)
                        .checked_mul(10)
                        .and_then(|n| n.checked_add(u32::from(byte - b'0')))
                {
                    self.int_acc = Some(next);
                } else {
                    self.int_invalid = true;
                    self.int_acc = None;
                }
            }
            _ => {}
        }
    }

    fn observe_entry_scalar(&mut self, byte: u8) {
        if self.depth != 3 || !matches!(byte, b't' | b'f') {
            return;
        }
        if let Some(entry) = &mut self.entry
            && entry.value_next
            && entry.field == Some(EntryField::Ambient)
        {
            entry.ambient = byte == b't';
            entry.field = None;
        }
    }

    const fn finish_root_value(&mut self) {
        if let Some(RootSlot::Int(field)) = self.slot
            && !self.int_invalid
        {
            self.ints[field as usize] = self.int_acc.take();
        }
        self.key_next = true;
        self.awaiting_colon = false;
        self.slot = None;
        self.int_acc = None;
        self.int_invalid = false;
    }

    const fn string_token(&self) -> Token {
        if self.root_object && self.depth == 1 {
            if self.key_next {
                Token::Key
            } else if let Some(RootSlot::Field(field)) = self.slot {
                Token::Field(field)
            } else {
                Token::Ignored
            }
        } else if self.nested.is_some() && self.depth == 2 {
            if self.nested_key_next {
                Token::NestedKey
            } else if let Some(field) = self.nested_field {
                Token::NestedValue(field)
            } else {
                Token::Ignored
            }
        } else if self.depth == 3
            && let Some(entry) = &self.entry
        {
            match (entry.value_next, entry.field) {
                (false, _) => Token::EntryKey,
                (true, Some(field)) => Token::EntryValue(field),
                (true, None) => Token::Ignored,
            }
        } else {
            Token::Ignored
        }
    }

    fn observe(&mut self, byte: u8) -> io::Result<()> {
        if !self.started && !byte.is_ascii_whitespace() {
            self.started = true;
            self.root_object = byte == b'{';
        }
        if self.in_string {
            self.capture(byte);
            if self.escaped {
                self.escaped = false;
            } else if byte == b'\\' {
                self.escaped = true;
            } else if byte == b'"' {
                self.finish_string();
            }
            return Ok(());
        }
        self.observe_root_scalar(byte);
        self.observe_entry_scalar(byte);
        match byte {
            b'"' => {
                self.token = self.string_token();
                self.in_string = true;
                self.escaped = false;
                self.bytes.clear();
                self.overflow = false;
                self.capture(byte);
            }
            b'{' | b'[' => {
                if byte == b'[' && self.depth == 1 && !self.key_next {
                    if let Some(RootSlot::Counted(counted)) = self.slot {
                        self.counting = Some(counted);
                        self.counts[counted] = Some(0);
                        if counted == 0 {
                            self.kinds = [0; KINDS.len()];
                            self.helpers = Some(Vec::new());
                        }
                        self.entry = None;
                    }
                } else if byte == b'{'
                    && self.depth == 1
                    && !self.key_next
                    && let Some(RootSlot::Nested(nested)) = self.slot
                {
                    self.nested = Some(nested);
                    self.nested_key_next = true;
                    self.nested_field = None;
                } else if self.depth == 2 {
                    self.nested_field = None;
                    if byte == b'{' && self.counting.is_some() {
                        self.entry = Some(Entry::default());
                    }
                }
                self.depth += 1;
                if self.depth > DEPTH_LIMIT {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "hook JSON depth limit",
                    ));
                }
            }
            b'}' | b']' => {
                if byte == b'}' && self.depth == 1 {
                    self.finish_root_value();
                }
                if byte == b'}'
                    && self.depth == 3
                    && let (Some(counted), Some(entry)) = (self.counting, self.entry.take())
                    && !entry.is_ambient()
                {
                    self.counts[counted] = self.counts[counted].map(|n| n.saturating_add(1));
                    let label = entry.label.as_deref().filter(|_| counted == 0);
                    if let Some(kind) = KINDS.iter().position(|(kind, _)| Some(*kind) == label) {
                        self.kinds[kind] = self.kinds[kind].saturating_add(1);
                    }
                    if label == Some(HELPER) {
                        self.helper(entry.id);
                    }
                }
                self.depth = self.depth.saturating_sub(1);
                if self.depth <= 1 {
                    self.counting = None;
                    self.entry = None;
                    self.nested = None;
                    self.nested_field = None;
                }
            }
            b',' if self.depth == 1 => self.finish_root_value(),
            b',' if self.depth == 3 => {
                if let Some(entry) = &mut self.entry {
                    entry.value_next = false;
                    entry.field = None;
                }
            }
            b',' if self.depth == 2 && self.nested.is_some() => {
                self.nested_key_next = true;
                self.nested_field = None;
            }
            _ => {}
        }
        Ok(())
    }
}

impl<R: Read> Read for MetadataReader<R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let count = self.inner.read(buffer)?;
        for byte in &buffer[..count] {
            let within = self.in_tool_input();
            self.observe(*byte)?;
            if within || self.in_tool_input() {
                self.keep_input(*byte);
            }
        }
        Ok(count)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn metadata(json: &str) -> Value {
        serde_json::from_str(&read_payload(json.as_bytes()).expect("valid hook object")).unwrap()
    }

    #[test]
    fn large_nested_content_does_not_replace_root_metadata() {
        let body = "private-body-".repeat(10_000);
        let json = format!(
            r#"{{"tool_input":{{"turn_id":"wrong-turn","nested":[{{"text":"{body}"}}]}},"hook_event_name":"PreToolUse","turn_id":"turn-1","tool_use_id":"call-1"}}"#
        );
        assert_eq!(
            metadata(&json),
            serde_json::json!({
                "hook_event_name":"PreToolUse", "turn_id":"turn-1", "tool_use_id":"call-1"
            })
        );
    }

    /// A hook that runs in a subagent names it, and `Stop` the subagents that
    /// run on, unless one of them has no name.
    #[test]
    fn subagents_are_named_by_their_ids() {
        use crate::agent::status_hook::StatusHookEvent;
        let running = |tasks: &str| {
            let stop = format!(r#"{{"hook_event_name":"Stop","background_tasks":{tasks}}}"#);
            let event = StatusHookEvent::from_value(&metadata(&stop)).unwrap();
            event.helpers().map(<[String]>::to_vec)
        };
        let one = r#"{"id":"a1","type":"subagent","description":"private"}"#;
        let shell = r#"{"id":"b1","type":"shell"}"#;
        assert_eq!(running("[]"), Some(vec![]));
        assert_eq!(running(&format!("[{shell}]")), Some(vec![]));
        assert_eq!(
            running(&format!("[{one},{shell}]")),
            Some(vec!["a1".into()])
        );
        assert_eq!(running(&format!(r#"[{one},{{"type":"subagent"}}]"#)), None);
        let many = vec![one; MAX_HELPERS + 1].join(",");
        assert_eq!(running(&format!("[{many}]")), None);
        assert_eq!(running("7"), None, "no list");

        let ask = metadata(r#"{"agent_id":"a1","hook_event_name":"PermissionRequest"}"#);
        let event = StatusHookEvent::from_value(&ask).unwrap();
        assert_eq!(event.agent_id.as_deref(), Some("a1"));
    }

    /// A question's hook gives the hash of the tool and its whole input, and no
    /// other hook does. An input it can't read or hold gives none, and the rest
    /// is read all the same.
    #[test]
    fn a_question_has_the_hash_of_its_call() {
        let input = r#"{"command":"private {\"}\" [","more":{"a":[1,{"b":null}]}}"#;
        let hook = |event: &str, input: &str| {
            metadata(&format!(
                r#"{{"hook_event_name":"{event}","tool_input":{input},"tool_name":"Bash","session_id":"s"}}"#
            ))
        };
        let hash = CallHash::of("Bash", serde_json::from_str(input).unwrap()).unwrap();
        for event in ["PermissionRequest", "PreToolUse"] {
            let said = hook(event, input);
            assert_eq!(said["call_hash"], hash.to_string(), "{event}");
            assert!(!said.to_string().contains("private"));
            let twice = format!(r#"{{"a":1}},"tool_input":{input}"#);
            assert_eq!(hook(event, &twice)["call_hash"], hash.to_string());
        }
        let long = format!(r#"{{"command":"{}"}}"#, "x".repeat(INPUT_LIMIT));
        for (event, input) in [
            ("PostToolUse", input),
            ("PermissionRequest", r#"{"command":"\ud800"}"#),
            ("PermissionRequest", &long),
            ("PermissionRequest", "7"),
        ] {
            let said = hook(event, input);
            assert_eq!(said["call_hash"], Value::Null, "{event}");
            assert_eq!(said["session_id"], "s");
        }
    }

    #[test]
    fn escaped_keys_values_and_ignored_delimiters_are_handled() {
        assert_eq!(
            metadata(
                r#"{"ignored":"\"}[]{,","turn_\u0069d":"turn-\u0031","session_id":"session-1"}"#
            ),
            serde_json::json!({"turn_id":"turn-1", "session_id":"session-1"})
        );
    }

    #[test]
    fn oversize_keys_and_metadata_are_discarded_without_losing_other_fields() {
        let huge = "x".repeat(100_000);
        let json = format!(
            r#"{{"{huge}":"private-body","turn_id":"{huge}","session_id":"session-1","tool_name":"{}","hook_event_name":"Stop"}}"#,
            "x".repeat(129)
        );
        assert_eq!(
            metadata(&json),
            serde_json::json!({"session_id":"session-1", "hook_event_name":"Stop"})
        );
    }

    #[test]
    fn duplicate_fields_follow_last_value_and_invalid_types_are_ignored() {
        assert_eq!(
            metadata(
                r#"{"turn_id":"old","turn_id":{"secret":"content"},"session_id":null,"tool_name":5,"tool_use_id":["x"],"notification_type":true,"hook_event_name":"Stop"}"#
            ),
            serde_json::json!({"hook_event_name":"Stop"})
        );
        assert_eq!(
            metadata(r#"{"turn_id":"old","turn_id":"new"}"#),
            serde_json::json!({"turn_id":"new"})
        );
    }

    /// A detail is made of `tool_input`'s own `description` or file path,
    /// whichever comes first, the input or the tool's name: never a string
    /// nested deeper, nor one under another key, nor the command.
    #[test]
    fn a_detail_is_read_from_tool_inputs_own_strings() {
        let detail = |json: &str| metadata(json)["detail"].as_str().map(String::from);
        assert_eq!(
            detail(
                r#"{"tool_input":{"command":"private-command","description":"Run the tests"},"tool_name":"Bash"}"#
            )
            .as_deref(),
            Some("Run the tests")
        );
        assert_eq!(
            detail(r#"{"tool_name":"Edit","tool_input":{"file_path":"/w/src/main.rs","old_string":"x"}}"#)
                .as_deref(),
            Some("main.rs")
        );
        assert_eq!(
            detail(r#"{"tool_name":"NotebookEdit","tool_input":{"notebook_path":"/w/a.ipynb"}}"#)
                .as_deref(),
            Some("a.ipynb")
        );
        for json in [
            r#"{"tool_name":"Bash","tool_input":{"command":"private-command"}}"#,
            r#"{"tool_name":"Bash","tool_input":{"nested":{"description":"private"}}}"#,
            r#"{"tool_name":"Bash","description":"private","tool_input":{}}"#,
            r#"{"tool_name":"Bash","tool_input":{"description":{"text":"private"}}}"#,
            r#"{"tool_name":"Read","tool_input":{"file_path":"/w/private.rs"}}"#,
            r#"{"tool_name":"Bash","toolCall":{"description":"private"}}"#,
        ] {
            assert_eq!(detail(json), None, "{json}");
        }
        assert_eq!(
            detail(
                r#"{"tool_name":"Bash","tool_input":{"description":"old","description":"new"}}"#
            )
            .as_deref(),
            Some("new"),
            "the last key wins"
        );
        assert_eq!(
            detail(
                r#"{"tool_name":"Bash","tool_input":{"description":"old"},"tool_input":{"command":"x"}}"#
            ),
            None,
            "the last input wins"
        );
    }

    /// Claude Code's `Stop` lists in-flight work with descriptions and shell
    /// command lines; only how many entries each list had survives, and how
    /// many were shells or subagents.
    #[test]
    fn stop_work_lists_are_counted_without_their_content() {
        let json = r#"{"hook_event_name":"Stop","background_tasks":[
            {"id":"b1","type":"shell","status":"running","description":"private-desc","command":"private-cmd"},
            {"id":"b2","type":"monitor","status":"running","description":"[{x}]","server":"s"}
        ],"session_crons":[{"id":"c1","schedule":"0 9 * * *","recurring":true,"prompt":"private-prompt"}],
        "last_assistant_message":"private-response"}"#;
        assert_eq!(
            metadata(json),
            serde_json::json!({
                "hook_event_name":"Stop", "background_tasks":2, "background_shells":1, "session_crons":1
            })
        );
        assert_eq!(
            metadata(r#"{"hook_event_name":"Stop","background_tasks":[],"session_crons":[]}"#),
            serde_json::json!({"hook_event_name":"Stop", "background_tasks":0, "session_crons":0})
        );
    }

    /// Claude Code's `StopFailure` names the API error that ended the turn from a
    /// closed set; that name is kept, its details and the reply never are, and
    /// an `error` that isn't one of the names (agy's message) is dropped.
    #[test]
    fn a_stop_failure_keeps_only_its_error_type() {
        assert_eq!(
            metadata(
                r#"{"hook_event_name":"StopFailure","error":"rate_limit","error_details":"private-details","last_assistant_message":"private-reply"}"#
            ),
            serde_json::json!({"hook_event_name":"StopFailure", "error":"rate_limit"})
        );
        assert_eq!(
            metadata(r#"{"hook_event_name":"StopFailure","error":"private failure"}"#),
            serde_json::json!({"hook_event_name":"StopFailure"}),
            "not one of Claude's error names"
        );
    }

    /// An absent list stays absent: "no list" and "an empty list" mean
    /// different things to `waiting` (`StatusHookEvent::wakes_pending`).
    #[test]
    fn only_root_arrays_of_the_counted_keys_are_counted() {
        assert_eq!(
            metadata(
                r#"{"tool_input":{"background_tasks":[{"a":1}]},"session_crons":"none","background_tasks":{"x":[{}]},"hook_event_name":"Stop"}"#
            ),
            serde_json::json!({"hook_event_name":"Stop"}),
            "a nested look-alike, a string and an object are not lists"
        );
        assert_eq!(
            metadata(r#"{"background_tasks":[{"a":[{},{}]},"x",3,{}],"hook_event_name":"Stop"}"#),
            serde_json::json!({"hook_event_name":"Stop", "background_tasks":2}),
            "object entries only, and an entry's own nested objects are not entries"
        );
        assert_eq!(
            metadata(r#"{"background_tasks":[{"type":"shell"},{}],"background_tasks":null}"#),
            serde_json::json!({}),
            "last key wins, even when its value is not a list"
        );
        assert_eq!(
            metadata(
                r#"{"background_tasks":[{"type":"shell"}],"background_tasks":[{"type":"subagent"}]}"#
            ),
            serde_json::json!({"background_tasks":1, "background_helpers":1}),
            "the kinds are the last list's too"
        );
    }

    /// The page watch and presence Claude Code keeps open on an artifact are
    /// `monitor`s described as such, not work the turn is waiting on; nor is an
    /// entry Claude marks `ambient`.
    #[test]
    fn an_artifact_page_watch_is_not_counted_as_background_work() {
        let ambient = r#"{"id":"s4k2m9x0q","type":"monitor","status":"running","description":"live updates for artifact https://claude.ai/artifact/private-page (auto-armed on publish)"},
            {"type":"monitor","status":"running","description":"live updates for artifact https://claude.ai/code/artifact/private-page (requested by you)","id":"s00000z0z"},
            {"id":"s9z9z9z9z","type":"monitor","status":"running","description":"presence on artifact https://claude.ai/artifact/private-page"},
            {"id":"k1","type":"MCP task","status":"running","ambient":true}"#;
        assert_eq!(
            metadata(&format!(
                r#"{{"hook_event_name":"Stop","background_tasks":[{ambient}],"session_crons":[]}}"#
            )),
            serde_json::json!({"hook_event_name":"Stop", "background_tasks":0, "session_crons":0}),
            "watches, whichever key comes first, presence, and an `ambient` entry"
        );
        let work = r#"{"type":"monitor","id":"s7r1c0d2e","status":"running","description":"private feed"},
            {"id":"b3n8p1z5w","type":"shell","status":"running","description":"live updates for artifact x"},
            {"id":"a1","type":"subagent","status":"running","ambient":false},
            {"id":"m1","type":"monitor","description":"live updates for artifact x","description":null},
            {"id":"b1","type":"shell","meta":{"type":"monitor","description":"live updates for artifact x","ambient":true}}"#;
        assert_eq!(
            metadata(&format!(
                r#"{{"hook_event_name":"Stop","background_tasks":[{ambient},{work}]}}"#
            )),
            serde_json::json!({
                "hook_event_name":"Stop", "background_tasks":5, "background_shells":2, "background_helpers":1,
                "helper_ids":["a1"]
            }),
            "a model's monitor, a shell described as a watch, `ambient: false`, a later null description and a nested look-alike all count"
        );
    }

    /// Confirmed against `exa.hooks_pb.HookArgs` protojson on agy 1.4.5,
    /// including protojson's variable spacing after colons and commas.
    #[test]
    fn agy_hook_payloads_normalize_to_wire_names_and_skip_tool_arguments() {
        let pre_invocation = r#"{"conversationId":"conv-1","workspacePaths":["/private/proj"],"invocationNum":3,"initialNumSteps":10,"modelName":"auto"}"#;
        assert_eq!(
            metadata(pre_invocation),
            serde_json::json!({"conversationId":"conv-1", "hook_event_name":"PreInvocation"})
        );

        let pre_tool = "{\n  \"conversationId\": \"conv-1\",\n  \"toolCall\": { \"args\": { \"name\": \"wrong\", \"questions\": [\"private-q\"] }, \"name\": \"ask_question\" },\n  \"stepIdx\": 19\n}";
        assert_eq!(
            metadata(pre_tool),
            serde_json::json!({
                "conversationId":"conv-1",
                "hook_event_name":"PreToolUse",
                "tool_name":"ask_question"
            })
        );

        let stop = r#"{"conversationId":"conv-1", "executionNum": 1, "terminationReason": "NO_TOOL_CALL", "error": "private-error", "fullyIdle": false}"#;
        assert_eq!(
            metadata(stop),
            serde_json::json!({
                "conversationId":"conv-1",
                "hook_event_name":"Stop",
                "termination_reason":"NO_TOOL_CALL",
                "fully_idle":false
            })
        );

        assert_eq!(
            metadata(r#"{"tool_name":"Bash"}"#),
            serde_json::json!({"tool_name":"Bash"}),
            "only agy's toolCall.name or stepIdx infers PreToolUse"
        );

        assert_eq!(
            metadata(
                r#"{"toolCall":{"name":"old"},"toolCall":null,"fullyIdle":true,"fullyIdle":"no","invocationNum":2,"invocationNum":-1,"stepIdx":4,"stepIdx":4.5,"executionNum":1,"executionNum":"1"}"#
            ),
            serde_json::json!({}),
            "duplicate agy fields follow last-key-wins and reject invalid types"
        );
    }

    #[test]
    fn invalid_document_or_excessive_depth_never_produces_partial_metadata() {
        for json in [
            r#"{"hook_event_name":"Stop""#,
            r#"{"hook_event_name":"Stop"} trailing"#,
            "[]",
            "null",
        ] {
            assert!(read_payload(json.as_bytes()).is_none(), "{json}");
        }
        let deep = format!(
            r#"{{"hook_event_name":"Stop","tool_input":{}{}}}"#,
            "[".repeat(129),
            "]".repeat(129)
        );
        assert!(read_payload(deep.as_bytes()).is_none());
    }
}
