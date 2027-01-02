//! #2076: a call whose wait runs out is let go alone. The spyc answers in
//! turn, and a late answer, a null-id one included, never answers a call made
//! after it; a spyc that stays wedged has each call given up on in turn.

use std::io::{BufRead as _, Write as _};
use std::os::unix::net::UnixStream;
use std::sync::mpsc;
use std::time::Duration;

use super::*;
use spyc_jar::awaited::Awaited;

/// The most a stand-in spyc or agent here waits for a message.
const HANG_GUARD: Duration = Duration::from_secs(30);

struct Agent {
    writer: UnixStream,
    reader: io::BufReader<UnixStream>,
}

impl Agent {
    fn say_raw(&mut self, line: &str) {
        let _ = writeln!(self.writer, "{line}");
    }

    fn say(&mut self, msg: &Value) {
        self.say_raw(&msg.to_string());
    }

    fn hear(&mut self) -> Option<Value> {
        let mut line = String::new();
        match self.reader.read_line(&mut line) {
            Ok(0) | Err(_) => None,
            Ok(_) => serde_json::from_str(&line).ok(),
        }
    }

    fn done(&self) {
        let _ = self.writer.shutdown(std::net::Shutdown::Write);
    }
}

fn proxy_for(spyc: UnixStream, floor: Duration) -> (Agent, std::thread::JoinHandle<()>) {
    let (agent_end, proxy_end) = UnixStream::pair().unwrap();
    let stdin = io::BufReader::new(Awaited(proxy_end.try_clone().unwrap()));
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

/// A stand-in spyc. It reads what the proxy sends as it comes, telling each
/// message to `seen`, and answers in turn as spyc's dispatch does: a message
/// that isn't JSON with a null-id parse error, a request with its id, its
/// method and how many messages it had heard. Its answers stop at the first
/// message until `resumed`, as a spyc stopped by `^z` does. What it heard.
fn stand_in(
    conn: UnixStream,
    seen: mpsc::Sender<String>,
    resumed: mpsc::Receiver<()>,
) -> std::thread::JoinHandle<Vec<String>> {
    stand_in_of(conn, seen, resumed, false)
}

/// [`stand_in`], answering the agent's responses too when `older`, as a spyc
/// from before #2128 does: "Method not found", with the response's id.
fn stand_in_of(
    conn: UnixStream,
    seen: mpsc::Sender<String>,
    resumed: mpsc::Receiver<()>,
    older: bool,
) -> std::thread::JoinHandle<Vec<String>> {
    let mut writer = conn.try_clone().expect("the stand-in's writer");
    let (heard_tx, heard_rx) = mpsc::channel::<String>();
    std::thread::spawn(move || {
        let mut reader = io::BufReader::new(conn);
        let _ = reader.get_ref().set_read_timeout(Some(HANG_GUARD));
        while let Ok(msg) = read_lsp_message(&mut reader) {
            let _ = seen.send(msg.clone());
            if heard_tx.send(msg).is_err() {
                return;
            }
        }
    });
    std::thread::spawn(move || {
        let mut heard: Vec<String> = Vec::new();
        for msg in heard_rx {
            heard.push(msg.clone());
            if heard.len() == 1 {
                // Held past any test's run here: only the test resumes it.
                let _ = resumed.recv_timeout(HANG_GUARD * 10);
            }
            let answer = match serde_json::from_str::<Value>(&msg) {
                Err(_) => json!({"jsonrpc": "2.0", "id": null,
                                 "error": {"code": -32700, "message": "Parse error"}}),
                Ok(m) => match (m.get("id"), m.get("method")) {
                    (Some(id), Some(method)) => {
                        json!({"jsonrpc": "2.0", "id": id,
                               "result": {"answers": id, "method": method, "heard": heard.len()}})
                    }
                    (Some(id), None) if older => {
                        json!({"jsonrpc": "2.0", "id": id,
                               "error": {"code": -32601, "message": "Method not found: "}})
                    }
                    _ => continue,
                },
            };
            let _ = send_message(&mut writer, &answer.to_string());
        }
        heard
    })
}

fn call(id: u64) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "method": "tools/call",
           "params": {"name": "a_later_tool", "arguments": {}}})
}

fn ping(id: u64) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "method": "ping"})
}

/// Whether `heard` is the proxy giving up on a call whose wait ran out.
fn timed_out(heard: Option<&Value>) -> bool {
    heard
        .and_then(|h| h["error"]["message"].as_str())
        .is_some_and(|m| m.contains("did not respond to this call within its wait"))
}

/// Wait until the stand-in has read a message holding `needle`: the proxy
/// sends a request on only once it waits on it. The stand-in's read timeout
/// bounds the wait.
fn wait_seen(seen: &mpsc::Receiver<String>, needle: &str) {
    while let Ok(msg) = seen.recv() {
        if msg.contains(needle) {
            return;
        }
    }
    panic!("the stand-in stopped reading before it heard {needle}");
}

