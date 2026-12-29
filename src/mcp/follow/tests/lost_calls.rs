//! #2063: the calls lost with a spyc are answered before the proxy looks for
//! the next one.

// The guards that tell test files from production read this, not the
// inline `mod tests` that declares the module.
#![cfg(test)]

use std::io::BufReader;
use std::os::unix::net::{UnixListener, UnixStream};
use std::sync::atomic::Ordering;
use std::time::Duration;

use serde_json::{Value, json};

use super::cancelled::WatchedAgent;
use super::{
    LATER_TOOL, OUTLASTS, answers_to, call, calls_with, errs_and_goes, goes_once_heard,
    initialized, initializes, later_fields, later_lookup, later_spyc, not_run, proxy_over,
    stand_in, told_unknown,
};
use crate::mcp::framing::{read_lsp_message, send_message};

/// Two calls in flight when their spyc goes, and no spyc to take the pane.
/// The agent has read that each one's outcome is unknown before the proxy
/// has asked its jar for the next spyc, so no call's wait stands between.
/// Its next call then finds the spyc that takes the pane, bound, and neither
/// lost call reaches that one.
#[test]
fn lost_calls_are_answered_before_the_proxy_looks_for_the_next_spyc() {
    let dir = tempfile::Builder::new()
        .prefix("pf")
        .tempdir_in("/tmp")
        .unwrap();
    let mcp = dir.path().join("spyc.sock");
    let jar = later_lookup(dir.path(), Vec::new(), later_fields(&mcp));
    let (first, server_side) = UnixStream::pair().unwrap();
    let first_spyc = std::thread::spawn(move || goes_once_heard(server_side, "tools/call", 2));
    let mut agent = WatchedAgent::start(dir.path(), &jar, first);
    agent.say(&json!({"jsonrpc": "2.0", "id": 0, "method": "initialize", "params": {}}));
    agent.say(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));
    let lost = [json!(1), json!("two")];
    for id in &lost {
        agent.say(&call(id, "register_scope"));
    }
    for id in &lost {
        assert!(
            agent.until_answer(id),
            "no answer to {id}: {:#?}",
            agent.read
        );
    }
    let asked = jar.lookups.load(Ordering::SeqCst);
    let listener = UnixListener::bind(&mcp).expect("bind the spyc that takes the pane");
    let spyc = std::thread::spawn(move || {
        let (conn, _) = listener.accept().expect("the proxy connects");
        stand_in(conn, &["2024-11-05"], json!({}), Duration::ZERO, false)
    });
    agent.say(&call(&json!(3), "get_spyc_context"));
    let three = agent.until_answer(&json!(3));
    let read = agent.done();
    // Wakes the spyc's accept, at once ended, when the proxy never came.
    drop(UnixStream::connect(&mcp));
    let heard = spyc.join().expect("the spyc ends");
    let first = first_spyc.join().expect("the first spyc ends");
    assert_eq!(
        asked, 0,
        "the proxy asked its jar before it answered the lost calls: {read:#?}"
    );
    assert!(three, "the next call wasn't answered: {read:#?}");
    assert_eq!(initializes(&heard), 1, "{heard:#?}");
    assert_eq!(calls_with(&heard, &json!(3)), 1, "{heard:#?}");
    for id in &lost {
        assert_eq!(calls_with(&first, id), 1, "premise: {first:#?}");
        assert_eq!(calls_with(&heard, id), 0, "{id} went again: {heard:#?}");
        let answers = answers_to(&read, id);
        assert_eq!(answers.len(), 1, "{id}'s answers: {read:#?}");
        assert!(told_unknown(answers[0]), "{id}: {}", answers[0]);
    }
}

