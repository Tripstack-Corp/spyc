//! The last answer in a codex rollout, or in what it was forked from.
//!
//! Codex writes a message once it is complete, so each one there is whole.
//! Whether codex still works is what the newest of its turn events says:
//! `task_started` or `turn_started` opens a turn; `task_complete`,
//! `turn_complete` or `turn_aborted` ends it. A rollout with none of them
//! doesn't say, and what a fork's parent was doing says nothing of the fork.
//!
//! The turns the user takes back (Esc Esc) stay in the rollout. The
//! `thread_rolled_back` after them says how many they are, counted as codex
//! does: a turn is one if it has a prompt, and begins at its `task_started`.

use std::path::Path;

use serde_json::Value;

use super::opening_types;
use crate::agent::codex_records::{self, RecordKind};
use crate::state::codex_history::HistoryFromEnd;
use crate::state::last_answer::{Found, LastAnswer, NoAnswer, Since, trimmed};
use crate::state::transcript_parts::{Record, Records as _, Sizes};

/// Neither a message nor a turn's event, told from its opening bytes.
fn says_nothing(line: &[u8]) -> bool {
    match opening_types(line) {
        None | Some((b"session_meta", _) | (b"event_msg", None)) => false,
        Some((b"event_msg", Some(event))) => {
            !matches!(
                event,
                b"user_message" | b"agent_message" | b"item_completed" | b"thread_rolled_back"
            ) && turn_after(event).is_none()
        }
        Some(_) => true,
    }
}

/// What the event of the type `event` says of the turn.
const fn turn_after(event: &[u8]) -> Option<Since> {
    match event {
        b"task_started" | b"turn_started" => Some(Since::Works),
        b"task_complete" | b"turn_complete" | b"turn_aborted" | b"thread_rolled_back" => {
            Some(Since::Nothing)
        }
        _ => None,
    }
}

/// The answer in the conversation at `path`.
pub fn last_answer(path: &Path) -> Found {
    let mut records =
        HistoryFromEnd::open(path, Sizes::VIEW.block, says_nothing).ok_or(NoAnswer::NoFile)?;
    let mut turn = None;
    let mut answer = None;
    let mut back = TakenBack::default();
    while turn.is_none() || answer.is_none() {
        let Some(record) = records.next(&|| true) else {
            break;
        };
        // A line cut short as it is written is no record yet.
        let Record::Text(text) = record else {
            continue;
        };
        let Ok(record) = serde_json::from_str::<Value>(text.trim()) else {
            continue;
        };
        turn = turn.or_else(|| turn_of(&record));
        if answer.is_none() && !back.takes(&record) {
            answer = message_of(&record);
        }
    }
    if records.stopped().is_some() {
        return Err(NoAnswer::Changed);
    }
    let since = turn.unwrap_or(Since::Nothing);
    let text = answer.ok_or(NoAnswer::NoneYet(since))?;
    Ok(LastAnswer { text, since })
}

/// The turns above that the user took back.
#[derive(Default)]
struct TakenBack {
    turns: u64,
    /// The turn being read has a prompt.
    prompted: bool,
}

impl TakenBack {
    /// Take in the record above the last one. Whether it was taken back.
    fn takes(&mut self, record: &Value) -> bool {
        let payload = &record["payload"];
        let event = (record["type"] == "event_msg").then(|| payload["type"].as_str());
        let gone = self.turns > 0;
        match event.flatten() {
            Some("thread_rolled_back") => {
                let turns = payload["num_turns"].as_u64().unwrap_or(0);
                self.turns = self.turns.saturating_add(turns);
                self.prompted = false;
            }
            Some("task_started" | "turn_started") if std::mem::take(&mut self.prompted) => {
                self.turns = self.turns.saturating_sub(1);
            }
            Some("user_message" | "item_completed") => {
                let mut said = codex_records::decode(record).into_iter();
                self.prompted |= said.any(|said| matches!(said.kind, RecordKind::User(_)));
            }
            _ => {}
        }
        gone
    }
}

/// What `record` says of the turn. The start of the rollout ends the search:
/// what is above it is a parent's.
fn turn_of(record: &Value) -> Option<Since> {
    match record["type"].as_str()? {
        "session_meta" => Some(Since::Nothing),
        "event_msg" => turn_after(record["payload"]["type"].as_str()?.as_bytes()),
        _ => None,
    }
}

fn message_of(record: &Value) -> Option<String> {
    let records = codex_records::decode(record);
    records.into_iter().rev().find_map(|record| {
        let RecordKind::Agent(text) = record.kind else {
            return None;
        };
        trimmed(&text).map(str::to_owned)
    })
}
