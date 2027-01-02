//! #2235: an `initialize` a spyc answers late: the agent's, whose wait ran
//! out, and a follow's replay.

// The guards that tell test files from production read this, not the
// inline `mod tests` that declares the module.
#![cfg(test)]

use std::io::{BufReader, Write as _};
use std::os::unix::net::{UnixListener, UnixStream};
use std::sync::mpsc;
use std::time::Duration;

use serde_json::{Value, json};
use spyc_jar::awaited::Awaited;

use super::{
    LATER_TOOL, Staged, answers_to, call, calls_with, ended_at, going, initialized, later_fields,
    later_lookup, not_run, read_to_answer, refuses_the_replay, stand_in,
};
use crate::mcp::framing::{read_lsp_message, send_message};

/// The proxy's first spyc, on `conn`: it answers `initialize` once `told`
/// says the agent has read that the request's wait ran out, then answers the
/// first `tools/call` "not run" and goes, as the spyc a pane left does. What
/// it heard.
fn answers_late_and_goes(conn: UnixStream, told: &mpsc::Receiver<()>) -> Vec<Value> {
    let mut writer = conn.try_clone().expect("the stand-in's writer");
    let mut reader = BufReader::new(conn);
    let mut heard = Vec::new();
    while let Ok(msg) = read_lsp_message(&mut reader) {
        let msg: Value = serde_json::from_str(&msg).expect("the proxy sends JSON");
        heard.push(msg.clone());
        let answer = match msg["method"].as_str() {
            Some("initialize") => {
                // A test that ends early drops the sender, which ends this
                // wait too.
                let _ = told.recv();
                initialized(&msg, &["2024-11-05"], &json!({}))
            }
            Some("tools/call") => {
                let answer = json!({"jsonrpc": "2.0", "id": msg["id"], "error": not_run()});
                let _ = send_message(&mut writer, &answer.to_string());
                break;
            }
            _ => continue,
        };
        if send_message(&mut writer, &answer.to_string()).is_err() {
            break;
        }
    }
    heard
}

/// The agent's `initialize` went unanswered within its wait, and its spyc
/// answered it late, then answered a call "not run" and went. The follow
/// replays that `initialize` as it would an answered one, so it passes the
/// spyc that refuses it for the one that takes it, and the call goes there
/// once: it never reaches a spyc that refused the replay.
#[test]
fn a_held_call_after_an_initialize_whose_wait_ran_out_passes_a_spyc_that_refuses_the_replay() {
    let dir = tempfile::Builder::new()
        .prefix("pf")
        .tempdir_in("/tmp")
        .unwrap();
    let mcp = dir.path().join("spyc.sock");
    let listener = UnixListener::bind(&mcp).expect("bind the stand-in spyc's socket");
    let jar = later_lookup(dir.path(), Vec::new(), later_fields(&mcp));
    let (first, server_side) = UnixStream::pair().unwrap();
    let (told, told_rx) = mpsc::channel();
    let first_spyc = std::thread::spawn(move || answers_late_and_goes(server_side, &told_rx));
    // Its first two connections are the spyc the pane left; the third is the
    // spyc that has it now.
    let spycs = std::thread::spawn(move || {
        let mut heard = Vec::new();
        for _ in 0..2 {
            let (conn, _) = listener.accept().expect("a connection from the proxy");
            heard.push(refuses_the_replay(conn));
        }
        let (conn, _) = listener.accept().expect("a connection from the proxy");
        heard.push(stand_in(
            conn,
            &["2024-11-05"],
            json!({}),
            Duration::ZERO,
            false,
        ));
        heard
    });
    let (mut agent, stdin) = UnixStream::pair().unwrap();
    let (stdout, from_proxy) = UnixStream::pair().unwrap();
    let proxy = {
        let (dir, socket) = (dir.path().to_path_buf(), jar.socket.clone());
        std::thread::spawn(move || {
            // The `initialize`'s wait, and the bound on each spyc's answer
            // to the replay.
            crate::state::with_state_root(&dir, || {
                crate::mcp::server::proxy_following(
                    BufReader::new(Awaited(stdin)),
                    stdout,
                    first,
                    (None, None, Some(&socket)),
                    super::IO_TIMEOUT,
                )
            })
            .unwrap();
        })
    };
    for msg in [
        json!({"jsonrpc": "2.0", "id": 0, "method": "initialize", "params": {}}),
        json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
    ] {
        writeln!(agent, "{msg}").expect("the agent's line");
    }
    let mut from_proxy = BufReader::new(from_proxy);
    let mut read = Vec::new();
    read_to_answer(&mut from_proxy, &mut read, &json!(0));
    let init = answers_to(&read, &json!(0));
    assert!(
        init[0].get("error").is_some(),
        "premise: the initialize's wait ran out: {read:#?}"
    );
    told.send(()).expect("the first spyc waits");
    let id = json!(1);
    let line = call(&id, "register_scope");
    writeln!(agent, "{line}").expect("the agent's line");
    read_to_answer(&mut from_proxy, &mut read, &id);
    agent
        .shutdown(std::net::Shutdown::Write)
        .expect("the agent's input ends");
    proxy.join().expect("the proxy ends");
    let heard = ended_at(&mcp, spycs);
    let first = first_spyc.join().expect("the first spyc ends");
    assert_eq!(
        calls_with(&first, &id),
        1,
        "premise: the first spyc read the call: {first:#?}"
    );
    let counts: Vec<usize> = heard.iter().map(|h| calls_with(h, &id)).collect();
    assert_eq!(
        counts,
        [0, 0, 1],
        "the call's arrivals at each connection: {heard:#?}"
    );
    let answers = answers_to(&read, &id);
    assert_eq!(answers.len(), 1, "the call's answers: {read:#?}");
    assert!(
        answers[0].get("result").is_some(),
        "the agent's answer isn't the spyc's that took the replay: {}",
        answers[0]
    );
}

