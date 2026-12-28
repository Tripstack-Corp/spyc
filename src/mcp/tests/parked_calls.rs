//! A call that waits in the loop (`wait_for_scope_clear`) doesn't stop its
//! connection being read (#817): other calls are answered meanwhile, a cancel
//! or the connection's end ends it, and the loop is told so.

use std::io::{BufReader, Read as _};
use std::os::unix::net::UnixStream;
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::Duration;

use super::*;
use crate::mcp::protocol::PANE_ID_META;
use crate::mcp_cmd::{McpRequest, McpResponse};

/// How long a test reads before it counts the server as stuck: a hang guard,
/// never a verdict.
const HANG_GUARD: Duration = Duration::from_secs(10);

/// A project id the stand-in loop binds to.
const PROJECT: &str = "0192f0e4-7c3a-7b2e-9a51-3c1d2e4f5a6b";

/// A stand-in loop that answers each command at once but a scope wait, whose
/// reply it hands the test to send, or drop, when it likes.
struct Loop {
    waits: Receiver<Sender<McpResponse>>,
    /// Each other command, as `Debug` writes it.
    heard: Receiver<String>,
}

impl Loop {
    fn new() -> (Sender<McpRequest>, Self) {
        let (tx, rx) = mpsc::channel::<McpRequest>();
        let (waits_tx, waits) = mpsc::channel();
        let (heard_tx, heard) = mpsc::channel();
        std::thread::spawn(move || {
            for McpRequest { command, reply, .. } in rx {
                let message = match &command {
                    McpCommand::WaitForScopeClear { .. } => {
                        let _ = waits_tx.send(reply);
                        continue;
                    }
                    McpCommand::Bind { .. } => {
                        json!({"pane": true, "project": PROJECT}).to_string()
                    }
                    McpCommand::ListScopes => "[]".to_string(),
                    _ => "{}".to_string(),
                };
                let _ = heard_tx.send(format!("{command:?}"));
                let _ = reply.send(McpResponse::Ok { message });
            }
        });
        (tx, Self { waits, heard })
    }

    /// The reply of the next wait to reach the loop.
    fn wait(&self) -> Sender<McpResponse> {
        coming(&self.waits, "a wait to reach the loop")
    }

    /// Return once the loop hears a command of `kind`.
    fn hears(&self, kind: &str) {
        let what = format!("the loop to hear {kind}");
        while !coming(&self.heard, &what).starts_with(kind) {}
    }
}

/// The next of `rx`, however long it takes.
fn coming<T>(rx: &Receiver<T>, what: &str) -> T {
    let mut next = None;
    crate::patience::until(what, Duration::from_millis(5), || {
        next = rx.try_recv().ok();
        next.is_some()
    });
    next.expect("it came")
}

/// The agent's end of one connection to the server.
struct Client {
    reader: BufReader<UnixStream>,
    writer: UnixStream,
}

impl Client {
    /// A connection served by `handle_socket_connection`, bound to `pane`.
    fn bound_to(pane: &str, tx: Sender<McpRequest>) -> Self {
        Self::served_by(pane, move |server| {
            let _ = handle_socket_connection(server, Path::new("/tmp"), &tx);
        })
    }

    fn served_by(pane: &str, serve: impl FnOnce(UnixStream) + Send + 'static) -> Self {
        let (client, server) = UnixStream::pair().expect("a socket pair");
        std::thread::spawn(move || serve(server));
        client
            .set_read_timeout(Some(HANG_GUARD))
            .expect("a read timeout");
        let mut this = Self {
            reader: BufReader::new(client.try_clone().expect("a second handle")),
            writer: client,
        };
        this.send(&json!({"jsonrpc": "2.0", "id": 0, "method": "initialize",
                          "params": {"_meta": {PANE_ID_META: pane}}}));
        let answer = this.next().expect("initialize got no answer");
        assert!(answer["result"].is_object(), "{answer}");
        this
    }

    fn send(&mut self, msg: &Value) {
        send_message(&mut self.writer, &msg.to_string()).expect("the message is sent");
    }

