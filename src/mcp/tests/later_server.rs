//! A proxy outlives the spyc it started with: after `:upgrade` or `^d` it
//! serves its agent against a later build (H5, #1440). These run the real
//! proxy against a stand-in for that later server: one whose tool takes longer
//! than this proxy's own table allows, and one that sends a message nobody
//! asked for.

use std::os::unix::net::UnixStream;
use std::time::Duration;

use super::*;

/// How long the proxy waits on the server at the least, in place of
/// [`PROXY_IO_TIMEOUT`]'s 20 s.
const IO_TIMEOUT: Duration = Duration::from_millis(200);

fn call(id: u64, name: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "method": "tools/call",
           "params": {"name": name, "arguments": {}}})
}

/// The agent's `messages`, after an `initialize`, through the real proxy to
/// `server`, which answers each message it reads: the lines the agent reads.
fn through_proxy(
    messages: &[Value],
    server: impl Fn(&Value) -> Vec<Value> + Send + 'static,
) -> Vec<Value> {
    let (agent_side, server_side) = UnixStream::pair().unwrap();
    let serving = std::thread::spawn(move || {
        let mut writer = server_side.try_clone().unwrap();
        let mut reader = io::BufReader::new(server_side);
        while let Ok(msg) = read_lsp_message(&mut reader) {
            let msg: Value = serde_json::from_str(&msg).unwrap();
            for out in server(&msg) {
                if send_message(&mut writer, &out.to_string()).is_err() {
                    return;
                }
            }
        }
    });
    let initialize = json!({"jsonrpc": "2.0", "id": 0, "method": "initialize", "params": {}});
    let stdin: String = std::iter::once(&initialize)
        .chain(messages)
        .map(|m| m.to_string() + "\n")
        .collect();
    let mut stdout = Vec::new();
    crate::mcp::server::proxy_io(
        Cursor::new(stdin),
        &mut stdout,
        agent_side,
        None,
        None,
        IO_TIMEOUT,
    )
    .unwrap();
    let _ = serving.join();
    std::str::from_utf8(&stdout)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}

fn result(id: &Value, text: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": id,
           "result": {"content": [{"type": "text", "text": text}]}})
}

fn text_of(replies: &[Value], id: u64) -> Option<&str> {
    replies
        .iter()
        .find(|r| r["id"] == id)
        .and_then(|r| r["result"]["content"][0]["text"].as_str())
}

/// A later spyc's tool takes longer than this proxy's own table gives any
/// tool it doesn't know. The server said so in `initialize`'s result, and
/// the proxy waits by that, so the answer reaches the agent and the
/// connection lives on.
#[test]
fn a_later_servers_longer_tool_is_waited_out_on_its_word() {
    let own = crate::mcp::deadline::proxy_wait(&call(1, "later_tool"), IO_TIMEOUT);
    let takes = own + Duration::from_secs(1);
    let said = u64::try_from((takes + Duration::from_secs(5)).as_millis()).unwrap();
    let replies = through_proxy(
        &[call(1, "later_tool"), call(2, "quick_tool")],
        move |msg| {
            let id = &msg["id"];
            match (msg["method"].as_str(), msg["params"]["name"].as_str()) {
                (Some("initialize"), _) => vec![json!({"jsonrpc": "2.0", "id": id, "result": {
                    "protocolVersion": "2024-11-05",
                    "capabilities": {"tools": {}},
                    "serverInfo": {"name": "spyc", "version": "later"},
                    "_meta": {"spyc/replyBudgets": {"defaultMs": 5_000, "tools": {"later_tool": said}}},
                }})],
                (_, Some("later_tool")) => {
                    std::thread::sleep(takes);
                    vec![result(id, "late")]
                }
                (_, Some(_)) => vec![result(id, "quick")],
                _ => Vec::new(),
            }
        },
    );
    assert_eq!(
        text_of(&replies, 1),
        Some("late"),
        "the proxy gave up before the server's word ({own:?} by its own table): {replies:#?}"
    );
    assert_eq!(
        text_of(&replies, 2),
        Some("quick"),
        "the connection ended: {replies:#?}"
    );
}

/// A later spyc sends a notification nobody asked for before its reply. The
/// agent gets it, and every reply still goes to its own call.
#[test]
fn a_server_notification_reaches_the_agent_and_the_replies_keep_step() {
    let changed = json!({"jsonrpc": "2.0", "method": "notifications/tools/list_changed"});
    let sent = changed.clone();
    let replies = through_proxy(&[call(1, "first"), call(2, "second")], move |msg| {
        let id = &msg["id"];
        match (msg["method"].as_str(), msg["params"]["name"].as_str()) {
            (Some("initialize"), _) => vec![json!({"jsonrpc": "2.0", "id": id, "result": {}})],
            (_, Some("first")) => vec![sent.clone(), result(id, "one")],
            (_, Some("second")) => vec![result(id, "two")],
            _ => Vec::new(),
        }
    });
    assert!(
        replies.contains(&changed),
        "the notification never reached the agent: {replies:#?}"
    );
    assert_eq!(text_of(&replies, 1), Some("one"), "{replies:#?}");
    assert_eq!(
        text_of(&replies, 2),
        Some("two"),
        "call 2 got another call's reply: {replies:#?}"
    );
}

/// This server states, in `initialize`'s result, the budgets it answers
/// within, so a proxy of an earlier build waits by them.
#[test]
fn this_server_states_its_own_budgets() {
    let input = make_request(1, "initialize", json!({}));
    let mut reader = Cursor::new(input.into_bytes());
    let msg = read_lsp_message(&mut reader).unwrap();
    let mut output = Vec::new();
    dispatch(&mut output, &msg, Path::new("/tmp"), None).unwrap();
    let reply = parse_response(&output);
    assert_eq!(
        crate::mcp::deadline::Budgets::stated_in(&reply),
        Some(crate::mcp::deadline::Budgets::this_build()),
        "{reply:#?}"
    );
}
