//! A later spyc may send what the agent didn't ask for: a notification such
//! as `notifications/tools/list_changed`, or a request of its own. The stdio
//! proxy passes each to the agent, and still gives each of the agent's
//! requests its own reply (#1440).

use std::io::Write as _;
use std::os::unix::net::UnixStream;
use std::sync::mpsc;
use std::time::Duration;

use super::*;
use crate::mcp_cmd::{McpRequest, McpResponse};

/// How long the proxy waits on the server here, in place of
/// [`PROXY_IO_TIMEOUT`]'s 20 s.
const IO_TIMEOUT: Duration = Duration::from_millis(200);

/// A write to a proxy that has gone fails, and the stand-in's next read ends it.
fn send(writer: &mut UnixStream, msg: &Value) {
    let _ = send_message(writer, &msg.to_string());
}

fn reply(id: &Value, result: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "result": result})
}

/// A later spyc on `conn`: a notification before its answer to
/// `initialize`, and a request of its own before its answer to
/// `tools/list`. What it heard, in order.
fn later_spyc(conn: UnixStream) -> std::thread::JoinHandle<Vec<Value>> {
    std::thread::spawn(move || {
        let mut writer = conn.try_clone().expect("the stand-in's writer");
        let mut reader = io::BufReader::new(conn);
        let mut heard = Vec::new();
        while let Ok(msg) = read_lsp_message(&mut reader) {
            let msg: Value = serde_json::from_str(&msg).expect("the proxy sends JSON");
            heard.push(msg.clone());
            let (Some(id), Some(method)) = (msg.get("id"), msg["method"].as_str()) else {
                continue;
            };
            match method {
                "initialize" => {
                    send(
                        &mut writer,
                        &json!({"jsonrpc": "2.0", "method": "notifications/tools/list_changed"}),
                    );
                    let result = json!({
                        "protocolVersion": "2024-11-05",
                        "capabilities": {"tools": {"listChanged": true}},
                        "serverInfo": {"name": "a later spyc", "version": "0"},
                    });
                    send(&mut writer, &reply(id, result));
                }
                "tools/list" => {
                    send(
                        &mut writer,
                        &json!({"jsonrpc": "2.0", "id": "later-1", "method": "roots/list"}),
                    );
                    send(&mut writer, &reply(id, json!({"tools": []})));
                }
                _ => send(&mut writer, &reply(id, json!({"answers": method}))),
            }
        }
        heard
    })
}

/// What the agent reads of `msg`: the method of a message it didn't ask
/// for, or the id its reply answers.
fn read_as(msg: &Value) -> String {
    msg["method"]
        .as_str()
        .map_or_else(|| format!("reply {}", msg["id"]), str::to_owned)
}

#[test]
fn a_later_spycs_unasked_messages_reach_the_agent_and_each_request_its_own_reply() {
    let (agent_side, server_side) = UnixStream::pair().unwrap();
    let later = later_spyc(server_side);
    let stdin = [
        json!({"jsonrpc": "2.0", "id": 0, "method": "initialize", "params": {}}),
        json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
        json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}),
        // The agent's answer to the spyc's own request, which gets no reply.
        json!({"jsonrpc": "2.0", "id": "later-1", "result": {"roots": []}}),
        json!({"jsonrpc": "2.0", "id": 2, "method": "ping"}),
    ]
    .map(|m| m.to_string() + "\n")
    .concat();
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
    let heard = later.join().expect("the stand-in ends");
    let read: Vec<Value> = std::str::from_utf8(&stdout)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(
        read.iter().map(read_as).collect::<Vec<_>>(),
        [
            "notifications/tools/list_changed",
            "reply 0",
            "roots/list",
            "reply 1",
            "reply 2",
        ],
        "{read:#?}"
    );
    assert_eq!(read[4]["result"]["answers"], "ping", "{read:#?}");
    assert!(
        heard
            .iter()
            .any(|m| m["id"] == "later-1" && m["result"]["roots"].is_array()),
        "the agent's answer to the spyc's request didn't reach it: {heard:#?}"
    );
}