    /// The server's next message, or `None` once it has closed the
    /// connection.
    fn next(&mut self) -> Option<Value> {
        match read_lsp_message(&mut self.reader) {
            Ok(msg) => Some(serde_json::from_str(&msg).expect("the server sends JSON")),
            // Linux resets a connection its server closed with a message of
            // the client's unread.
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::UnexpectedEof | io::ErrorKind::ConnectionReset
                ) =>
            {
                None
            }
            Err(e) => panic!("no message from the server: {e}"),
        }
    }

    /// Everything the server still sends once the client says no more.
    fn rest(mut self) -> Vec<Value> {
        let _ = self.writer.shutdown(std::net::Shutdown::Write);
        std::iter::from_fn(|| self.next()).collect()
    }
}

fn call(id: u64, name: &str, arguments: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "method": "tools/call",
           "params": {"name": name, "arguments": arguments}})
}

fn wait(id: u64) -> Value {
    let args = json!({"paths": ["src/a.rs"], "timeout_ms": 600_000});
    call(id, "wait_for_scope_clear", args)
}

fn list_scopes(id: u64) -> Value {
    call(id, "list_scopes", json!({}))
}

fn cancel(id: u64) -> Value {
    json!({"jsonrpc": "2.0", "method": "notifications/cancelled",
           "params": {"requestId": id, "reason": "the user pressed Esc"}})
}

