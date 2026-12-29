//! What an agent on another host may ask, and the answers (#2182).
//!
//! [`LISTED`] is the whole of it. A tool that isn't there is refused, so one
//! added to spyc later is refused until somebody lists it here and serves it
//! in [`answer_call`]; so is every method but the few an MCP client starts with.
//! None of the listed writes, moves or deletes a file of the user's, starts a
//! program or types anything: a claim and a report are kept in spyc's own state,
//! and a read runs no filter a repository names ([`super::git`]). No answer or
//! refusal names a path of this machine's: a path goes out only as the host's own,
//! through its path map, or not at all.

use std::io::{self, Write};
use std::path::{Component, Path};
use std::sync::Arc;

use serde_json::{Value, json};

use super::super::answer::handed_back;
use super::super::arguments::checked;
use super::super::deadline::{REPLY_BUDGETS_META, published_budgets, reply_budget, scope_wait_ms};
use super::super::framing::{
    send_error, send_file_bytes, send_result, send_tool_error, send_tool_result,
};
use super::super::tool_schemas;
use super::super::{PROTOCOL_VERSION, SERVER_NAME, SERVER_VERSION};
use super::reads::{self, Read};
use super::{Inside, LOOP_WAIT, Reading};
use crate::config::remote_map::PathMap;
use crate::mcp_cmd::{FarAsk, McpCommand, McpRequest};

/// The tools an agent on another host may call.
// SPYC-TRAP(far-tools-listed): what isn't here is refused, so nothing reaches
// another machine because it was added to spyc.
pub(super) const LISTED: [&str; 12] = [
    "get_spyc_context",
    "report_status",
    "register_scope",
    "list_scopes",
    "release_scope",
    "wait_for_scope_clear",
    "get_file_content",
    "search_paths",
    "search_content",
    "git_status",
    "git_log",
    "git_diff",
];

const INSTRUCTIONS: &str = "\
You run on another host than spyc. Use `report_status` on turn changes: `working`, `blocked` \
when waiting for user input, then `done`, or `waiting` with a `note` if background work you \
started will wake you.\n\
Before editing, `register_scope`; `release_scope` when done.\n\
The search, file and git tools read the user's own machine, and only where the user has said \
which directory there is which here: `get_spyc_context` lists those directories under \
`readable`. Elsewhere, use your own shell.";

/// The most paths one call may name, and the longest a path, note or PR may be.
const PATHS_MOST: usize = 32;
const TEXT_MOST: usize = 256;
/// The most of an unknown tool's name a refusal repeats, in columns.
const NAME_SHOWN: usize = 64;

/// Answer `message`, if it asks for anything.
pub(super) fn answer(w: &mut impl Write, message: &str, door: &Arc<Inside>) -> io::Result<()> {
    let Ok(request) = serde_json::from_str::<Value>(message) else {
        return send_error(w, Value::Null, -32700, "Parse error");
    };
    let (Some(id), Some(method)) = (request.get("id").cloned(), request["method"].as_str()) else {
        return Ok(());
    };
    let params = &request["params"];
    match method {
        "initialize" => send_result(
            w,
            &id,
            json!({
                "protocolVersion": PROTOCOL_VERSION,
                "capabilities": { "tools": {} },
                "serverInfo": { "name": SERVER_NAME, "version": SERVER_VERSION },
                "instructions": INSTRUCTIONS,
                "_meta": { REPLY_BUDGETS_META: published_budgets() }
            }),
        ),
        "ping" => send_result(w, &id, json!({})),
        "resources/list" => send_result(w, &id, json!({ "resources": [] })),
        "tools/list" => send_result(w, &id, listed_tools()),
        "tools/call" => {
            let name = params["name"].as_str().unwrap_or_default();
            match answer_call(name, handed_back(&params["arguments"]), door) {
                Ok(Answer::Said(text, _until_sent)) => send_tool_result(w, &id, &text),
                Ok(Answer::File(text, _until_sent)) => send_file_bytes(w, &id, &text),
                Err(why) => send_tool_error(w, &id, &why),
            }
        }
        _ => send_error(
            w,
            id,
            -32601,
            "refused: spyc answers no such request from an agent on another host",
        ),
    }
}