/// How late the spyc a proxy follows to answers the follow's replay: a
/// loaded machine's pace, well inside the follow tests' wait on a spyc's
/// answer, [`super::IO_TIMEOUT`].
const LOADED_PACE: Duration = Duration::from_secs(1);

/// A spyc at `mcp` that answers the follow's replayed `initialize` at
/// [`LOADED_PACE`], then serves the connection as [`stand_in`] does: what it
/// heard. A connection that ends before the replay, the test's wake when the
/// proxy never came, is heard as nothing.
fn answers_the_replay_late(mcp: &std::path::Path) -> std::thread::JoinHandle<Vec<Value>> {
    let listener = UnixListener::bind(mcp).expect("bind the later spyc's socket");
    std::thread::spawn(move || {
        let (conn, _) = listener.accept().expect("the proxy connects");
        let reading = conn.try_clone().expect("the later spyc's reader");
        let Ok(replay) = read_lsp_message(&mut BufReader::new(reading)) else {
            return Vec::new();
        };
        let replay: Value = serde_json::from_str(&replay).expect("the proxy sends JSON");
        std::thread::sleep(LOADED_PACE);
        let answer = initialized(&replay, &["2024-11-05"], &json!({}));
        let mut writer = conn.try_clone().expect("the later spyc's writer");
        let _ = send_message(&mut writer, &answer.to_string());
        let mut heard = vec![replay];
        heard.extend(stand_in(
            conn,
            &["2024-11-05"],
            json!({}),
            Duration::ZERO,
            false,
        ));
        heard
    })
}

/// The spyc a proxy follows to answers the replay at a loaded machine's
/// pace. It is followed, not passed by as a spyc that refuses the replay:
/// the call after the follow goes there and the agent reads its answer.
#[test]
fn a_spyc_that_answers_the_replay_at_a_loaded_pace_takes_the_call_after_the_follow() {
    let dir = tempfile::Builder::new()
        .prefix("pf")
        .tempdir_in("/tmp")
        .unwrap();
    let mcp = dir.path().join("later-spyc.sock");
    let later = answers_the_replay_late(&mcp);
    let jar = later_lookup(dir.path(), Vec::new(), later_fields(&mcp));
    let mut agent = Staged::start(dir.path(), &jar, json!({}));
    agent.say(&[
        json!({"jsonrpc": "2.0", "id": 0, "method": "initialize", "params": {}}),
        json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
        going(),
    ]);
    // Answered once the first spyc has gone: the proxy follows the jar for
    // the call after it.
    agent.answer_to(9);
    agent.say(&[json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
               "params": {"name": LATER_TOOL, "arguments": {}}})]);
    let (read, _) = agent.done();
    // Wakes the later spyc's accept, at once ended, when the proxy never came.
    drop(UnixStream::connect(&mcp));
    let heard = later.join().expect("the later spyc ends");
    assert!(
        heard.first().is_some_and(|m| m["method"] == "initialize"),
        "premise: the proxy replayed initialize to the later spyc: {heard:#?}"
    );
    let answer = read.iter().find(|r| r["id"] == 1);
    assert_eq!(
        answer.map(|a| &a["result"]["content"][0]["text"]),
        Some(&json!("later")),
        "the call wasn't answered by the spyc that answered the replay late: {read:#?}"
    );
}