/// A spyc on `conn` that answers `initialize`, reads two calls, answers the
/// first "not run" and goes.
fn refuses_the_first_of_two(conn: UnixStream) {
    let mut writer = conn.try_clone().expect("the stand-in's writer");
    let mut reader = BufReader::new(conn);
    let mut refused = None;
    while let Ok(msg) = read_lsp_message(&mut reader) {
        let msg: Value = serde_json::from_str(&msg).expect("the proxy sends JSON");
        let answer = match msg["method"].as_str() {
            Some("initialize") => initialized(&msg, &["2024-11-05"], &json!({})),
            Some("tools/call") => match refused.take() {
                None => {
                    refused = Some(msg["id"].clone());
                    continue;
                }
                Some(id) => {
                    let answer = json!({"jsonrpc": "2.0", "id": id, "error": not_run()});
                    let _ = send_message(&mut writer, &answer.to_string());
                    return;
                }
            },
            _ => continue,
        };
        let _ = send_message(&mut writer, &answer.to_string());
    }
}

/// A call answered "not run" is held while the proxy follows its jar, and
/// the call lost with the spyc doesn't wait for that follow: the agent reads
/// its answer first. No spyc takes the pane, so the held one's comes last.
#[test]
fn a_lost_call_doesnt_wait_for_the_follow_of_one_that_goes_on() {
    let dir = tempfile::Builder::new()
        .prefix("pf")
        .tempdir_in("/tmp")
        .unwrap();
    let mcp = dir.path().join("spyc.sock");
    let jar = later_lookup(dir.path(), Vec::new(), later_fields(&mcp));
    let (first, server_side) = UnixStream::pair().unwrap();
    let first_spyc = std::thread::spawn(move || refuses_the_first_of_two(server_side));
    let mut agent = WatchedAgent::start(dir.path(), &jar, first);
    agent.say(&json!({"jsonrpc": "2.0", "id": 0, "method": "initialize", "params": {}}));
    agent.say(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));
    agent.say(&call(&json!(1), "get_spyc_context"));
    agent.say(&call(&json!(2), "register_scope"));
    let read = agent.done();
    first_spyc.join().expect("the first spyc ends");
    let ids: Vec<&Value> = read.iter().map(|r| &r["id"]).collect();
    assert_eq!(ids, [&json!(0), &json!(2), &json!(1)], "{read:#?}");
    assert!(told_unknown(&read[1]), "the lost call: {}", read[1]);
    assert_eq!(read[2]["error"], not_run(), "the held call: {}", read[2]);
}

/// A call answered "not run" gets the next spyc's whole wait as it goes on,
/// not what is left of its wait on the spyc that went: the next one publishes
/// a longer budget for the tool, takes longer over it than the first one's
/// wait, and its answer is the agent's. Takes [`OUTLASTS`].
#[test]
fn a_call_that_goes_on_waits_by_the_budget_of_the_spyc_it_goes_to() {
    let dir = tempfile::Builder::new()
        .prefix("pf")
        .tempdir_in("/tmp")
        .unwrap();
    let mcp = dir.path().join("later-spyc.sock");
    let budgets = json!({LATER_TOOL: 60_000, "default": 5_000});
    let later = later_spyc(&mcp, &["2024-11-05"], budgets, OUTLASTS);
    let jar = later_lookup(dir.path(), Vec::new(), later_fields(&mcp));
    let (first, server_side) = UnixStream::pair().unwrap();
    let first_spyc = std::thread::spawn(move || errs_and_goes(server_side, &not_run(), true));
    let id = json!(1);
    let read = proxy_over(
        dir.path(),
        first,
        Some(&jar),
        &[
            json!({"jsonrpc": "2.0", "id": 0, "method": "initialize", "params": {}}),
            json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
            call(&id, LATER_TOOL),
        ],
    );
    // Wakes the later spyc's accept, at once ended, when the proxy never came.
    drop(UnixStream::connect(&mcp));
    let heard = later.join().expect("the later spyc ends");
    let first = first_spyc.join().expect("the first spyc ends");
    assert_eq!(calls_with(&first, &id), 1, "premise: {first:#?}");
    assert_eq!(calls_with(&heard, &id), 1, "premise: {heard:#?}");
    let answers = answers_to(&read, &id);
    assert_eq!(answers.len(), 1, "the call's answers: {read:#?}");
    assert_eq!(
        answers[0]["result"]["content"][0]["text"], "later",
        "the agent's answer isn't the later spyc's: {}",
        answers[0]
    );
}

