//! A connection whose pane moved to another spyc (`:detach project`, `:detach
//! tab`) answers its next request "not run" and closes (#2107), so the
//! agent's proxy sends that request on to the spyc that has the pane now.
//! Never for a call this spyc ran, and never for a notification. An
//! `initialize` naming a moved pane is answered "not run" too, and never
//! bound by its cwd.

use std::io::BufReader;
use std::os::unix::net::UnixStream;
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::Duration;

use super::*;
use crate::mcp::protocol::{CWD_META, Caller, PANE_ID_META, dispatch_for};
use crate::mcp_cmd::{McpRequest, McpResponse};

/// A "not run" answer's code and the key its `data` marks it with. A proxy
/// of one install reads them from a spyc of another, so both are fixed.
const NOT_RUN: i64 = -31001;
const NOT_RUN_MARK: &str = "spyc/notRun";

/// A project id the stand-in loop binds to.
const PROJECT: &str = "0192f0e4-7c3a-7b2e-9a51-3c1d2e4f5a6b";

/// How long a test reads before it counts the server as stuck: a hang guard,
/// never a verdict.
const HANG_GUARD: Duration = Duration::from_secs(30);

/// A stand-in loop that binds every connection to the pane its `initialize`
/// names, and says each command that reached it. It runs `on_list_scopes`
/// before it answers a `list_scopes`.
fn a_loop(on_list_scopes: impl Fn() + Send + 'static) -> (Sender<McpRequest>, Receiver<String>) {
    a_loop_binding(|| json!({"pane": true, "project": PROJECT}), on_list_scopes)
}

/// [`a_loop`], answering each bind with `on_bind`'s answer.
fn a_loop_binding(
    on_bind: impl Fn() -> Value + Send + 'static,
    on_list_scopes: impl Fn() + Send + 'static,
) -> (Sender<McpRequest>, Receiver<String>) {
    let (tx, rx) = mpsc::channel::<McpRequest>();
    let (seen_tx, seen) = mpsc::channel();
    std::thread::spawn(move || {
        for McpRequest { command, reply, .. } in rx {
            let message = match &command {
                McpCommand::Bind { .. } => on_bind().to_string(),
                McpCommand::ListScopes => {
                    on_list_scopes();
                    "[]".to_string()
                }
                _ => "{}".to_string(),
            };
            let _ = seen_tx.send(format!("{command:?}"));
            let _ = reply.send(McpResponse::Ok { message });
        }
    });
    (tx, seen)
}

/// The agent's end of one connection to the server.
struct Client {
    reader: BufReader<UnixStream>,
    writer: UnixStream,
}

impl Client {
    /// A connection served by `handle_socket_connection`, bound to `pane`
    /// at its `initialize`.
    fn bound_to(pane: &str, tx: Sender<McpRequest>) -> Self {
        let (this, answer) = Self::initialized_as(pane, tx);
        assert!(answer["result"].is_object(), "{answer}");
        this
    }

    /// A connection served by `handle_socket_connection`, its `initialize`
    /// naming `pane` and a cwd, and the answer to it.
    fn initialized_as(pane: &str, tx: Sender<McpRequest>) -> (Self, Value) {
        let (client, server) = UnixStream::pair().expect("a socket pair");
        std::thread::spawn(move || {
            let _ = handle_socket_connection(server, Path::new("/tmp"), &tx);
        });
        client
            .set_read_timeout(Some(HANG_GUARD))
            .expect("a read timeout");
        let mut this = Self {
            reader: BufReader::new(client.try_clone().expect("a second handle")),
            writer: client,
        };
        this.send(&json!({"jsonrpc": "2.0", "id": 1, "method": "initialize",
                          "params": {"_meta": {PANE_ID_META: pane, CWD_META: "/tmp"}}}));
        let answer = this.next().expect("initialize got no answer");
        (this, answer)
    }

    fn send(&mut self, msg: &Value) {
        send_message(&mut self.writer, &msg.to_string()).expect("the message is sent");
    }

    /// What the server sends after a `list_scopes` as request `id`, sent
    /// once it may have closed the connection (a write it never reads is
    /// lost): `None` when it has closed it.
    fn closed_after(&mut self, id: u64) -> Option<Value> {
        let _ = send_message(&mut self.writer, &list_scopes(id).to_string());
        self.next()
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
            Err(e) => panic!("reading the server: {e}"),
        }
    }
}

