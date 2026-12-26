//! Reading an agent's session file for the agent strip: one scenario an agent,
//! each a file of [`BYTES`] whose tool results and prose are most of it, as in
//! a real one, read whole by the strip's own reader.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use super::{Scenario, scenario};
use crate::agent::{agy_metrics, claude_metrics, codex_metrics};

const SESSION: &str = "c1a0de00-0000-4000-8000-000000000001";
const AT: &str = "2026-10-13T12:00:00Z";
const BYTES: usize = 4 * 1024 * 1024;

pub(super) fn scenarios() -> Vec<Scenario> {
    vec![
        Scenario {
            files: claude_file,
            ..scenario("hud_claude_transcript_4mb", 20, claude)
        },
        Scenario {
            files: codex_file,
            ..scenario("hud_codex_rollout_4mb", 20, codex)
        },
        Scenario {
            files: agy_file,
            ..scenario("hud_agy_transcript_4mb", 20, agy)
        },
    ]
}

/// About `bytes` of a file as a tool result holds it: short lines, quotes.
fn source(bytes: usize) -> String {
    let line = "    let name = \"value\"; // the quick brown fox jumps over the lazy dog\n";
    line.repeat(bytes / line.len())
}

/// The one file `name`: `head`, then turns made by `turn` until it holds
/// [`BYTES`].
fn transcript(
    name: &Path,
    head: &str,
    turn: impl Fn(usize) -> Vec<Value>,
) -> Vec<(String, String)> {
    let mut text = head.to_owned();
    for i in 0.. {
        for record in turn(i) {
            text.push_str(&record.to_string());
            text.push('\n');
        }
        if text.len() >= BYTES {
            break;
        }
    }
    vec![(name.display().to_string(), text)]
}

fn claude_path(home: &Path) -> PathBuf {
    home.join(format!("projects/-work/{SESSION}.jsonl"))
}

fn claude_file() -> Vec<(String, String)> {
    transcript(&claude_path(Path::new("")), "", |i| {
        let assistant = |content: Value| {
            json!({"type": "assistant", "sessionId": SESSION, "timestamp": AT,
                   "isSidechain": false, "effort": "high", "cwd": "/work", "version": "2.1.0",
                   "message": {"id": format!("msg-{i}"), "model": "claude-opus-5-5",
                               "role": "assistant", "content": [content],
                               "usage": {"input_tokens": 2, "output_tokens": 300,
                                         "cache_creation_input_tokens": 900,
                                         "cache_read_input_tokens": 90_000}}})
        };
        let file = source(24 * 1024);
        let call = format!("call-{i}");
        vec![
            assistant(json!({"type": "thinking", "thinking": source(2_000)})),
            assistant(json!({"type": "tool_use", "id": call, "name": "Read",
                             "input": {"file_path": "/work/src/lib.rs"}})),
            json!({"type": "user", "sessionId": SESSION, "timestamp": AT,
                   "toolUseResult": {"type": "text", "file": {"content": file}},
                   "message": {"role": "user", "content": [
                       {"type": "tool_result", "tool_use_id": call,
                        "content": file}]}}),
        ]
    })
}

fn claude(dir: &Path) -> Box<dyn FnMut()> {
    let path = claude_path(dir);
    let binding = claude_metrics::Binding {
        pane_id: "pane".to_owned(),
        session_id: SESSION.to_owned(),
        claude_home: dir.to_owned(),
        generation: 1,
    };
    read_whole(path, move |path| {
        let update = claude_metrics::stream::Reader::new(binding.clone(), path).refresh();
        assert!(update.snapshot.messages > 0, "the messages are counted");
    })
}

const CODEX_FILE: &str = "sessions/2026/10/13/rollout.jsonl";

fn codex_file() -> Vec<(String, String)> {
    let head = json!({"type": "session_meta", "payload": {"id": SESSION}}).to_string() + "\n";
    transcript(Path::new(CODEX_FILE), &head, |i| {
        let record =
            |kind: &str, payload: Value| json!({"type": kind, "timestamp": AT, "payload": payload});
        let id = format!("call-{i}");
        vec![
            record(
                "response_item",
                json!({"type": "function_call", "call_id": id, "name": "shell",
                       "arguments": "{\"command\":[\"cat\",\"src/lib.rs\"]}"}),
            ),
            record(
                "response_item",
                json!({"type": "function_call_output", "call_id": id,
                       "output": source(24 * 1024)}),
            ),
            record(
                "token_usage_record",
                json!({"thread_id": SESSION, "session_id": SESSION, "turn_id": "turn",
                       "usage": {"input_tokens": 9_000, "output_tokens": 300,
                                 "total_tokens": 9_300}}),
            ),
        ]
    })
}

fn codex(dir: &Path) -> Box<dyn FnMut()> {
    let path = dir.join(CODEX_FILE);
    let binding = codex_metrics::Binding {
        pane_id: "pane".to_owned(),
        thread_id: SESSION.to_owned(),
        codex_home: dir.to_owned(),
        generation: 1,
    };
    read_whole(path, move |path| {
        let update = codex_metrics::stream::Reader::new(binding.clone(), path).refresh();
        assert!(update.snapshot.request.is_some(), "the usage is read");
    })
}

fn agy_file() -> Vec<(String, String)> {
    let name = crate::state::sessions::agy_transcript_path(Path::new(""), SESSION);
    transcript(&name, "", |i| {
        vec![
            json!({"type": "PLANNER_RESPONSE", "source": "MODEL", "step_index": 2 * i,
                   "created_at": AT, "model": "Gemini 3 Pro", "thinking": source(2_000),
                   "content": source(1_000), "input_tokens": 9_000, "output_tokens": 300,
                   "cache_read_tokens": 8_000,
                   "tool_calls": [{"name": "view_file", "args": {"path": "/work/src/lib.rs"}}]}),
            json!({"type": "VIEW_FILE", "source": "MODEL", "status": "DONE",
                   "step_index": 2 * i + 1, "created_at": AT, "content": source(24 * 1024)}),
        ]
    })
}

fn agy(dir: &Path) -> Box<dyn FnMut()> {
    let path = crate::state::sessions::agy_transcript_path(dir, SESSION);
    let binding = agy_metrics::Binding {
        pane_id: "pane".to_owned(),
        session_id: SESSION.to_owned(),
        agy_home: dir.to_owned(),
        generation: 1,
    };
    read_whole(path, move |path| {
        let update = agy_metrics::stream::Reader::new(binding.clone(), path).refresh();
        assert!(update.snapshot.request.is_some(), "the usage is read");
    })
}

fn read_whole(path: PathBuf, read: impl Fn(PathBuf) + 'static) -> Box<dyn FnMut()> {
    Box::new(move || read(path.clone()))
}