/// #817, #2107: a wait and the call after it, on this build's own server, as
/// their pane moves to another spyc. Neither did anything on the first, so
/// both go on to the spyc that has the pane, once each, and the agent reads
/// that one's answer to each.
#[test]
fn a_wait_and_the_call_after_it_both_go_on_as_their_pane_moves() {
    use crate::mcp_cmd::{McpCommand, McpRequest, McpResponse};

    const PANE: &str = "moved-817-both";
    let dir = tempfile::Builder::new()
        .prefix("pf")
        .tempdir_in("/tmp")
        .unwrap();
    let mcp = dir.path().join("later-spyc.sock");
    let later = later_spyc(&mcp, &["2024-11-05"], json!({}), Duration::ZERO);
    let jar = later_lookup(dir.path(), Vec::new(), later_fields(&mcp));
    let (first, server_side) = UnixStream::pair().unwrap();
    let (tx, rx) = std::sync::mpsc::channel::<McpRequest>();
    let (moved_tx, moved) = std::sync::mpsc::channel();
    let main_loop = std::thread::spawn(move || {
        let mut waits = Vec::new();
        let mut heard = Vec::new();
        for McpRequest { command, reply, .. } in rx {
            heard.push(format!("{command:?}"));
            let message = match command {
                McpCommand::WaitForScopeClear { .. } => {
                    waits.push(reply);
                    crate::mcp::panes_moved([PANE.to_string()]);
                    let _ = moved_tx.send(());
                    continue;
                }
                McpCommand::Bind { .. } => {
                    json!({"pane": true, "project": "0192f0e4-7c3a-7b2e-9a51-3c1d2e4f5a6b"})
                }
                _ => json!({}),
            };
            let message = message.to_string();
            let _ = reply.send(McpResponse::Ok { message });
        }
        (heard, waits)
    });
    let context = dir.path().join("context.json");
    std::thread::spawn(move || {
        let _ = crate::mcp::server::handle_socket_connection(server_side, &context, &tx);
    });
    let mut agent = WatchedAgent::start(dir.path(), &jar, first);
    agent.say(
        &json!({"jsonrpc": "2.0", "id": 0, "method": "initialize", "params": {
                   "_meta": {crate::mcp::protocol::PANE_ID_META: PANE}}}),
    );
    agent.say(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));
    agent.say(
        &json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {
        "name": "wait_for_scope_clear",
        "arguments": {"paths": ["src/a.rs"], "timeout_ms": 600_000}}}),
    );
    crate::patience::until("the wait to park", Duration::from_millis(5), || {
        moved.try_recv().is_ok()
    });
    agent.say(&call(&json!(2), "list_scopes"));
    let answered = [1, 2].iter().all(|id| agent.until_answer(&json!(id)));
    let read = agent.done();
    crate::mcp::panes_returned(&[PANE.to_string()]);
    // Wakes the later spyc's accept, at once ended, when the proxy never came.
    drop(UnixStream::connect(&mcp));
    let went_on = later.join().expect("the later spyc ends");
    assert!(answered, "a call wasn't answered: {read:#?}");
    for id in [1, 2] {
        let id = json!(id);
        assert_eq!(calls_with(&went_on, &id), 1, "{id}: {went_on:#?}");
        let answers = answers_to(&read, &id);
        assert_eq!(answers.len(), 1, "{id}'s answers: {read:#?}");
        assert_eq!(answers[0]["result"], json!({}), "{}", answers[0]);
    }
    let (heard, _waits) = main_loop.join().expect("the first spyc's loop ends");
    assert!(
        !heard.iter().any(|c| c == "ListScopes"),
        "the call after the move ran: {heard:?}"
    );
}