/// `list_scopes` as request `id`.
fn list_scopes(id: u64) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "method": "tools/call",
           "params": {"name": "list_scopes", "arguments": {}}})
}

/// Brings its pane back when dropped, so a test that fails leaves no pane
/// marked moved.
struct ComesBack(&'static str);

impl Drop for ComesBack {
    fn drop(&mut self) {
        crate::mcp::panes_returned(&[self.0.to_string()]);
    }
}

/// #2107: the request a moved pane's connection sends next is answered "not
/// run", by its own id, and never reaches the loop; then the connection
/// closes.
#[test]
fn a_moved_panes_next_call_is_answered_not_run_and_never_runs() {
    let pane = "moved-2107-not-run";
    let _back = ComesBack(pane);
    let (tx, seen) = a_loop(|| {});
    let mut client = Client::bound_to(pane, tx);
    crate::mcp::panes_moved([pane.to_string()]);
    client.send(&list_scopes(2));
    let answer = client.next().expect("the moved pane's call got no answer");
    assert_eq!(answer["id"], 2, "{answer}");
    assert_eq!(answer["error"]["code"], NOT_RUN, "{answer}");
    assert_eq!(answer["error"]["data"][NOT_RUN_MARK], true, "{answer}");
    assert!(
        answer["error"]["message"]
            .as_str()
            .is_some_and(|m| m.contains("not run")),
        "{answer}"
    );
    assert_eq!(client.closed_after(9), None, "the connection stayed open");
    let heard: Vec<String> = seen.try_iter().collect();
    assert!(
        !heard.iter().any(|c| c == "ListScopes"),
        "the moved pane's call ran: {heard:?}"
    );
}

/// #2165: a request read just before its pane was marked moved, and reached
/// only once the move had removed the project's context file, is answered "not
/// run", never "has closed", and its connection closes: the proxy sends it on.
/// The same with the pane still here is told that its project has closed.
#[test]
fn a_call_whose_pane_moved_after_it_was_read_is_answered_not_run_not_closed() {
    let read = json!({"jsonrpc": "2.0", "id": 2, "method": "resources/read",
                      "params": {"uri": CONTEXT_URI}});
    for (pane, call, moves) in [
        ("moved-2165-call", list_scopes(2), true),
        ("moved-2165-read", read.clone(), true),
        ("closed-2165-call", list_scopes(2), false),
        ("closed-2165-read", read, false),
    ] {
        let _back = ComesBack(pane);
        let dir = tempfile::tempdir().expect("a temp dir");
        let context = dir.path().join("context.json");
        std::fs::write(&context, "{}").expect("the context file");
        let on_bind = {
            let context = context.clone();
            move || json!({"pane": true, "project": PROJECT, "context_file": context})
        };
        let (tx, seen) = a_loop_binding(on_bind, || {});
        let mut caller = Caller::default();
        let mut ask = |msg: &Value| {
            let mut out = Vec::new();
            dispatch_for(
                &mut out,
                &msg.to_string(),
                Path::new("/tmp"),
                Some(&tx),
                &mut caller,
            )
            .expect("the answer is written");
            (parse_response(&out), caller.refused())
        };
        let (bound, _) = ask(&json!({"jsonrpc": "2.0", "id": 1, "method": "initialize",
                              "params": {"_meta": {PANE_ID_META: pane}}}));
        assert!(bound["result"].is_object(), "{bound}");
        if moves {
            crate::mcp::panes_moved([pane.to_string()]);
        }
        std::fs::remove_file(&context).expect("the context file goes");
        let (answer, closes) = ask(&call);
        assert_eq!(answer["id"], 2, "{answer}");
        assert_eq!(
            answer.to_string().contains("has closed"),
            !moves,
            "{pane}: {answer}"
        );
        assert_eq!(
            answer["error"]["code"] == NOT_RUN && answer["error"]["data"][NOT_RUN_MARK] == true,
            moves,
            "{pane}: {answer}"
        );
        assert_eq!(closes, moves, "{pane}: whether its connection closes");
        let heard: Vec<String> = seen.try_iter().collect();
        assert!(!heard_any(&heard, "ListScopes"), "it ran: {heard:?}");
    }
}

/// #2107: a call the spyc ran is answered by its run alone, never "not run",
/// though its pane moved while it ran; the call after it is the one answered
/// "not run".
#[test]
fn a_call_running_as_its_pane_moves_gets_its_own_answer_alone() {
    let pane = "moved-2107-mid-call";
    let _back = ComesBack(pane);
    let (tx, seen) = a_loop(move || crate::mcp::panes_moved([pane.to_string()]));
    let mut client = Client::bound_to(pane, tx);
    client.send(&list_scopes(2));
    let ran = client.next().expect("the call that ran got no answer");
    assert_eq!(ran["id"], 2, "{ran}");
    assert!(ran.get("error").is_none(), "{ran}");
    client.send(&list_scopes(3));
    let next = client
        .next()
        .expect("the call after the move got no answer");
    assert_eq!(next["id"], 3, "the call that ran, answered again: {next}");
    assert_eq!(next["error"]["code"], NOT_RUN, "{next}");
    assert_eq!(client.closed_after(9), None, "the connection stayed open");
    let runs = seen.try_iter().filter(|c| c == "ListScopes").count();
    assert_eq!(runs, 1, "list_scopes reached the loop other than once");
}

/// #2107: a notification from a moved pane's connection gets no answer, "not
/// run" or other: the connection closes on it.
#[test]
fn a_moved_panes_notification_is_never_answered() {
    let pane = "moved-2107-notification";
    let _back = ComesBack(pane);
    let (tx, _seen) = a_loop(|| {});
    let mut client = Client::bound_to(pane, tx);
    crate::mcp::panes_moved([pane.to_string()]);
    client.send(
        &json!({"jsonrpc": "2.0", "method": "notifications/cancelled",
                        "params": {"requestId": 9}}),
    );
    assert_eq!(
        client.closed_after(9),
        None,
        "the notification was answered, or the connection stayed open"
    );
}

/// Whether `heard`, the commands that reached the stand-in loop, holds one
/// of `kind`.
fn heard_any(heard: &[String], kind: &str) -> bool {
    heard.iter().any(|c| c.starts_with(kind))
}

/// #2107: an `initialize` naming a pane that has left this spyc, from a
/// proxy following a jar that still names this spyc, is answered "not run"
/// by its id, and the connection closes. It is never bound, by its pane or by
/// its cwd.
#[test]
fn an_initialize_naming_a_moved_pane_is_answered_not_run_and_never_bound() {
    let pane = "moved-2107-initialize";
    let _back = ComesBack(pane);
    crate::mcp::panes_moved([pane.to_string()]);
    let (tx, seen) = a_loop(|| {});
    let (mut client, answer) = Client::initialized_as(pane, tx);
    assert_eq!(answer["id"], 1, "{answer}");
    assert_eq!(answer["error"]["code"], NOT_RUN, "{answer}");
    assert_eq!(answer["error"]["data"][NOT_RUN_MARK], true, "{answer}");
    let heard: Vec<String> = seen.try_iter().collect();
    assert!(
        !heard_any(&heard, "Bind"),
        "the connection was bound: {heard:?}"
    );
    assert_eq!(client.closed_after(9), None, "the connection stayed open");
}

/// #2107: a pane that leaves this spyc as the loop binds its `initialize`,
/// the loop answering that it has no such tab, is never bound by its cwd
/// instead: the `initialize` is answered "not run", and the connection
/// closes, so a request sent after it is never answered and never reaches
/// the loop.
#[test]
fn an_initialize_whose_pane_moves_as_it_is_bound_is_answered_not_run() {
    let pane = "moved-2107-as-bound";
    let _back = ComesBack(pane);
    let (tx, seen) = a_loop_binding(
        move || {
            crate::mcp::panes_moved([pane.to_string()]);
            json!({"pane": false, "project": PROJECT})
        },
        || {},
    );
    let (mut client, answer) = Client::initialized_as(pane, tx);
    assert_eq!(answer["id"], 1, "{answer}");
    assert_eq!(answer["error"]["code"], NOT_RUN, "{answer}");
    assert_eq!(answer["error"]["data"][NOT_RUN_MARK], true, "{answer}");
    assert_eq!(client.closed_after(2), None, "the connection stayed open");
    let heard: Vec<String> = seen.try_iter().collect();
    assert!(!heard_any(&heard, "ListScopes"), "the call ran: {heard:?}");
}

/// How far a round of the race below has come: its pane's move starts from
/// one of these, by the round. By a clock from the round's start alone, a busy
/// machine made every move before the first `initialize` was read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Reached {
    /// The connection is about to be made.
    Start,
    /// The loop was asked to bind the `initialize`.
    Bind,
    /// The client has the `initialize`'s answer.
    Accepted,
    /// The loop runs the call after it.
    Call,
}