/// #1440: a later spyc asks the agent something in the middle of a call
/// (`roots/list`, an elicitation) and replies once answered. The proxy passes
/// the spyc's request on before the call's reply, which would otherwise never
/// come.
#[test]
fn refute_1440_a_spycs_request_mid_call_reaches_the_agent_before_the_calls_reply() {
    let (agent_side, server_side) = UnixStream::pair().unwrap();
    let spyc = std::thread::spawn(move || {
        let mut writer = server_side.try_clone().expect("the stand-in's writer");
        let mut reader = io::BufReader::new(server_side);
        while let Ok(msg) = read_lsp_message(&mut reader) {
            let msg: Value = serde_json::from_str(&msg).expect("the proxy sends JSON");
            let (Some(id), Some(method)) = (msg.get("id").cloned(), msg["method"].as_str()) else {
                continue;
            };
            if method == "tools/call" {
                send(
                    &mut writer,
                    &json!({"jsonrpc": "2.0", "id": "later-1", "method": "roots/list"}),
                );
                let _ = reader
                    .get_ref()
                    .set_read_timeout(Some(Duration::from_secs(15)));
                let answered = read_lsp_message(&mut reader).is_ok();
                send(&mut writer, &reply(&id, json!({"answered": answered})));
            } else {
                send(&mut writer, &reply(&id, json!({})));
            }
        }
    });
    let stdin = [
        json!({"jsonrpc": "2.0", "id": 0, "method": "initialize", "params": {}}),
        json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
        json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
               "params": {"name": "a_later_tool", "arguments": {}}}),
        json!({"jsonrpc": "2.0", "id": "later-1", "result": {"roots": []}}),
    ]
    .map(|m| m.to_string() + "\n")
    .concat();
    let mut stdout = Vec::new();
    let _ = crate::mcp::server::proxy_io(
        Cursor::new(stdin),
        &mut stdout,
        agent_side,
        None,
        None,
        IO_TIMEOUT,
    );
    drop(spyc);
    let read: Vec<Value> = std::str::from_utf8(&stdout)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    let call = read.iter().find(|r| r["id"] == 1);
    assert_eq!(
        call.map(|c| &c["result"]["answered"]),
        Some(&json!(true)),
        "the call the spyc answers once the agent has answered it: {read:#?}"
    );
}

/// How long the proxy waits on the server at the least in the tests below
/// that end with every request answered: past what a loaded machine takes
/// to pass a message on, so no wait runs out.
const PATIENT: Duration = Duration::from_secs(10);
/// The most a stand-in spyc or agent here waits for a message: a hang guard,
/// past the proxy's longest wait in these tests.
const HANG_GUARD: Duration = Duration::from_secs(30);

/// An agent at the other end of the proxy's standard input and output: it
/// writes a line the proxy reads, and reads each line the proxy writes, as
/// it comes.
struct Agent {
    writer: UnixStream,
    reader: io::BufReader<UnixStream>,
}

impl Agent {
    fn say(&mut self, msg: &Value) {
        let _ = writeln!(self.writer, "{msg}");
    }

    /// The proxy's next line; `None` once it has ended.
    fn hear(&mut self) -> Option<Value> {
        let mut line = String::new();
        match io::BufRead::read_line(&mut self.reader, &mut line) {
            Ok(0) | Err(_) => None,
            Ok(_) => serde_json::from_str(&line).ok(),
        }
    }

    /// Close the proxy's standard input, as an agent that exits does.
    fn done(&self) {
        let _ = self.writer.shutdown(std::net::Shutdown::Write);
    }
}

/// The proxy between an [`Agent`] and the spyc at `spyc`, on a thread of
/// its own, waiting at least `floor` on the spyc.
fn proxy_for(spyc: UnixStream, floor: Duration) -> (Agent, std::thread::JoinHandle<()>) {
    let (agent_end, proxy_end) = UnixStream::pair().unwrap();
    let stdin = io::BufReader::new(proxy_end.try_clone().unwrap());
    let proxy = std::thread::spawn(move || {
        let _ = crate::mcp::server::proxy_io(stdin, proxy_end, spyc, None, None, floor);
    });
    let _ = agent_end.set_read_timeout(Some(HANG_GUARD));
    let agent = Agent {
        writer: agent_end.try_clone().unwrap(),
        reader: io::BufReader::new(agent_end),
    };
    (agent, proxy)
}

/// A stand-in spyc's next message from the proxy, within [`HANG_GUARD`].
fn next_from(reader: &mut io::BufReader<UnixStream>) -> Option<Value> {
    let _ = reader.get_ref().set_read_timeout(Some(HANG_GUARD));
    read_lsp_message(reader)
        .ok()
        .and_then(|msg| serde_json::from_str(&msg).ok())
}

fn call(id: u64) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "method": "tools/call",
           "params": {"name": "a_later_tool", "arguments": {}}})
}