fn text(answer: &Value) -> &str {
    answer["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or_else(|| panic!("no tool's text: {answer}"))
}

fn cleared() -> McpResponse {
    McpResponse::Ok {
        message: "cleared".into(),
    }
}

/// Brings its pane back when dropped, so a test that fails leaves no pane
/// marked moved.
struct ComesBack(&'static str);

impl Drop for ComesBack {
    fn drop(&mut self) {
        crate::mcp::panes_returned(&[self.0.to_string()]);
    }
}

/// Another call is answered while one waits, and the wait's own answer still
/// comes, by its id.
#[test]
fn another_call_is_answered_while_one_waits() {
    let (tx, spyc) = Loop::new();
    let mut client = Client::bound_to("parked-817-other", tx);
    client.send(&wait(1));
    let reply = spyc.wait();
    client.send(&list_scopes(2));
    let other = client.next().expect("the other call's answer");
    assert_eq!((&other["id"], text(&other)), (&json!(2), "[]"));
    reply.send(cleared()).expect("the wait is still heard");
    let waited = client.next().expect("the wait's answer");
    assert_eq!((&waited["id"], text(&waited)), (&json!(1), "cleared"));
}

/// A cancel ends the wait it names and no other, and the loop is told. The
/// cancel has won the race here: the loop's answer comes after it, held until
/// the loop has heard, and is written to nobody.
#[test]
fn a_cancel_before_the_answer_ends_the_wait_and_nothing_is_written() {
    let (tx, spyc) = Loop::new();
    let mut client = Client::bound_to("parked-817-cancel", tx);
    client.send(&wait(1));
    let cancelled = spyc.wait();
    client.send(&wait(2));
    let other = spyc.wait();
    client.send(&cancel(1));
    spyc.hears("WaitEnded");
    let _ = cancelled.send(cleared());
    other.send(cleared()).expect("the other wait goes on");
    let answer = client.next().expect("the other wait's answer");
    assert_eq!(answer["id"], 2, "{answer}");
    client.send(&list_scopes(3));
    let next = client.next().expect("the next call's answer");
    assert_eq!(next["id"], 3, "{next}");
    let rest = client.rest();
    assert!(rest.is_empty(), "the cancelled call was answered: {rest:?}");
}

/// The answer has won the race here: its write has begun, and is held, as it
/// is longer than the socket takes and the client reads only its first byte.
/// The cancel that comes then does nothing. The answer arrives whole, with no
/// other message's bytes in it, and the call after the cancel is answered
/// after it.
#[test]
fn a_cancel_after_the_answer_began_leaves_it_whole() {
    let (tx, spyc) = Loop::new();
    let mut client = Client::bound_to("parked-817-answered", tx);
    client.send(&wait(1));
    let long = "x".repeat(4 * 1024 * 1024);
    let message = long.clone();
    spyc.wait()
        .send(McpResponse::Ok { message })
        .expect("the wait is heard");
    let mut first = [0; 1];
    let mut raw = client.writer.try_clone().expect("a third handle");
    raw.read_exact(&mut first).expect("the answer's first byte");
    client.send(&cancel(1));
    client.send(&list_scopes(2));
    let joined = io::Read::chain(&first[..], raw);
    let mut reader = BufReader::new(joined);
    let mut read = || -> Value {
        let msg = read_lsp_message(&mut reader).expect("a whole message");
        serde_json::from_str(&msg).expect("the server sends JSON")
    };
    let answer = read();
    assert_eq!(answer["id"], 1);
    assert_eq!(text(&answer).len(), long.len(), "the answer was cut");
    let next = read();
    assert_eq!((&next["id"], text(&next)), (&json!(2), "[]"));
    let ended = spyc.heard.try_iter().find(|c| c.starts_with("WaitEnded"));
    assert_eq!(ended, None, "a wait that was answered ended again");
}

/// The connection's end ends its waits, each of which the loop is told.
#[test]
fn a_closed_connection_ends_its_waits() {
    let (tx, spyc) = Loop::new();
    let mut client = Client::bound_to("parked-817-closed", tx);
    client.send(&wait(1));
    let _first = spyc.wait();
    client.send(&wait(2));
    let _second = spyc.wait();
    drop(client);
    spyc.hears("WaitEnded");
    spyc.hears("WaitEnded");
    spyc.hears("ConnectionClosed");
}

/// Eight calls may wait on one connection. The ninth is refused with why, the
/// eight wait on, and one that ends makes room.
#[test]
fn the_ninth_wait_on_a_connection_is_refused_with_why() {
    let (tx, spyc) = Loop::new();
    let mut client = Client::bound_to("parked-817-ninth", tx);
    let mut replies = Vec::new();
    for id in 1..=8 {
        client.send(&wait(id));
        replies.push(spyc.wait());
    }
    client.send(&wait(9));
    let refused = client.next().expect("the ninth call's answer");
    assert_eq!(refused["id"], 9, "{refused}");
    assert_eq!(refused["result"]["isError"], true, "{refused}");
    let why = text(&refused);
    assert!(why.contains("not run") && why.contains('8'), "{why}");
    let first = replies.remove(0);
    first.send(cleared()).expect("the first waits on");
    assert_eq!(client.next().expect("the first's answer")["id"], 1);
    client.send(&wait(10));
    let _tenth = spyc.wait();
}

/// #2107: a pane moves while a call of its waits, and the agent calls again.
/// Neither call has done anything here, so each is answered "not run" by its
/// own id and the connection closes: the proxy sends both on.
#[test]
fn a_moved_panes_waiting_call_is_answered_not_run_as_its_connection_closes() {
    let pane = "parked-817-moved";
    let _back = ComesBack(pane);
    let (tx, spyc) = Loop::new();
    let mut client = Client::bound_to(pane, tx);
    client.send(&wait(1));
    let _held = spyc.wait();
    crate::mcp::panes_moved([pane.to_string()]);
    client.send(&list_scopes(2));
    let mut ids = Vec::new();
    while let Some(answer) = client.next() {
        assert_eq!(answer["error"]["code"], -31001, "{answer}");
        assert_eq!(answer["error"]["data"]["spyc/notRun"], true, "{answer}");
        ids.push(answer["id"].as_u64());
    }
    ids.sort_unstable();
    assert_eq!(ids, [Some(1), Some(2)]);
    spyc.hears("WaitEnded");
}

/// A cancel of a moved pane's wait is still a cancel: the wait gets no answer,
/// "not run" or other, and the connection closes.
#[test]
fn a_moved_panes_cancelled_wait_gets_no_answer() {
    let pane = "parked-817-moved-cancel";
    let _back = ComesBack(pane);
    let (tx, spyc) = Loop::new();
    let mut client = Client::bound_to(pane, tx);
    client.send(&wait(1));
    let _held = spyc.wait();
    crate::mcp::panes_moved([pane.to_string()]);
    client.send(&cancel(1));
    let answer = client.next();
    assert_eq!(answer, None, "the cancelled wait was answered");
    spyc.hears("WaitEnded");
}

/// With no thread to be had for it, a wait is refused with why and never
/// reaches the loop, and the connection goes on.
#[test]
fn a_wait_with_no_thread_to_be_had_is_refused() {
    let (tx, spyc) = Loop::new();
    let mut client = Client::served_by("parked-817-thread", move |server| {
        crate::threads::with_no_threads(|| {
            let _ = handle_socket_connection(server, Path::new("/tmp"), &tx);
        });
    });
    client.send(&wait(1));
    let refused = client.next().expect("the wait's answer");
    assert_eq!(refused["result"]["isError"], true, "{refused}");
    assert!(text(&refused).contains("no thread"), "{refused}");
    client.send(&list_scopes(2));
    assert_eq!(client.next().expect("the next call's answer")["id"], 2);
    assert!(spyc.waits.try_recv().is_err(), "the loop was asked");
}

/// A cancel gives its call's place back at once, but the call's thread stays
/// until the loop hears. So an agent that waits and cancels over and over,
/// while the loop is busy, is refused in time, and is served again once the
/// loop has let the cancelled calls go.
#[test]
fn cancelled_waits_hold_no_more_than_a_few_threads() {
    let (tx, spyc) = Loop::new();
    let mut client = Client::bound_to("parked-817-threads", tx);
    for id in 1..=24 {
        client.send(&wait(id));
        client.send(&cancel(id));
    }
    client.send(&list_scopes(100));
    let mut refused = 0;
    loop {
        let answer = client.next().expect("an answer");
        if answer["id"] == 100 {
            break;
        }
        assert!(text(&answer).contains("not run"), "{answer}");
        refused += 1;
    }
    // The loop answered the last call after it took every wait before it.
    let held: Vec<_> = spyc.waits.try_iter().collect();
    assert_eq!(refused + held.len(), 24);
    assert!(held.len() <= 16, "{} threads at once", held.len());
    drop(held);
    let mut id = 100;
    crate::patience::until(
        "a wait to be served again",
        Duration::from_millis(5),
        || {
            id += 1;
            client.send(&wait(id));
            client.send(&cancel(id));
            client.send(&list_scopes(1000 + id));
            while client.next().expect("an answer")["id"] != 1000 + id {}
            spyc.waits.try_iter().count() > 0
        },
    );
}

/// A cancel ends every wait with the id it names, as the agent reads no answer
/// to that id, and none whose id only looks like it. One for an id that no
/// call has ends nothing.
#[test]
fn a_cancel_ends_the_waits_with_its_very_id() {
    let (tx, spyc) = Loop::new();
    let mut client = Client::bound_to("parked-817-ids", tx);
    let mut replies = Vec::new();
    for id in [json!("7"), json!("7"), json!(7), json!("other")] {
        let mut msg = wait(0);
        msg["id"] = id;
        client.send(&msg);
        replies.push(spyc.wait());
    }
    for id in [json!("nobody's"), json!(null), json!("7")] {
        let mut msg = cancel(0);
        msg["params"]["requestId"] = id;
        client.send(&msg);
    }
    client.send(&list_scopes(8));
    assert_eq!(client.next().expect("the next call's answer")["id"], 8);
    for reply in replies {
        let _ = reply.send(cleared());
    }
    let mut answered = Vec::new();
    for _ in 0..2 {
        answered.push(client.next().expect("a wait's answer")["id"].clone());
    }
    answered.sort_by_key(Value::is_string);
    assert_eq!(answered, [json!(7), json!("other")]);
    let ended = spyc.heard.try_iter().filter(|c| c.starts_with("WaitEnded"));
    assert_eq!(ended.count(), 2);
    let rest = client.rest();
    assert!(rest.is_empty(), "a cancelled call was answered: {rest:?}");
}

/// A loop that never answers holds a wait no longer than its time: each is
/// answered with why, once, and its place is free again.
#[test]
fn a_wait_whose_time_is_up_is_answered_and_makes_room() {
    let (tx, spyc) = Loop::new();
    let mut client = Client::bound_to("parked-817-time", tx);
    let mut held = Vec::new();
    for id in 1..=8 {
        let args = json!({"paths": ["src/a.rs"], "timeout_ms": 0});
        client.send(&call(id, "wait_for_scope_clear", args));
        held.push(spyc.wait());
    }
    let mut ids = Vec::new();
    for _ in 1..=8 {
        let answer = client.next().expect("a wait's answer");
        assert!(text(&answer).contains("did not respond"), "{answer}");
        ids.push(answer["id"].as_u64().expect("a number"));
    }
    ids.sort_unstable();
    assert_eq!(ids, [1, 2, 3, 4, 5, 6, 7, 8]);
    client.send(&wait(9));
    let _ninth = spyc.wait();
    drop(held);
}

/// A wait asked of a spyc whose loop has ended is answered, once: the refused
/// send and the call's own thread both see it.
#[test]
fn a_wait_with_no_loop_left_is_answered_once() {
    let (tx, rx) = mpsc::channel::<McpRequest>();
    let (gone_tx, gone) = mpsc::channel();
    std::thread::spawn(move || {
        for McpRequest { command, reply, .. } in &rx {
            if matches!(command, McpCommand::Bind { .. }) {
                let message = json!({"pane": true, "project": PROJECT}).to_string();
                let _ = reply.send(McpResponse::Ok { message });
                break;
            }
        }
        drop(rx);
        let _ = gone_tx.send(());
    });
    let mut client = Client::bound_to("parked-817-no-loop", tx);
    coming(&gone, "the loop to end");
    for id in 1..=20 {
        client.send(&wait(id));
        let answer = client.next().expect("the wait's answer");
        assert_eq!(answer["id"], id, "{answer}");
        assert_eq!(answer["result"]["isError"], true, "{answer}");
    }
    let rest = client.rest();
    assert!(rest.is_empty(), "a wait was answered twice: {rest:?}");
}

/// An answer that can't be written whole, as its agent stopped reading, ends
/// the connection: part of it went out, and no other message may follow.
#[test]
fn an_answer_cut_short_is_the_last_thing_on_its_connection() {
    use crate::mcp::parked::Line;

    let (mut client, server) = UnixStream::pair().expect("a socket pair");
    let short = Some(Duration::from_millis(50));
    server.set_write_timeout(short).expect("a write timeout");
    let line = Line::new(server);
    let (_, reply) = line.admit_wait(&json!(1), HANG_GUARD).expect("room");
    let message = "x".repeat(4 * 1024 * 1024);
    reply.send(McpResponse::Ok { message }).expect("it waits");
    // The call leaves the list under the lock the write is made with.
    crate::patience::until("the write to end", Duration::from_millis(5), || {
        send_message(&mut line.writer(), "after").is_err()
    });
    let mut read = Vec::new();
    client
        .set_read_timeout(Some(HANG_GUARD))
        .expect("a timeout");
    client.read_to_end(&mut read).expect("the connection ended");
    assert!(!read.ends_with(b"after"), "a message followed the cut one");
}

/// A cancelled call's place is free at once, before the loop has heard.
#[test]
fn a_cancel_makes_room_for_another_wait_at_once() {
    let (tx, spyc) = Loop::new();
    let mut client = Client::bound_to("parked-817-room", tx);
    let mut held = Vec::new();
    for id in 1..=8 {
        client.send(&wait(id));
        held.push(spyc.wait());
    }
    client.send(&cancel(1));
    client.send(&wait(9));
    client.send(&list_scopes(10));
    let next = client.next().expect("the next call's answer");
    assert_eq!(next["id"], 10, "the ninth was refused: {next}");
    let _ninth = spyc.wait();
    drop(held);
}

/// Two waits answered at once with 5 MB each, and a call answered between
/// them: each message comes whole, none inside another.
#[test]
fn answers_written_at_once_come_whole() {
    let (tx, spyc) = Loop::new();
    let mut client = Client::bound_to("parked-817-whole", tx);
    let mut replies = Vec::new();
    for id in 1..=2 {
        client.send(&wait(id));
        replies.push(spyc.wait());
    }
    let long = 5 * 1024 * 1024;
    for (reply, fill) in replies.iter().zip(["x", "y"]) {
        let message = fill.repeat(long);
        reply.send(McpResponse::Ok { message }).expect("it waits");
    }
    client.send(&list_scopes(3));
    let mut lengths = Vec::new();
    for _ in 0..3 {
        let answer = client.next().expect("a whole message");
        lengths.push((answer["id"].as_u64(), text(&answer).len()));
    }
    lengths.sort_unstable();
    assert_eq!(lengths, [(Some(1), long), (Some(2), long), (Some(3), 2)]);
}
