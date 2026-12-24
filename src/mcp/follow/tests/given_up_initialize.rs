//! #2259: an `initialize` the proxy gives up, as a follow's wait for it ran
//! out or the agent cancelled it, still binds the session: the next call
//! reaches a spyc that has had it.

// The guards that tell test files from production read this, not the
// inline `mod tests` that declares the module.
#![cfg(test)]

use std::io::BufReader;
use std::os::unix::net::{UnixListener, UnixStream};
use std::time::Duration;

use serde_json::{Value, json};

use super::super::Binding;
use super::cancelled::WatchedAgent;
use super::{answers_to, call, calls_with, initializes, later_fields, later_lookup, stand_in};
use crate::mcp::framing::read_lsp_message;

/// When the proxy's first spyc goes, never having answered `initialize`.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Goes {
    /// Before the agent speaks: the `initialize` has a follow of its own.
    Unspoken,
    /// Once it has read the `initialize`: the proxy follows for it.
    AtInitialize,
    /// Once it has read the agent's cancel of it.
    AtCancel,
}

/// Reads `conn` until `method` comes, answers nothing and goes.
fn goes_at(conn: UnixStream, method: &str) {
    let mut reader = BufReader::new(conn);
    while let Ok(msg) = read_lsp_message(&mut reader) {
        let msg: Value = serde_json::from_str(&msg).expect("the proxy sends JSON");
        if msg["method"] == method {
            return;
        }
    }
}

/// The agent's `initialize` is given up: its first spyc goes as `goes` says,
/// no spyc takes the pane within its wait, and with `cancelled` the agent
/// cancels it. Then a spyc takes the pane and the agent sends a call: that
/// spyc hears the `initialize`, then the call, once.
fn a_call_after_it_is_bound(goes: Goes, cancelled: bool) {
    let dir = tempfile::Builder::new()
        .prefix("pf")
        .tempdir_in("/tmp")
        .unwrap();
    let mcp = dir.path().join("spyc.sock");
    let jar = later_lookup(dir.path(), Vec::new(), later_fields(&mcp));
    let (first, server_side) = UnixStream::pair().unwrap();
    let mut agent = WatchedAgent::start(dir.path(), &jar, first);
    // macOS refuses a timeout on a socket whose peer has closed.
    agent.logged("proxy: ready", 1);
    let init = json!({"jsonrpc": "2.0", "id": 0, "method": "initialize", "params": {}});
    let first_spyc = match goes {
        Goes::Unspoken => {
            drop(server_side);
            agent.logged("proxy: the spyc went", 1);
            None
        }
        Goes::AtInitialize => Some(std::thread::spawn(move || {
            goes_at(server_side, "initialize");
        })),
        Goes::AtCancel => Some(std::thread::spawn(move || {
            goes_at(server_side, "notifications/cancelled");
        })),
    };
    agent.say(&init);
    agent.logged("proxy: stdin → socket", 1);
    if goes == Goes::AtInitialize {
        agent.logged("proxy: the spyc went", 1);
    }
    if cancelled {
        agent.cancel(&json!(0));
    }
    if goes == Goes::AtCancel {
        agent.logged("proxy: the spyc went", 1);
    } else {
        // The `initialize`'s whole wait: no spyc has taken the pane yet.
        agent.logged("names no spyc that answers", 1);
    }
    let listener = UnixListener::bind(&mcp).expect("bind the spyc that takes the pane");
    let spyc = std::thread::spawn(move || {
        let (conn, _) = listener.accept().expect("the proxy connects");
        stand_in(conn, &["2024-11-05"], json!({}), Duration::ZERO, false)
    });
    agent.say(&call(&json!(1), "create_worktree"));
    let one = agent.until_answer(&json!(1));
    let read = agent.done();
    // Wakes the spyc's accept, at once ended, when the proxy never came.
    drop(UnixStream::connect(&mcp));
    let heard = spyc.join().expect("the spyc ends");
    if let Some(first_spyc) = first_spyc {
        first_spyc.join().expect("the first spyc ends");
    }
    assert!(one, "premise: the call was answered: {read:#?}");
    assert_eq!(calls_with(&heard, &json!(1)), 1, "{heard:#?}");
    assert_eq!(
        heard.first().map(|m| &m["method"]),
        Some(&json!("initialize")),
        "the call reached a spyc nothing had bound: {heard:#?}"
    );
    assert_eq!(initializes(&heard), 1, "{heard:#?}");
    let to_init = answers_to(&read, &json!(0));
    if cancelled {
        assert!(to_init.is_empty(), "{read:#?}");
    } else {
        assert_eq!(to_init.len(), 1, "{read:#?}");
        assert!(to_init[0].get("error").is_some(), "premise: {}", to_init[0]);
    }
}

#[test]
fn a_call_after_an_initialize_whose_follow_ran_out_reaches_the_next_spyc_bound() {
    a_call_after_it_is_bound(Goes::AtInitialize, false);
}

#[test]
fn a_call_after_an_initialize_whose_own_follow_ran_out_reaches_the_next_spyc_bound() {
    a_call_after_it_is_bound(Goes::Unspoken, false);
}

#[test]
fn a_call_after_an_initialize_cancelled_before_its_spyc_went_reaches_the_next_spyc_bound() {
    a_call_after_it_is_bound(Goes::AtCancel, true);
}

#[test]
fn a_call_after_an_initialize_cancelled_as_the_proxy_follows_reaches_the_next_spyc_bound() {
    a_call_after_it_is_bound(Goes::AtInitialize, true);
}

#[test]
fn a_call_after_an_initialize_cancelled_in_its_own_follow_reaches_the_next_spyc_bound() {
    a_call_after_it_is_bound(Goes::Unspoken, true);
}

/// An `initialize` given up once one was answered changes nothing a follow
/// replays: the session keeps the version it negotiated, which the answered
/// one asks for, not the newer one the agent asks for each time.
#[test]
fn an_initialize_given_up_after_an_answered_one_leaves_the_sessions_version() {
    let asks = json!({"jsonrpc": "2.0", "id": 0, "method": "initialize",
                      "params": {"protocolVersion": "2025-06-18"}})
    .to_string();
    let answer = json!({"jsonrpc": "2.0", "id": 0,
                        "result": {"protocolVersion": "2024-11-05"}})
    .to_string();
    let mut binding = Binding::default();
    binding.answered(&asks, &answer);
    binding.let_go(&asks);
    let replayed: Vec<Value> = binding
        .replay()
        .map(|m| serde_json::from_str(m).expect("a replay is JSON"))
        .collect();
    assert_eq!(replayed.len(), 1, "{replayed:#?}");
    assert_eq!(
        replayed[0]["params"]["protocolVersion"], "2024-11-05",
        "{}",
        replayed[0]
    );
}