/// #1440: the agent cancels a call while the spyc works on it. The cancel
/// reaches the spyc before the call ends; the spyc, as MCP asks, doesn't
/// answer the cancelled call; and the session goes on, a request after it
/// answered.
#[test]
fn an_agents_cancel_reaches_the_spyc_mid_call() {
    let (proxy_side, server_side) = UnixStream::pair().unwrap();
    let spyc = std::thread::spawn(move || {
        let mut writer = server_side.try_clone().expect("the stand-in's writer");
        let mut reader = io::BufReader::new(server_side);
        let mut cancelled_mid_call = false;
        while let Some(msg) = next_from(&mut reader) {
            match msg["method"].as_str() {
                // The call runs until the agent cancels it.
                Some("tools/call") => {
                    let next = next_from(&mut reader);
                    cancelled_mid_call = next.is_some_and(|next| {
                        next["method"] == "notifications/cancelled"
                            && next["params"]["requestId"] == msg["id"]
                    });
                    if !cancelled_mid_call {
                        send(&mut writer, &reply(&msg["id"], json!({})));
                    }
                }
                Some("ping") => send(&mut writer, &reply(&msg["id"], json!({}))),
                _ => {}
            }
        }
        cancelled_mid_call
    });
    let (mut agent, proxy) = proxy_for(proxy_side, PATIENT);
    agent.say(&call(1));
    let cancel = json!({"jsonrpc": "2.0", "method": "notifications/cancelled",
                        "params": {"requestId": 1, "reason": "the user pressed Esc"}});
    agent.say(&cancel);
    agent.say(&json!({"jsonrpc": "2.0", "id": 2, "method": "ping"}));
    let heard = agent.hear();
    agent.done();
    proxy.join().expect("the proxy ends");
    assert!(
        spyc.join().expect("the stand-in ends"),
        "the agent's cancel didn't reach the spyc while the call ran"
    );
    assert_eq!(
        heard
            .as_ref()
            .map(|h| (&h["id"], h.get("result").is_some())),
        Some((&json!(2), true)),
        "the next request after the cancelled call wasn't answered: {heard:#?}"
    );
}

/// #1440: a later spyc asks the agent something in the middle of a call and
/// answers the call with what the agent said. The request reaches the agent
/// while the call waits, and the agent's answer reaches the spyc.
#[test]
fn a_spycs_request_mid_call_reaches_the_agent_and_its_answer_the_spyc() {
    let (proxy_side, server_side) = UnixStream::pair().unwrap();
    let spyc = std::thread::spawn(move || {
        let mut writer = server_side.try_clone().expect("the stand-in's writer");
        let mut reader = io::BufReader::new(server_side);
        while let Some(msg) = next_from(&mut reader) {
            if msg["method"] != "tools/call" {
                continue;
            }
            send(
                &mut writer,
                &json!({"jsonrpc": "2.0", "id": "later-1", "method": "roots/list"}),
            );
            let answer = next_from(&mut reader).unwrap_or_default();
            send(
                &mut writer,
                &reply(&msg["id"], json!({"roots": answer["result"]["roots"]})),
            );
        }
    });
    let roots = json!([{"uri": "file:///a-project", "name": "a-project"}]);
    let (mut agent, proxy) = proxy_for(proxy_side, PATIENT);
    agent.say(&call(1));
    let mut read = Vec::new();
    while let Some(msg) = agent.hear() {
        read.push(msg.clone());
        if msg["method"] == "roots/list" {
            agent.say(&json!({"jsonrpc": "2.0", "id": msg["id"],
                              "result": {"roots": roots}}));
        } else if msg["id"] == 1 {
            break;
        }
    }
    agent.done();
    proxy.join().expect("the proxy ends");
    spyc.join().expect("the stand-in ends");
    assert_eq!(
        read.iter().map(read_as).collect::<Vec<_>>(),
        ["roots/list", "reply 1"],
        "{read:#?}"
    );
    assert_eq!(
        read[1]["result"]["roots"], roots,
        "the agent's answer didn't reach the spyc while the call waited: {read:#?}"
    );
}

/// How many notifications the busy spyc below sends, one each
/// [`BUSY_EVERY`]: for far longer than the proxy's wait for the request
/// it never answers.
const BUSY_FOR: usize = 1_000;
const BUSY_EVERY: Duration = Duration::from_millis(20);