/// #2107: an `initialize` racing its pane's move, round after round, the
/// move made on the stand-in loop's side of a lock as the real loop makes it
/// between two commands, a little after a step the round reaches. A refused
/// `initialize` closes its connection and nothing after it runs; an accepted
/// one's next call gets one answer, its run's or "not run", never a close
/// without one.
#[test]
fn an_initialize_racing_its_panes_move_never_runs_a_refused_call_nor_closes_an_accepted_one() {
    let mut tally: std::collections::BTreeMap<&str, usize> = std::collections::BTreeMap::new();
    for round in 0..600u64 {
        let pane: &'static str = Box::leak(format!("moved-2107-race-{round}").into_boxed_str());
        let _back = ComesBack(pane);
        let live = std::sync::Arc::new(std::sync::Mutex::new(true));
        let from = [
            Reached::Start,
            Reached::Bind,
            Reached::Accepted,
            Reached::Call,
        ][usize::try_from(round % 4).expect("below 4")];
        let (reached, steps) = mpsc::channel();
        let on_bind = {
            let live = std::sync::Arc::clone(&live);
            let reached = reached.clone();
            move || {
                let _ = reached.send(Reached::Bind);
                let live = *live.lock().expect("the stand-in's lock");
                json!({"pane": live, "project": PROJECT})
            }
        };
        let on_call = {
            let reached = reached.clone();
            move || {
                let _ = reached.send(Reached::Call);
            }
        };
        let (tx, seen) = a_loop_binding(on_bind, on_call);
        let delay = Duration::from_micros((round / 4 % 60) * 15);
        let mut mover = Some({
            let live = std::sync::Arc::clone(&live);
            std::thread::spawn(move || {
                // Every sender gone, the round has ended without it.
                let _ = steps.iter().find(|step| *step == from);
                std::thread::sleep(delay);
                let mut live = live.lock().expect("the stand-in's lock");
                *live = false;
                crate::mcp::panes_moved([pane.to_string()]);
                drop(live);
            })
        });
        let _ = reached.send(Reached::Start);
        // Over before the connection is made, so some are always refused, as
        // those that move once they have the answer never are.
        if from == Reached::Start
            && delay.is_zero()
            && let Some(mover) = mover.take()
        {
            mover.join().expect("the mover");
        }
        let (mut client, answer) = Client::initialized_as(pane, tx);
        if answer["error"]["code"] == NOT_RUN {
            assert_eq!(
                answer["error"]["data"][NOT_RUN_MARK], true,
                "round {round}: {answer}"
            );
            assert_eq!(
                client.closed_after(2),
                None,
                "round {round}: a refused connection stayed open"
            );
            let heard: Vec<String> = seen.try_iter().collect();
            assert!(
                !heard_any(&heard, "ListScopes"),
                "round {round}: a refused call ran: {heard:?}"
            );
            *tally.entry("refused").or_default() += 1;
        } else {
            assert!(answer["result"].is_object(), "round {round}: {answer}");
            let _ = reached.send(Reached::Accepted);
            // A send fails once the server has closed the connection.
            let next = send_message(&mut client.writer, &list_scopes(2).to_string())
                .ok()
                .and_then(|()| client.next());
            let Some(next) = next else {
                panic!("round {round}: an accepted connection closed with its call unanswered");
            };
            assert_eq!(next["id"], 2, "round {round}: {next}");
            let heard: Vec<String> = seen.try_iter().collect();
            let ran = heard_any(&heard, "ListScopes");
            if next["error"]["code"] == NOT_RUN {
                assert!(
                    !ran,
                    "round {round}: answered not run, but it ran: {heard:?}"
                );
                *tally.entry("accepted, then not run").or_default() += 1;
            } else {
                assert!(next.get("error").is_none(), "round {round}: {next}");
                assert!(ran, "round {round}: answered, but never ran: {heard:?}");
                *tally.entry("accepted, ran").or_default() += 1;
            }
        }
        drop((client, reached));
        if let Some(mover) = mover {
            mover.join().expect("the mover");
        }
    }
    eprintln!("race tally {tally:?}");
    assert!(
        tally.contains_key("refused"),
        "premise: some refused: {tally:?}"
    );
    assert!(
        tally.len() >= 2,
        "premise: the race went both ways: {tally:?}"
    );
}