/// A ping and then `held`, a line the spyc answers with a null id, each held
/// past its wait by a stopped spyc, with the agent's next call made while the
/// spyc is still stopped. Resumed, the spyc answers the ping and `held` late,
/// in turn, then the call. The call must get its own answer, and a line after
/// it that isn't JSON its own parse error: only a null-id answer settles what
/// a line let go is owed, once for each.
fn a_late_null_id_answer_never_answers_a_later_call(held: &str) {
    let (proxy_side, server_side) = UnixStream::pair().unwrap();
    let (seen_tx, seen) = mpsc::channel();
    let (resume, resumed) = mpsc::channel();
    let spyc = stand_in(server_side, seen_tx, resumed);
    let (mut agent, proxy) = proxy_for(proxy_side, Duration::from_secs(1));
    agent.say(&ping(1));
    let ping_given_up = agent.hear();
    assert!(
        timed_out(ping_given_up.as_ref()) && ping_given_up.as_ref().is_some_and(|p| p["id"] == 1),
        "premise: the ping's wait ran out: {ping_given_up:#?}"
    );
    agent.say_raw(held);
    let given_up = agent.hear();
    assert!(
        timed_out(given_up.as_ref()),
        "premise: the wait on {held} ran out: {given_up:#?}"
    );
    agent.say(&call(2));
    wait_seen(&seen, "\"id\":2");
    let _ = resume.send(());
    let next = agent.hear();
    agent.say_raw("a later line that is not JSON");
    let parse_error = agent.hear();
    agent.done();
    let after = agent.hear();
    proxy.join().expect("the proxy ends");
    let heard = spyc.join().expect("the stand-in ends");
    assert_eq!(
        next.as_ref().map(|n| (&n["id"], &n["result"]["answers"])),
        Some((&json!(2), &json!(2))),
        "call 2 got another message's answer: {next:#?}; after it: {parse_error:#?}; the spyc heard {heard:#?}"
    );
    assert_eq!(
        parse_error
            .as_ref()
            .map(|e| (&e["id"], &e["error"]["code"])),
        Some((&Value::Null, &json!(-32700))),
        "the later line didn't get its own parse error: {parse_error:#?}"
    );
    assert!(
        after.is_none(),
        "a late answer reached the agent: {after:#?}"
    );
}

#[test]
fn a_late_parse_error_never_answers_a_later_call() {
    a_late_null_id_answer_never_answers_a_later_call("this line is not JSON");
}

#[test]
fn a_late_answer_to_a_null_id_never_answers_a_later_call() {
    a_late_null_id_answer_never_answers_a_later_call(
        &json!({"jsonrpc": "2.0", "id": null, "method": "ping"}).to_string(),
    );
}

/// A ping held past its wait and answered late: only a request with a null
/// id, or a line that didn't parse, owes a null-id answer, so a line after it
/// that isn't JSON gets its own parse error.
#[test]
fn a_late_answer_with_an_id_leaves_the_next_parse_error_to_its_line() {
    let (proxy_side, server_side) = UnixStream::pair().unwrap();
    let (seen_tx, _seen) = mpsc::channel();
    let (resume, resumed) = mpsc::channel();
    let spyc = stand_in(server_side, seen_tx, resumed);
    let (mut agent, proxy) = proxy_for(proxy_side, Duration::from_secs(1));
    agent.say(&ping(1));
    let given_up = agent.hear();
    assert!(
        timed_out(given_up.as_ref()),
        "premise: the ping's wait ran out: {given_up:#?}"
    );
    let _ = resume.send(());
    agent.say_raw("this line is not JSON");
    let parse_error = agent.hear();
    agent.done();
    let after = agent.hear();
    proxy.join().expect("the proxy ends");
    let heard = spyc.join().expect("the stand-in ends");
    assert_eq!(
        parse_error
            .as_ref()
            .map(|e| (&e["id"], &e["error"]["code"])),
        Some((&Value::Null, &json!(-32700))),
        "the line didn't get its own parse error: {parse_error:#?}; the spyc heard {heard:#?}"
    );
    assert!(
        after.is_none(),
        "a late answer reached the agent: {after:#?}"
    );
}

