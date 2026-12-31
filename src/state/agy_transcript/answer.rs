//! The last answer in an agy conversation.
//!
//! The record of the highest step tells whether agy still works: a planner
//! response with no tool calls ends a turn, and a prompt or a response with
//! calls leaves it open. Agy can write a step after a higher one, or write one
//! again, so the last answer is the one of the highest step, as written last.
//! A response whose `status` is `RUNNING` isn't whole.

use std::collections::HashSet;
use std::path::Path;

use serde_json::Value;

use super::full::STEP_ORDER_SLACK;
use super::{
    field_is_truncated, is_rendered_record, load_full_records, open_regular_file, unrendered_record,
};
use crate::state::last_answer::{Found, LastAnswer, NoAnswer, Since, trimmed};
use crate::state::transcript_parts::{Record, RecordsFromEnd, Sizes};

/// The answer in the conversation at `path`.
pub fn last_answer(path: &Path) -> Found {
    let max_record = crate::state::MAX_TRANSCRIPT_RECORD_BYTES;
    let mut records = open_regular_file(path)
        .and_then(|file| {
            let block = Sizes::VIEW.block;
            RecordsFromEnd::of(file, u64::MAX, block, max_record, unrendered_record)
        })
        .ok_or(NoAnswer::NoFile)?;
    // The highest step's, and the highest with a text. A record without a
    // step counts as the first.
    let mut turn: Option<(u64, Since)> = None;
    let mut answer: Option<(u64, Value)> = None;
    while let Some(record) = records.next(&|| true) {
        // A line cut short as it is written is no record yet.
        let Record::Text(text) = record else {
            continue;
        };
        let Ok(record) = serde_json::from_str::<Value>(text.trim()) else {
            continue;
        };
        if !is_rendered_record(&record) {
            continue;
        }
        let step = record["step_index"].as_u64().unwrap_or(0);
        if let Some((best, _)) = &answer
            && step.saturating_add(STEP_ORDER_SLACK) < *best
        {
            break;
        }
        if turn.is_none_or(|(highest, _)| step > highest) {
            turn = Some((step, turn_after(&record)));
        }
        if answers(&record) && answer.as_ref().is_none_or(|(best, _)| step > *best) {
            answer = Some((step, record));
        }
    }
    if records.stopped().is_some() {
        return Err(NoAnswer::Changed);
    }
    let since = turn.map_or(Since::Nothing, |(_, since)| since);
    let (step, record) = answer.ok_or(NoAnswer::NoneYet(since))?;
    let text = if field_is_truncated(&record, "content") {
        load_full_records(path, &HashSet::from([step]), false, u64::MAX)
            .remove(&step)
            .and_then(|whole| whole.content)
            .ok_or(NoAnswer::CutInFile)?
    } else {
        record["content"].as_str().unwrap_or_default().to_owned()
    };
    let text = trimmed(&text).ok_or(NoAnswer::NoneYet(since))?.to_owned();
    Ok(LastAnswer { text, since })
}

/// Whether agy goes on after `record`.
fn turn_after(record: &Value) -> Since {
    let calls = record["tool_calls"].as_array();
    let ends = record["type"] == "PLANNER_RESPONSE"
        && record["status"] != "RUNNING"
        && calls.is_none_or(Vec::is_empty)
        && !field_is_truncated(record, "tool_calls");
    if ends { Since::Nothing } else { Since::Works }
}

/// Whether `record` is a whole message with a text.
fn answers(record: &Value) -> bool {
    let text = record["content"].as_str().unwrap_or_default();
    record["type"] == "PLANNER_RESPONSE"
        && record["status"] != "RUNNING"
        && (trimmed(text).is_some() || field_is_truncated(record, "content"))
}
