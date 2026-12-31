//! The last answer in a Claude Code session file.
//!
//! Claude Code writes a record for each content block, with its message's id
//! and `stop_reason`, so an answer is put together from the records that share
//! an id. A tool's result can come between them.
//!
//! Whether Claude still works is what the newest record that tells says:
//!
//! - a `turn_duration` record, an interruption or a message with any other
//!   `stop_reason` than `tool_use` or `pause_turn`: it doesn't;
//! - a prompt (`turnPromptId`), a tool's result or a message with one of those
//!   two: it does.
//!
//! A record names the one it follows (`parentUuid`). A rewind leaves what it
//! takes back in the file, and the next prompt follows an earlier record, so
//! only the records that the newest one follows count.
//!
//! A message with no `stop_reason` isn't whole while it is the newest record
//! that tells, or when `isAbortedMidStream` says it was stopped. Followed by
//! anything else that tells it is, since a file can leave the reason out.

use std::path::Path;

use serde_json::Value;

use super::unrendered_record;
use crate::state::last_answer::{Found, LastAnswer, NoAnswer, Since, trimmed};
use crate::state::transcript_parts::{Record, RecordsFromEnd, Sizes};

/// The model of a record that no request to a model made: an API error, or a
/// script's own call.
const SYNTHETIC_MODEL: &str = "<synthetic>";

/// The answer in the conversation at `path`.
pub fn last_answer(path: &Path) -> Found {
    let max_record = crate::state::MAX_TRANSCRIPT_RECORD_BYTES;
    let mut records = RecordsFromEnd::open(path, Sizes::VIEW.block, max_record, unrendered_record)
        .ok_or(NoAnswer::NoFile)?;
    let mut search = Search::default();
    while let Some(record) = records.next(&|| true) {
        // A line cut short as it is written is no record yet.
        let record = match record {
            Record::Text(text) => serde_json::from_str::<Value>(text.trim()).ok(),
            Record::TooLong(_) => None,
        };
        let Some(record) = record else {
            search.follows = None;
            continue;
        };
        if search.take(&record) {
            break;
        }
    }
    if records.stopped().is_some() {
        return Err(NoAnswer::Changed);
    }
    search.found()
}

/// The way up the file.
#[derive(Default)]
struct Search {
    /// The record that the one below it follows. `None` where that isn't known:
    /// the next one up is taken for it.
    follows: Option<String>,
    /// What the newest record that tells says of the turn.
    turn: Option<Since>,
    /// A later answer was stopped midway.
    cut: bool,
    /// The message whose records are being read, and whether it is whole.
    message: Option<(Option<String>, bool)>,
    /// Its texts, the last first.
    texts: Vec<String>,
}

impl Search {
    /// Take in the record above the last one. Whether the answer is complete.
    fn take(&mut self, record: &Value) -> bool {
        if record["isSidechain"] == true || !self.is_followed(record) {
            return false;
        }
        match record["type"].as_str() {
            Some("assistant") => return self.take_message(record),
            Some("user") => {
                if let Some(turn) = turn_after_user(record) {
                    self.turn.get_or_insert(turn);
                }
                // A prompt that follows nothing begins the conversation: what is
                // above it was taken back.
                return record["uuid"].is_string() && record["parentUuid"].is_null();
            }
            Some("system") if record["subtype"] == "turn_duration" => {
                self.turn.get_or_insert(Since::Nothing);
            }
            _ => {}
        }
        false
    }

    /// Whether the conversation as it is now goes through `record`.
    fn is_followed(&mut self, record: &Value) -> bool {
        let Some(id) = record["uuid"].as_str() else {
            return true;
        };
        if self.follows.as_deref().is_some_and(|parent| parent != id) {
            return false;
        }
        let parent = &record["parentUuid"];
        // A compaction's record follows nothing but in this field.
        let parent = parent.as_str().or(record["logicalParentUuid"].as_str());
        self.follows = parent.map(str::to_owned);
        true
    }

    fn take_message(&mut self, record: &Value) -> bool {
        let message = &record["message"];
        let blocks = message["content"].as_array().map_or(&[][..], Vec::as_slice);
        if message["model"] == SYNTHETIC_MODEL {
            let calls = blocks.iter().any(|block| block["type"] == "tool_use");
            let turn = if calls { Since::Works } else { Since::Nothing };
            self.turn.get_or_insert(turn);
            return false;
        }
        let id = message["id"].as_str();
        let same = |(of, _): &(Option<String>, bool)| id.is_some() && of.as_deref() == id;
        if !self.message.as_ref().is_some_and(same) {
            if !self.texts.is_empty() {
                return true;
            }
            let aborted = record["isAbortedMidStream"] == true;
            let stop = message["stop_reason"].as_str();
            let whole = !aborted && (stop.is_some() || self.turn.is_some());
            self.message = Some((id.map(str::to_owned), whole));
            let goes_on = matches!(stop, None | Some("tool_use" | "pause_turn"));
            self.turn.get_or_insert(if goes_on && !aborted {
                Since::Works
            } else {
                Since::Nothing
            });
            self.cut |= aborted;
        }
        if self.message.as_ref().is_some_and(|(_, whole)| *whole) {
            let texts = blocks.iter().rev().filter(|block| block["type"] == "text");
            let texts = texts.filter_map(|block| trimmed(block["text"].as_str()?));
            self.texts.extend(texts.map(str::to_owned));
        }
        false
    }

    fn found(mut self) -> Found {
        let since = match self.turn {
            Some(Since::Works) => Since::Works,
            _ if self.cut => Since::CutShort,
            _ => Since::Nothing,
        };
        if self.texts.is_empty() {
            return Err(NoAnswer::NoneYet(since));
        }
        self.texts.reverse();
        // A block is a paragraph or more, as `^a v` shows it.
        let text = self.texts.join("\n\n");
        Ok(LastAnswer { text, since })
    }
}

/// What a user record says of the turn: `None` for one that says nothing, such
/// as a compaction's summary.
fn turn_after_user(record: &Value) -> Option<Since> {
    let content = &record["message"]["content"];
    let blocks = content.as_array().map_or(&[][..], Vec::as_slice);
    let mut texts = blocks.iter().filter_map(|block| block["text"].as_str());
    let stopped = |text: &str| {
        matches!(
            text,
            "[Request interrupted by user]" | "[Request interrupted by user for tool use]"
        )
    };
    if content.as_str().is_some_and(stopped) || texts.any(stopped) {
        return Some(Since::Nothing);
    }
    let result = blocks.iter().any(|block| block["type"] == "tool_result");
    (result || record["turnPromptId"].is_string()).then_some(Since::Works)
}