/// The listed tools of the catalogue, their text without what a door doesn't do.
fn listed_tools() -> Value {
    let mut all = tool_schemas::tools();
    if let Some(tools) = all["tools"].as_array_mut() {
        tools.retain(|tool| tool["name"].as_str().is_some_and(|n| LISTED.contains(&n)));
        for tool in tools {
            if let Some(says) = tool["description"].as_str() {
                tool["description"] = says.replace(tool_schemas::READ_ON, "").into();
            }
        }
    }
    all
}

/// A tool's answer: text to clean, or a file's own bytes. A read's holds its
/// place among the tab's until it is sent, so what a stalled reader leaves in
/// memory is bounded too.
enum Answer {
    Said(String, Option<Arc<Reading>>),
    File(String, Option<Arc<Reading>>),
}

fn answer_call(name: &str, args: Value, door: &Arc<Inside>) -> Result<Answer, String> {
    if !LISTED.contains(&name) {
        return Err(refused(name));
    }
    // A hook there comes by the same door and may be a later spyc's, so the
    // names in a report aren't looked at.
    let args = &checked(name, args, name != "report_status")?;
    let _ = door.to_loop.send(McpRequest {
        command: McpCommand::ToolCalled {
            name: name.to_string(),
            conn: None,
        },
        reply: std::sync::mpsc::channel().0,
        project: None,
        pane_id: None,
        conn: None,
    });
    names_no_other_tab(args, door)?;
    let said = |v: Value| Answer::Said(v.to_string(), None);
    match name {
        "report_status" => report_status(args, door).map(|text| Answer::Said(text, None)),
        "get_spyc_context" => {
            let about = About::of(door)?;
            let mut pane = about.pane;
            pane["host"] = door.who.host.as_str().into();
            pane["cwd"] = json!(door.who.cwd);
            let readable: Vec<&str> = about.map.roots().collect();
            Ok(said(json!({ "pane": pane, "readable": readable })))
        }
        "register_scope" => {
            let intent = args["intent"].as_str().unwrap_or_default().to_string();
            let (pr, note) = (short(args, "pr")?, short(args, "note")?);
            let map = About::of(door)?.map;
            let paths = claimed(args, &map, &door.who.host)?;
            let mut said_of = door.ask(FarAsk::Claim {
                paths,
                intent,
                pr,
                note,
            })?;
            hide_others(&mut said_of["conflicting_merges"], &map);
            Ok(said(said_of))
        }
        "list_scopes" => {
            let map = About::of(door)?.map;
            let mut claims = door.ask(FarAsk::Claims)?;
            for claim in claims.as_array_mut().into_iter().flatten() {
                let own = strings(&claim["paths"]).into_iter();
                let there: Vec<String> = own
                    .filter_map(|path| as_claimed(&path, &map, &door.who.host))
                    .collect();
                claim["paths"] = json!(there);
            }
            Ok(said(claims))
        }
        "release_scope" => {
            let id = args["id"]
                .as_u64()
                .ok_or("missing required parameter: id (integer)")?;
            door.ask(FarAsk::Release { id }).map(said)
        }
        "wait_for_scope_clear" => {
            let map = About::of(door)?.map;
            let paths = claimed(args, &map, &door.who.host)?;
            let _one = door.wait()?;
            let command = McpCommand::WaitForScopeClear {
                pane_id: Some(door.who.pane_id.clone()),
                pane: None,
                paths,
                timeout_ms: scope_wait_ms(args),
                call: None,
            };
            let answer = door.send(command, reply_budget(name, args))?;
            let mut answer: Value =
                serde_json::from_str(&answer).map_err(|_| "spyc gave no answer")?;
            hide_others(&mut answer["conflicts"], &map);
            Ok(said(answer))
        }
        "get_file_content" | "search_paths" | "search_content" | "git_status" | "git_log"
        | "git_diff" => {
            let map = About::of(door)?.map;
            let read = Read {
                map: &map,
                host: &door.who.host,
                cwd: door.who.cwd.as_deref(),
                args,
            };
            if name == "get_file_content" {
                return read.file().map(|text| Answer::File(text, None));
            }
            let place = Arc::new(door.read()?);
            let held = Some(Arc::clone(&place));
            if name == "git_diff" {
                read.diff(place).map(|text| Answer::File(text, held))
            } else {
                reads::look(name, &read, place).map(|text| Answer::Said(text, held))
            }
        }
        _ => Err(refused(name)),
    }
}