/// #1440: what passes both ways while a request waits doesn't lengthen its
/// wait. A spyc that never answers a request, however much else it and the
/// agent send meanwhile, is given up on at the request's wait: the agent
/// gets an error while the spyc is still sending.
#[test]
fn traffic_during_a_call_doesnt_extend_its_wait() {
    let (proxy_side, server_side) = UnixStream::pair().unwrap();
    let spyc = std::thread::spawn(move || {
        let mut writer = server_side.try_clone().expect("the stand-in's writer");
        let mut reader = io::BufReader::new(server_side);
        let _ = next_from(&mut reader);
        // What the agent sends meanwhile is read, so the proxy's writes go
        // through, until the proxy hangs up.
        std::thread::spawn(move || while next_from(&mut reader).is_some() {});
        let progress = json!({"jsonrpc": "2.0", "method": "notifications/message",
                              "params": {"level": "info", "data": "still here"}});
        for sent in 0..BUSY_FOR {
            if send_message(&mut writer, &progress.to_string()).is_err() {
                return sent;
            }
            std::thread::sleep(BUSY_EVERY);
        }
        BUSY_FOR
    });
    let (mut agent, proxy) = proxy_for(proxy_side, Duration::from_secs(1));
    agent.say(&json!({"jsonrpc": "2.0", "id": 1, "method": "ping"}));
    let mut answer = None;
    while let Some(msg) = agent.hear() {
        if msg["id"] == 1 {
            answer = Some(msg);
            break;
        }
        agent.say(&json!({"jsonrpc": "2.0", "method": "notifications/roots/list_changed"}));
    }
    agent.done();
    proxy.join().expect("the proxy ends");
    let sent = spyc.join().expect("the stand-in ends");
    let error = answer.as_ref().map(|a| &a["error"]);
    assert_eq!(
        error.map(|e| &e["code"]),
        Some(&json!(-32000)),
        "the agent got no error for the request the spyc never answered: {answer:#?}"
    );
    assert!(
        error
            .and_then(|e| e["message"].as_str())
            .is_some_and(|m| m.contains("did not respond")),
        "the proxy gave up on the spyc for another reason than its wait: {answer:#?}"
    );
    assert!(
        sent < BUSY_FOR,
        "the proxy waited out the spyc's {BUSY_FOR} notifications, so they lengthened its wait"
    );
}

/// #2076: a spyc that stops answering for longer than a call's wait, as one
/// stopped by `^z` or starved does, and then answers again. The wait ends
/// that call alone: the agent hears its outcome is unknown, the call reaches
/// the spyc once, its late reply never reaches the agent, and the agent's
/// next call is answered by the spyc.
#[test]
fn a_call_held_past_its_wait_ends_only_that_wait() {
    let (proxy_side, server_side) = UnixStream::pair().unwrap();
    let (resume, resumed) = mpsc::channel::<()>();
    let spyc = std::thread::spawn(move || {
        let mut writer = server_side.try_clone().expect("the stand-in's writer");
        let mut reader = io::BufReader::new(server_side);
        let mut heard = Vec::new();
        let mut stopped = true;
        while let Some(msg) = next_from(&mut reader) {
            heard.push(msg.clone());
            let Some(id) = msg.get("id") else {
                continue;
            };
            // Stopped at its first request until the test resumes it.
            if std::mem::take(&mut stopped) {
                let _ = resumed.recv_timeout(HANG_GUARD);
            }
            send(&mut writer, &reply(id, json!({"answers": id})));
        }
        heard
    });
    let (mut agent, proxy) = proxy_for(proxy_side, IO_TIMEOUT);
    agent.say(&json!({"jsonrpc": "2.0", "id": 1, "method": "ping"}));
    let held = agent.hear();
    let _ = resume.send(());
    agent.say(&call(2));
    let next = agent.hear();
    agent.done();
    let after = agent.hear();
    proxy.join().expect("the proxy ends");
    let heard = spyc.join().expect("the stand-in ends");
    let said = held
        .as_ref()
        .filter(|h| h["id"] == 1)
        .and_then(|h| h["error"]["message"].as_str())
        .unwrap_or_default();
    assert!(
        said.contains("whether the call took effect is unknown"),
        "premise: the held call's wait ran out: {held:#?}"
    );
    assert_eq!(
        next.as_ref().map(|n| (&n["id"], &n["result"]["answers"])),
        Some((&json!(2), &json!(2))),
        "the agent's next call wasn't answered by the spyc: {next:#?}"
    );
    assert!(
        after.is_none(),
        "the held call's late reply reached the agent: {after:#?}"
    );
    let pings = heard.iter().filter(|m| m["method"] == "ping").count();
    assert_eq!(
        pings, 1,
        "the held call reached the spyc {pings} times: {heard:#?}"
    );
}