/// A spyc that stays wedged while the agent makes call after call: each wait
/// runs out in turn, three sent at once among them, and each call given up on
/// is answered with its own id. Once the spyc answers again, every late answer
/// is dropped, the next call gets its own, and the spyc heard each call once.
#[test]
fn each_call_a_wedged_spyc_holds_is_given_up_on_in_turn() {
    const CALLS: u64 = 500;
    let (proxy_side, server_side) = UnixStream::pair().unwrap();
    let (seen_tx, _seen) = mpsc::channel();
    let (resume, resumed) = mpsc::channel();
    let spyc = stand_in(server_side, seen_tx, resumed);
    let (mut agent, proxy) = proxy_for(proxy_side, Duration::from_millis(20));
    for id in 1..=3 {
        agent.say(&ping(id));
    }
    for id in 1..=3 {
        let heard = agent.hear();
        assert!(
            timed_out(heard.as_ref()) && heard.as_ref().is_some_and(|h| h["id"] == id),
            "ping {id} of three sent at once: {heard:#?}"
        );
    }
    for id in 4..=CALLS {
        agent.say(&ping(id));
        let heard = agent.hear();
        assert!(
            timed_out(heard.as_ref()) && heard.as_ref().is_some_and(|h| h["id"] == id),
            "ping {id}: {heard:#?}"
        );
    }
    let _ = resume.send(());
    agent.say(&call(CALLS + 1));
    let next = agent.hear();
    agent.done();
    let after = agent.hear();
    proxy.join().expect("the proxy ends");
    let heard = spyc.join().expect("the stand-in ends");
    assert_eq!(
        next.as_ref().map(|n| (&n["id"], &n["result"]["answers"])),
        Some((&json!(CALLS + 1), &json!(CALLS + 1))),
        "the call after the wedge: {next:#?}; after it: {after:#?}"
    );
    assert!(
        after.is_none(),
        "a late answer reached the agent: {after:#?}"
    );
    assert_eq!(
        heard.len() as u64,
        CALLS + 1,
        "a call was sent again or lost"
    );
}

/// A null-id ping the agent cancels, then given up on: the spyc answers it
/// all the same, so it is owed like any null-id request let go, and its late
/// answer never answers the agent's next call.
#[test]
fn a_cancelled_null_id_request_let_go_is_owed_its_late_answer_too() {
    let (proxy_side, server_side) = UnixStream::pair().unwrap();
    let (seen_tx, seen) = mpsc::channel();
    let (resume, resumed) = mpsc::channel();
    let spyc = stand_in(server_side, seen_tx, resumed);
    let (mut agent, proxy) = proxy_for(proxy_side, Duration::from_secs(1));
    agent.say(&ping(1));
    assert!(
        timed_out(agent.hear().as_ref()),
        "premise: the ping's wait ran out"
    );
    agent.say(&json!({"jsonrpc": "2.0", "id": null, "method": "ping"}));
    agent.say(
        &json!({"jsonrpc": "2.0", "method": "notifications/cancelled",
                      "params": {"requestId": null}}),
    );
    // Ping 3's wait starts only once the cancelled ping's has run out.
    agent.say(&ping(3));
    let third = agent.hear();
    assert!(
        timed_out(third.as_ref()) && third.as_ref().is_some_and(|h| h["id"] == 3),
        "premise: ping 3 given up on, after the cancelled one: {third:#?}"
    );
    agent.say(&ping(4));
    wait_seen(&seen, "\"id\":4");
    let _ = resume.send(());
    let next = agent.hear();
    agent.done();
    let after = agent.hear();
    proxy.join().expect("the proxy ends");
    let heard = spyc.join().expect("the stand-in ends");
    assert_eq!(
        next.as_ref().map(|n| (&n["id"], &n["result"]["answers"])),
        Some((&json!(4), &json!(4))),
        "ping 4 got another message's answer: {next:#?}; after it: {after:#?}; the spyc heard {heard:#?}"
    );
    assert!(
        after.is_none(),
        "a late answer reached the agent: {after:#?}"
    );
}

/// #2128: a spyc from before it answers a response the agent sends with a
/// null-id error. Sent while a call is held, that error never answers the
/// call after it: a null-id reply answers only a request with a null id, or
/// a line that didn't parse, and is dropped when none waits.
#[test]
fn an_older_spycs_null_id_answer_to_a_response_never_answers_a_waiting_call() {
    let (proxy_side, server_side) = UnixStream::pair().unwrap();
    let (seen_tx, seen) = mpsc::channel();
    let (resume, resumed) = mpsc::channel();
    let spyc = stand_in_of(server_side, seen_tx, resumed, true);
    let (mut agent, proxy) = proxy_for(proxy_side, HANG_GUARD);
    agent.say(&ping(1));
    agent.say(&json!({"jsonrpc": "2.0", "id": null, "result": {}}));
    agent.say(&ping(2));
    wait_seen(&seen, "\"id\":2");
    let _ = resume.send(());
    let first = agent.hear();
    let second = agent.hear();
    agent.done();
    let after = agent.hear();
    proxy.join().expect("the proxy ends");
    let heard = spyc.join().expect("the stand-in ends");
    let answers = |h: &Option<Value>| {
        h.as_ref()
            .map(|h| (h["id"].clone(), h["result"]["answers"].clone()))
    };
    assert_eq!(
        [answers(&first), answers(&second)],
        [Some((json!(1), json!(1))), Some((json!(2), json!(2)))],
        "each ping didn't get its own answer: {first:#?} then {second:#?}; after: {after:#?}; the spyc heard {heard:#?}"
    );
    assert!(
        after.is_none(),
        "the null-id answer reached the agent: {after:#?}"
    );
}