/// Why a call of `name` isn't run.
fn refused(name: &str) -> String {
    let name = spyc_jar::clean::shown(name, NAME_SHOWN);
    format!(
        "refused: `{name}` isn't for an agent on another host, which may call only {}",
        LISTED.join(", ")
    )
}

/// Refuse a call that names a tab other than the door's own, by id or number.
fn names_no_other_tab(args: &Value, door: &Inside) -> Result<(), String> {
    let other = || "refused: this acts for your own tab alone. Omit `pane_id` and `pane`.";
    let named = &args["pane_id"];
    if !named.is_null() && named.as_str() != Some(&door.who.pane_id) {
        return Err(other().into());
    }
    let number = &args["pane"];
    if !number.is_null() && *number != door.ask(FarAsk::About)?["pane"]["tab"] {
        return Err(other().into());
    }
    Ok(())
}

/// The tab and its host's map, as the loop has them now.
struct About {
    pane: Value,
    map: PathMap,
}

impl About {
    fn of(door: &Inside) -> Result<Self, String> {
        let mut about = door.ask(FarAsk::About)?;
        let pairs: Vec<(String, std::path::PathBuf)> =
            serde_json::from_value(about["map"].take()).unwrap_or_default();
        Ok(Self {
            pane: about["pane"].take(),
            map: PathMap::new(pairs),
        })
    }
}

/// `report_status`. What a hook says of files on its own machine (its
/// conversation's id, Claude's home there and its credential) is left out: this
/// spyc would look for them here.
fn report_status(args: &Value, door: &Inside) -> Result<String, String> {
    let given = args["status"].as_str().unwrap_or_default();
    let status = crate::mcp_cmd::applied_status(given)
        .ok_or("status must be one of: working, blocked, idle, done, waiting")?;
    let command = McpCommand::ReportStatus {
        pane_id: Some(door.who.pane_id.clone()),
        pane: None,
        status: status.to_string(),
        ttl_ms: args["ttl_ms"].as_u64(),
        note: args["note"].as_str().and_then(crate::mcp_cmd::report_note),
        session_id: None,
        claude_home: None,
        claude_credential: None,
        hook_event: crate::agent::status_hook::StatusHookEvent::from_value(&args["hook_event"]),
    };
    door.send(command, LOOP_WAIT)
}

fn strings(value: &Value) -> Vec<String> {
    let all = value.as_array().into_iter().flatten();
    all.filter_map(|v| v.as_str().map(String::from)).collect()
}

/// The text `args` gives as `key`, no longer than one may be.
fn short(args: &Value, key: &str) -> Result<Option<String>, String> {
    match args[key].as_str() {
        Some(text) if text.len() > TEXT_MOST => {
            Err(format!("refused: `{key}` is over {TEXT_MOST} bytes"))
        }
        text => Ok(text.map(String::from)),
    }
}

/// The paths `args` claims or waits on, as this spyc keeps them: one the map
/// gives as the path here, so it meets a local agent's claim of that file; any
/// other absolute one with its host before it, so it meets none by chance; a
/// relative one as it is. That one holds no wildcard: a pattern that doesn't
/// start at a directory it names would meet other tabs' paths of this machine's,
/// and so tell of them piece by piece. Nor does it spell a host, `gpu:/` before
/// a path: that is how spyc keeps a claim on another host.
fn claimed(args: &Value, map: &PathMap, host: &str) -> Result<Vec<String>, String> {
    let paths = strings(&args["paths"]);
    if paths.is_empty() {
        return Err("missing required parameter: paths".into());
    }
    if paths.len() > PATHS_MOST || paths.iter().any(|p| p.len() > TEXT_MOST) {
        return Err(format!(
            "refused: at most {PATHS_MOST} paths of {TEXT_MOST} bytes; claim a directory with a glob"
        ));
    }
    let wild = |p: &&String| !Path::new(p).is_absolute() && p.contains(['*', '?', '[']);
    if let Some(wild) = paths.iter().find(wild) {
        return Err(format!(
            "refused: {wild} is a relative path with a wildcard: give the whole path on {host}"
        ));
    }
    let of_a_host = |p: &&String| {
        let ends = |c: Component| c.as_os_str().as_encoded_bytes().ends_with(b":");
        !Path::new(p).is_absolute() && Path::new(p).components().any(ends)
    };
    if let Some(path) = paths.iter().find(of_a_host) {
        return Err(format!(
            "refused: {path} spells a host: give the path alone, as it is on {host}"
        ));
    }
    Ok(paths
        .into_iter()
        .map(|path| match map.to_local(&path) {
            Some(here) => here.to_string_lossy().into_owned(),
            None if Path::new(&path).is_absolute() => format!("{host}:{path}"),
            None => path,
        })
        .collect())
}