/// A project's id, as the main loop below binds a connection to it.
const PROJECT: &str = "0192f0e4-7c3a-7b2e-9a51-5d6e7f809a1b";
/// The main loop's answer to a scope wait.
const CLEARED: &str = r#"{"outcome":"cleared","conflicts":[]}"#;

/// spyc's main loop, as this build's server reaches it: a scope wait
/// answered after `scope_wait`, anything else at once.
fn main_loop(scope_wait: Duration) -> mpsc::Sender<McpRequest> {
    let (tx, rx) = mpsc::channel::<McpRequest>();
    std::thread::spawn(move || {
        for McpRequest { command, reply, .. } in rx {
            let (message, delay) = match &command {
                McpCommand::Bind { .. } => (
                    json!({"pane": false, "project": PROJECT}).to_string(),
                    Duration::ZERO,
                ),
                McpCommand::WaitForScopeClear { .. } => (CLEARED.to_owned(), scope_wait),
                McpCommand::ListScopes => ("[]".to_owned(), Duration::ZERO),
                _ => ("ok".to_owned(), Duration::ZERO),
            };
            std::thread::spawn(move || {
                std::thread::sleep(delay);
                let _ = reply.send(McpResponse::Ok { message });
            });
        }
    });
    tx
}

fn call_tool(id: u64, name: &str, arguments: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "method": "tools/call",
           "params": {"name": name, "arguments": arguments}})
}

/// A connection to this build's own server, `tx`'s loop serving it, with
/// the directory its context file would be in.
fn this_builds_server(tx: mpsc::Sender<McpRequest>) -> (tempfile::TempDir, UnixStream) {
    let state = tempfile::tempdir().unwrap();
    let ctx_path = state.path().join("context.json");
    let (agent_side, server_side) = UnixStream::pair().unwrap();
    std::thread::spawn(move || {
        handle_socket_connection(server_side, &ctx_path, &tx).unwrap_or(());
    });
    (state, agent_side)
}

fn initialize() -> Value {
    json!({"jsonrpc": "2.0", "id": 0, "method": "initialize", "params": {}})
}

/// The agent's `messages` through the proxy, waiting at least `floor`, to
/// the server at `conn`: what the agent read.
fn through_the_proxy(conn: UnixStream, floor: Duration, messages: &[Value]) -> Vec<Value> {
    let stdin: String = messages.iter().map(|m| m.to_string() + "\n").collect();
    let mut stdout = Vec::new();
    let _ = crate::mcp::server::proxy_io(Cursor::new(stdin), &mut stdout, conn, None, None, floor);
    std::str::from_utf8(&stdout)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}

fn text_of(reply: &Value) -> Option<&str> {
    reply["result"]["content"][0]["text"].as_str()
}

/// What the agent read, each message cut short.
fn short(read: &[Value]) -> Vec<String> {
    read.iter()
        .map(|r| r.to_string().chars().take(240).collect())
        .collect()
}

/// #1440: the agent cancels a scope wait (Esc) and calls again. This build's
/// server reads nothing while the wait runs, so it reaches the cancel and the
/// next call only when the wait ends, past the next call's own wait: that
/// wait starts then, and the cancelled call's reply is dropped.
#[test]
fn a_call_after_a_cancelled_one_is_answered_once_this_builds_server_reaches_it() {
    let (_state, conn) = this_builds_server(main_loop(Duration::from_secs(13)));
    let read = through_the_proxy(
        conn,
        IO_TIMEOUT,
        &[
            initialize(),
            call_tool(
                1,
                "wait_for_scope_clear",
                json!({"paths": ["src/**"], "timeout_ms": 60_000}),
            ),
            json!({"jsonrpc": "2.0", "method": "notifications/cancelled",
                   "params": {"requestId": 1, "reason": "the user pressed Esc"}}),
            call_tool(2, "list_scopes", json!({})),
        ],
    );
    let two = read.iter().find(|r| r["id"] == 2);
    assert_eq!(
        two.and_then(text_of),
        Some("[]"),
        "the call after the cancelled one: {:?}",
        short(&read)
    );
    assert!(
        !read.iter().any(|r| r["id"] == 1),
        "the cancelled call's reply reached the agent: {:?}",
        short(&read)
    );
}