/// A path of the tab's own claim as it was claimed; `None` for one the map no
/// longer gives.
fn as_claimed(path: &str, map: &PathMap, host: &str) -> Option<String> {
    let there = path
        .strip_prefix(host)
        .and_then(|rest| rest.strip_prefix(':'));
    if let Some(there) = there.filter(|p| Path::new(p).is_absolute()) {
        return Some(there.to_string());
    }
    if Path::new(path).is_absolute() {
        return map.to_remote(Path::new(path));
    }
    Some(path.to_string())
}

/// Leave of each claim in `others`, other tabs', only the paths the map gives
/// as the host's, and how many more it has: whose it is, its PR and its other
/// paths are this machine's.
fn hide_others(others: &mut Value, map: &PathMap) {
    for claim in others.as_array_mut().into_iter().flatten() {
        let paths = strings(&claim["paths"]);
        let there: Vec<String> = paths
            .iter()
            .filter_map(|p| map.to_remote(Path::new(p)))
            .collect();
        *claim = json!({ "paths": there, "not_shown": paths.len() - there.len() });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A door answers its connection's next call once the wait has ended, and
    /// hears no cancel before: the tool's text there promises neither (#817).
    #[test]
    fn the_scope_waits_text_promises_nothing_the_door_doesnt_do() {
        let all = listed_tools();
        let mut tools = all["tools"].as_array().unwrap().iter();
        let wait = tools.find(|t| t["name"] == "wait_for_scope_clear");
        let says = wait.unwrap()["description"].as_str().unwrap();
        assert!(says.contains("hard cap 10m"), "{says}");
        assert!(!says.contains("while it waits"), "{says}");
        assert!(!says.contains("cancelling"), "{says}");
    }

    /// Another tab's claim shows the paths the map gives, as the host's, and no
    /// other path, owner or PR of this machine's.
    #[test]
    fn anothers_claim_shows_mapped_paths_alone() {
        let map = PathMap::new(vec![("/srv/app".into(), "/Users/me/app".into())]);
        let mut others = json!([{
            "owner": "claude ~/secret",
            "pr": "private#1",
            "paths": ["/Users/me/app/a.rs", "/Users/me/other/b.rs", "src/c.rs"],
        }]);
        hide_others(&mut others, &map);
        assert_eq!(
            others,
            json!([{ "paths": ["/srv/app/a.rs"], "not_shown": 2 }])
        );
    }

    /// A claim's paths are kept as the ones here where the map gives them, and
    /// come back as they were claimed.
    #[test]
    fn a_claims_paths_come_back_as_claimed() {
        let map = PathMap::new(vec![("/srv/app".into(), "/Users/me/app".into())]);
        let given = ["/srv/app/*.rs", "/etc/hosts", "src/a.rs"];
        let kept = claimed(&json!({ "paths": given }), &map, "box").unwrap();
        assert_eq!(kept, ["/Users/me/app/*.rs", "box:/etc/hosts", "src/a.rs"]);
        let back: Vec<_> = kept.iter().map(|p| as_claimed(p, &map, "box")).collect();
        assert_eq!(back, given.map(|p| Some(p.to_string())));
        assert_eq!(as_claimed("/Users/me/other", &map, "box"), None);
    }
}