/// #1440: a request larger than a socket holds (here about 800 KB of paths;
/// a macOS socket holds about 8 KiB), sent while this build's server works on
/// a call and so reads nothing. The proxy's write waits on the server and
/// holds up nothing else, and the spyc isn't taken for gone: every request
/// is answered, the call in flight and the large one too. The server is
/// asked `initialize` before the proxy has the connection: through the proxy
/// its answer would have the least wait alone, 0.5 s here, which a loaded
/// machine can outrun (#2035). Each call has its tool's own budget, and the
/// least wait stays short, so a write held to it is seen to fail.
#[test]
fn a_large_request_mid_call_waits_on_the_server_and_every_request_is_answered() {
    let paths: Vec<String> = (0..20_000)
        .map(|i| format!("src/some/longish/dir/file_{i:05}.rs"))
        .collect();
    let (_state, mut conn) = this_builds_server(main_loop(Duration::from_secs(3)));
    send(&mut conn, &initialize());
    let mut reader = io::BufReader::new(conn.try_clone().expect("a copy of the connection"));
    let initialized = next_from(&mut reader).expect("the answer to initialize");
    let mut read = vec![initialized];
    read.extend(through_the_proxy(
        conn,
        Duration::from_millis(500),
        &[
            call_tool(
                1,
                "wait_for_scope_clear",
                json!({"paths": ["src/**"], "timeout_ms": 60_000}),
            ),
            call_tool(
                2,
                "register_scope",
                json!({"paths": paths, "intent": "editing"}),
            ),
        ],
    ));
    for id in 0..=2 {
        assert!(
            read.iter()
                .any(|r| r["id"] == id && r.get("result").is_some()),
            "request {id} wasn't answered: {:?}",
            short(&read)
        );
    }
    let one = read.iter().find(|r| r["id"] == 1);
    assert_eq!(one.and_then(text_of), Some(CLEARED), "{:?}", short(&read));
}

/// The agent's cancel of its request `id`, as Esc sends it.
fn cancel(id: u64) -> Value {
    json!({"jsonrpc": "2.0", "method": "notifications/cancelled",
           "params": {"requestId": id, "reason": "the user pressed Esc"}})
}

/// The key a stand-in spyc publishes its reply budgets under.
const BUDGETS: &str = "io.github.tripstack-corp.spyc/replyBudgetsMs";

/// A stand-in spyc's answer to `initialize`, publishing 1 s as every budget,
/// so the proxy waits 6 s (the budget and its 5 s margin) on each request.
fn initialized_with_short_budgets(id: &Value) -> Value {
    reply(
        id,
        json!({
            "protocolVersion": "2024-11-05",
            "capabilities": {"tools": {}},
            "serverInfo": {"name": "a later spyc", "version": "0"},
            "_meta": {BUDGETS: {"a_later_tool": 1_000, "default": 1_000}},
        }),
    )
}

/// How long the stand-in below takes over the request after the cancelled
/// call: past its own 6 s wait counted from the cancel, and within it counted
/// from the end of the cancelled call's 6 s.
const AFTER_THE_CANCELLED_WAIT: Duration = Duration::from_secs(9);

/// #1440: a spyc that never answers a cancelled call, and takes the next
/// request up only later. The cancelled call stays before the next request
/// until its own wait runs out, which ends nothing and answers the agent
/// nothing, and the next request's wait starts then, so its late answer
/// reaches the agent. Takes [`AFTER_THE_CANCELLED_WAIT`].
#[test]
fn a_cancelled_calls_wait_running_out_starts_the_next_ones_and_ends_nothing() {
    let (proxy_side, server_side) = UnixStream::pair().unwrap();
    let spyc = std::thread::spawn(move || {
        let mut writer = server_side.try_clone().expect("the stand-in's writer");
        let mut reader = io::BufReader::new(server_side);
        while let Some(msg) = next_from(&mut reader) {
            match msg["method"].as_str() {
                Some("initialize") => {
                    send(&mut writer, &initialized_with_short_budgets(&msg["id"]));
                }
                Some("ping") => {
                    std::thread::sleep(AFTER_THE_CANCELLED_WAIT);
                    send(&mut writer, &reply(&msg["id"], json!({})));
                }
                _ => {}
            }
        }
    });
    let (mut agent, proxy) = proxy_for(proxy_side, IO_TIMEOUT);
    agent.say(&json!({"jsonrpc": "2.0", "id": 0, "method": "initialize", "params": {}}));
    let initialized = agent.hear();
    agent.say(&call(1));
    agent.say(&cancel(1));
    agent.say(&json!({"jsonrpc": "2.0", "id": 2, "method": "ping"}));
    let heard = agent.hear();
    agent.done();
    let after = agent.hear();
    proxy.join().expect("the proxy ends");
    spyc.join().expect("the stand-in ends");
    assert_eq!(
        initialized.as_ref().map(|i| &i["id"]),
        Some(&json!(0)),
        "premise: initialize was answered: {initialized:#?}"
    );
    assert_eq!(
        heard
            .as_ref()
            .map(|h| (&h["id"], h.get("result").is_some())),
        Some((&json!(2), true)),
        "the request after the cancelled call wasn't answered: {heard:#?}"
    );
    assert!(
        after.is_none(),
        "the proxy said more once every request was answered: {after:#?}"
    );
}

/// #1440: a spyc that answers a call the agent cancelled only after it has
/// answered the request after it. That late reply is dropped: the agent
/// reads no reply to the cancelled call, and each later request gets its own.
#[test]
fn a_cancelled_calls_reply_after_the_next_answer_is_dropped() {
    let (proxy_side, server_side) = UnixStream::pair().unwrap();
    let spyc = std::thread::spawn(move || {
        let mut writer = server_side.try_clone().expect("the stand-in's writer");
        let mut reader = io::BufReader::new(server_side);
        let mut cancelled = None;
        while let Some(msg) = next_from(&mut reader) {
            match msg["method"].as_str() {
                Some("tools/call") => cancelled = Some(msg["id"].clone()),
                Some("ping") => {
                    let answer = reply(&msg["id"], json!({"answers": msg["id"]}));
                    send(&mut writer, &answer);
                    if let Some(late) = cancelled.take() {
                        send(&mut writer, &reply(&late, json!({"late": true})));
                    }
                }
                Some(_) if msg.get("id").is_some() => {
                    send(&mut writer, &reply(&msg["id"], json!({})));
                }
                _ => {}
            }
        }
    });
    let ping = |id: u64| json!({"jsonrpc": "2.0", "id": id, "method": "ping"});
    let (mut agent, proxy) = proxy_for(proxy_side, PATIENT);
    agent.say(&call(1));
    agent.say(&cancel(1));
    agent.say(&ping(2));
    let mut read = Vec::new();
    while let Some(msg) = agent.hear() {
        read.push(msg.clone());
        if msg["id"] == 2 {
            agent.say(&ping(3));
        } else if msg["id"] == 3 {
            break;
        }
    }
    agent.done();
    proxy.join().expect("the proxy ends");
    spyc.join().expect("the stand-in ends");
    assert_eq!(
        read.iter().map(read_as).collect::<Vec<_>>(),
        ["reply 2", "reply 3"],
        "{read:#?}"
    );
    assert_eq!(read[1]["result"]["answers"], 3, "{read:#?}");
}

/// #1440: the spyc sends a burst while a request waits, faster than the agent
/// reads it. The request's wait still runs out on time: what is queued for the
/// agent doesn't lengthen it.
#[test]
fn a_backlog_of_the_spycs_messages_doesnt_extend_a_wait() {
    const BURST: usize = 300;
    let (proxy_side, server_side) = UnixStream::pair().unwrap();
    let spyc = std::thread::spawn(move || {
        let mut writer = server_side.try_clone().expect("the stand-in's writer");
        let mut reader = io::BufReader::new(server_side);
        let _ = next_from(&mut reader);
        let progress = json!({"jsonrpc": "2.0", "method": "notifications/message",
                              "params": {"level": "info", "data": "x".repeat(8_000)}})
        .to_string();
        for _ in 0..BURST {
            if send_message(&mut writer, &progress).is_err() {
                return;
            }
        }
        while next_from(&mut reader).is_some() {}
    });
    let (mut agent, proxy) = proxy_for(proxy_side, Duration::from_millis(500));
    agent.say(&json!({"jsonrpc": "2.0", "id": 1, "method": "ping"}));
    let mut before = 0;
    let mut answer = None;
    while let Some(msg) = agent.hear() {
        if msg["id"] == 1 {
            answer = Some(msg);
            break;
        }
        before += 1;
        std::thread::sleep(Duration::from_millis(10));
    }
    agent.done();
    // A wait that runs out ends no proxy (#2076): it passes on the rest of
    // the burst before it reads that the agent's input ended.
    while agent.hear().is_some() {}
    proxy.join().expect("the proxy ends");
    spyc.join().expect("the stand-in ends");
    let said = answer
        .as_ref()
        .and_then(|a| a["error"]["message"].as_str())
        .unwrap_or_default();
    assert!(said.contains("did not respond"), "{answer:#?}");
    assert!(
        before < BURST / 2,
        "the agent read {before} of the spyc's {BURST} messages before the error for a 0.5 s wait: the backlog lengthened the wait"
    );
}

/// A cancelled request at the head, and a burst from the spyc faster than the
/// agent reads it: the cancelled one's wait still runs out on time, so the
/// next request's wait starts, and runs out, on time.
#[test]
fn a_backlog_doesnt_lengthen_a_cancelled_requests_hold() {
    const BURST: usize = 300;
    let (proxy_side, server_side) = UnixStream::pair().unwrap();
    let spyc = std::thread::spawn(move || {
        let mut writer = server_side.try_clone().expect("the stand-in's writer");
        let mut reader = io::BufReader::new(server_side);
        // The request, its cancel and the next request: the proxy handles
        // what it reads in turn, so it has all three before the burst (#2035).
        let heard: Vec<Value> = (0..3).map_while(|_| next_from(&mut reader)).collect();
        let progress = json!({"jsonrpc": "2.0", "method": "notifications/message",
                              "params": {"level": "info", "data": "x".repeat(8_000)}})
        .to_string();
        for _ in 0..BURST {
            if send_message(&mut writer, &progress).is_err() {
                return heard;
            }
        }
        while next_from(&mut reader).is_some() {}
        heard
    });
    let (mut agent, proxy) = proxy_for(proxy_side, Duration::from_millis(300));
    agent.say(&json!({"jsonrpc": "2.0", "id": 1, "method": "ping"}));
    agent.say(&cancel(1));
    agent.say(&json!({"jsonrpc": "2.0", "id": 2, "method": "ping"}));
    let mut before = 0;
    let mut answer = None;
    while let Some(msg) = agent.hear() {
        if msg["id"] == 2 {
            answer = Some(msg);
            break;
        }
        before += 1;
        std::thread::sleep(Duration::from_millis(10));
    }
    agent.done();
    // A wait that runs out ends no proxy (#2076): it passes on the rest of
    // the burst before it reads that the agent's input ended.
    while agent.hear().is_some() {}
    proxy.join().expect("the proxy ends");
    let heard = spyc.join().expect("the stand-in ends");
    assert_eq!(
        heard
            .iter()
            .map(|m| m["method"].as_str())
            .collect::<Vec<_>>(),
        [Some("ping"), Some("notifications/cancelled"), Some("ping")],
        "premise: the proxy had the cancel and the next request before the burst"
    );
    let said = answer
        .as_ref()
        .and_then(|a| a["error"]["message"].as_str())
        .unwrap_or_default();
    assert!(said.contains("did not respond"), "{answer:#?}");
    assert!(
        before < BURST / 2,
        "the agent read {before} of the spyc's {BURST} messages before the error for two 0.3 s waits: the backlog lengthened the cancelled request's hold"
    );
}

/// A proxy that starts with no spyc on its pane and finds one at a later
/// request (#2066) has told it all the agent said that binds the session, and
/// passes on each notice from then: an agent's cancel reaches the spyc.
#[test]
fn a_spyc_found_late_hears_the_session_opened_and_each_notice_after() {
    use crate::mcp::proxy::{Alone, Start, proxy_from};
    let (proxy_side, server_side) = UnixStream::pair().unwrap();
    let later = later_spyc(server_side);
    let looks = std::cell::RefCell::new(vec![Some(proxy_side), None]);
    let none = crate::mcp::pane_spyc::Unfound::NoSpyc;
    let look = || looks.borrow_mut().pop().flatten().ok_or(none);
    let dir = tempfile::tempdir().unwrap();
    let alone = Alone {
        look: &look,
        last: None,
        context: &dir.path().join("context.json"),
    };
    let stdin = [
        json!({"jsonrpc": "2.0", "id": 0, "method": "initialize", "params": {}}),
        json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
        json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}),
        json!({"jsonrpc": "2.0", "method": "notifications/cancelled",
            "params": {"requestId": 7}}),
        json!({"jsonrpc": "2.0", "id": 2, "method": "ping"}),
    ]
    .map(|m| m.to_string() + "\n")
    .concat();
    let mut stdout = Vec::new();
    let start = Start::Alone(alone);
    let ids = (None, None, None);
    proxy_from(
        Cursor::new(stdin),
        &mut stdout,
        start,
        ids,
        PROXY_IO_TIMEOUT,
    )
    .unwrap();
    let heard = later.join().expect("the stand-in ends");
    assert_eq!(
        heard.iter().map(|m| &m["method"]).collect::<Vec<_>>(),
        [
            "initialize",
            "notifications/initialized",
            "tools/list",
            "notifications/cancelled",
            "ping"
        ]
    );
}
