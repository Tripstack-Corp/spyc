//! An agent that cancels a request while the proxy follows its jar: the
//! cancelled request is never sent on, nor answered.

// The guards that tell test files from production read this, not the
// inline `mod tests` that declares the module.
#![cfg(test)]

use std::io::{self, BufReader, Write as _};
use std::net::Shutdown;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::Duration;

use serde_json::{Value, json};

use super::{
    HANG_GUARD, IO_TIMEOUT, LOOK_AGAIN, LaterLookup, answers_to, call, calls_with, errs_and_goes,
    goes_once_heard, initializes, later_fields, later_lookup, not_run, refuses_the_replay,
    stand_in,
};

/// The agent's input as the proxy's reader reads it. Each time the reader
/// comes back for more, it says on `asks` how many bytes it had taken:
/// by then it has done with every line before.
struct Watched {
    inner: BufReader<UnixStream>,
    taken: usize,
    asks: mpsc::Sender<usize>,
}

impl std::io::Read for Watched {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let got = std::io::BufRead::fill_buf(self)?;
        let n = got.len().min(buf.len());
        buf[..n].copy_from_slice(&got[..n]);
        std::io::BufRead::consume(self, n);
        Ok(n)
    }
}

impl std::io::BufRead for Watched {
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        let _ = self.asks.send(self.taken);
        self.inner.fill_buf()
    }

    fn consume(&mut self, n: usize) {
        self.taken += n;
        self.inner.consume(n);
    }
}

/// #2107: a call the spyc the pane left answered "not run" is held while
/// the proxy follows, the jar naming that spyc still, and the agent
/// cancels it then. The cancel is read before the follow ends, and the
/// call never goes on to the spyc that takes the pane, nor is it
/// answered. The agent stays until its next call is answered there: that
/// spyc reads in order, so a cancelled call sent on has reached it by
/// then.
#[test]
fn a_held_call_cancelled_in_the_follow_never_reaches_the_spyc_that_takes_the_pane() {
    let dir = tempfile::Builder::new()
        .prefix("pf")
        .tempdir_in("/tmp")
        .unwrap();
    let mcp = dir.path().join("spyc.sock");
    let listener = UnixListener::bind(&mcp).expect("bind the stand-in spyc's socket");
    let jar = later_lookup(dir.path(), Vec::new(), later_fields(&mcp));
    let (first, server_side) = UnixStream::pair().unwrap();
    let first_spyc = std::thread::spawn(move || errs_and_goes(server_side, &not_run(), true));
    // The spyc the pane left refuses the replay until the test says
    // serve; then the spyc that has the pane serves.
    let serve = Arc::new(AtomicBool::new(false));
    let spycs = {
        let serve = Arc::clone(&serve);
        std::thread::spawn(move || {
            let mut refused = 0;
            for conn in listener.incoming() {
                let Ok(conn) = conn else { break };
                if !serve.load(Ordering::SeqCst) {
                    refuses_the_replay(conn);
                    refused += 1;
                    continue;
                }
                let heard = stand_in(conn, &["2024-11-05"], json!({}), Duration::ZERO, false);
                return (refused, heard);
            }
            (refused, Vec::new())
        })
    };
    let (mut agent, stdin) = UnixStream::pair().unwrap();
    let (agent_out, proxy_out) = UnixStream::pair().unwrap();
    let _ = agent_out.set_read_timeout(Some(HANG_GUARD));
    let mut from_proxy = BufReader::new(agent_out);
    let (asks_tx, asks) = mpsc::channel();
    let watched = Watched {
        inner: BufReader::new(stdin),
        taken: 0,
        asks: asks_tx,
    };
    let proxy = {
        let (dir, socket) = (dir.path().to_path_buf(), jar.socket.clone());
        std::thread::spawn(move || {
            crate::state::with_state_root(&dir, || {
                crate::mcp::server::proxy_following(
                    watched,
                    proxy_out,
                    first,
                    (None, None, Some(&socket)),
                    IO_TIMEOUT,
                )
            })
            .unwrap();
        })
    };
    let mut read: Vec<Value> = Vec::new();
    // Reads until the answer to `id`; false once the proxy has ended.
    let mut until_answer = |id: i64, read: &mut Vec<Value>| loop {
        let mut line = String::new();
        match std::io::BufRead::read_line(&mut from_proxy, &mut line) {
            Ok(0) | Err(_) => return false,
            Ok(_) => {
                let msg: Value = serde_json::from_str(&line).expect("the proxy writes JSON");
                read.push(msg.clone());
                if msg["id"] == id && msg.get("method").is_none() {
                    return true;
                }
            }
        }
    };
    let mut said = 0;
    let mut say = |msg: Value| {
        let line = format!("{msg}\n");
        agent.write_all(line.as_bytes()).expect("the agent's line");
        said += line.len();
        said
    };
    say(json!({"jsonrpc": "2.0", "id": 0, "method": "initialize", "params": {}}));
    say(json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));
    say(call(&json!(1), "get_spyc_context"));
    let log = dir.path().join("mcp.log");
    let mut patience = crate::patience::Patience::new("the proxy to follow the held call");
    while !std::fs::read_to_string(&log).is_ok_and(|l| l.contains("says the pane has left it")) {
        patience.tick(|| "the proxy's log says nothing of a refusal".to_string());
        std::thread::sleep(LOOK_AGAIN);
    }
    let through = say(
        json!({"jsonrpc": "2.0", "method": "notifications/cancelled",
                             "params": {"requestId": 1}}),
    );
    // The reader has done with the cancel once it comes back for more.
    let mut patience = crate::patience::Patience::new("the proxy's reader to take the cancel");
    while !asks
        .recv_timeout(LOOK_AGAIN)
        .is_ok_and(|taken| taken >= through)
    {
        patience.tick(|| format!("the reader is short of byte {through}"));
    }
    serve.store(true, Ordering::SeqCst);
    say(call(&json!(2), "get_spyc_context"));
    let two = until_answer(2, &mut read);
    drop(agent);
    while until_answer(-1, &mut read) {}
    proxy.join().expect("the proxy ends");
    let mut patience = crate::patience::Patience::new("the stand-in spycs to end");
    while !spycs.is_finished() {
        drop(UnixStream::connect(&mcp));
        patience.tick(|| "the stand-in spycs run on".to_string());
        std::thread::sleep(LOOK_AGAIN);
    }
    let (refused, heard) = spycs.join().expect("the stand-in spycs end");
    first_spyc.join().expect("the first spyc ends");
    assert!(two, "premise: the later call was answered: {read:#?}");
    assert!(
        refused >= 1,
        "premise: the spyc the pane left refused the replay"
    );
    assert_eq!(
        initializes(&heard),
        1,
        "premise: the proxy bound there: {heard:#?}"
    );
    assert_eq!(
        calls_with(&heard, &json!(1)),
        0,
        "the call the agent cancelled went on: {heard:#?}"
    );
    assert!(answers_to(&read, &json!(1)).is_empty(), "{read:#?}");
}

/// An agent over a [`Watched`] reader to a proxy on a thread of its own,
/// which starts at `first` and follows `jar`.
pub(super) struct WatchedAgent {
    writer: UnixStream,
    said: usize,
    asks: mpsc::Receiver<usize>,
    reader: BufReader<UnixStream>,
    pub(super) read: Vec<Value>,
    proxy: std::thread::JoinHandle<()>,
    log: std::path::PathBuf,
}

impl WatchedAgent {
    pub(super) fn start(dir: &Path, jar: &LaterLookup, first: UnixStream) -> Self {
        let (writer, stdin) = UnixStream::pair().unwrap();
        let (agent_out, proxy_out) = UnixStream::pair().unwrap();
        let _ = agent_out.set_read_timeout(Some(HANG_GUARD));
        let (asks_tx, asks) = mpsc::channel();
        let watched = Watched {
            inner: BufReader::new(stdin),
            taken: 0,
            asks: asks_tx,
        };
        let (state, socket) = (dir.to_path_buf(), jar.socket.clone());
        let proxy = std::thread::spawn(move || {
            crate::state::with_state_root(&state, || {
                crate::mcp::server::proxy_following(
                    watched,
                    proxy_out,
                    first,
                    (None, None, Some(&socket)),
                    IO_TIMEOUT,
                )
            })
            .unwrap();
        });
        Self {
            writer,
            said: 0,
            asks,
            reader: BufReader::new(agent_out),
            read: Vec::new(),
            proxy,
            log: dir.join("mcp.log"),
        }
    }

    /// Says `msg`; how many bytes the agent has said in all.
    pub(super) fn say(&mut self, msg: &Value) -> usize {
        let line = format!("{msg}\n");
        self.writer
            .write_all(line.as_bytes())
            .expect("the agent's line");
        self.said += line.len();
        self.said
    }

    /// Cancels `id`, and returns once the proxy's reader has taken the
    /// cancel: it has done with it once it comes back for more.
    pub(super) fn cancel(&mut self, id: &Value) {
        let through = self.say(
            &json!({"jsonrpc": "2.0", "method": "notifications/cancelled",
                    "params": {"requestId": id}}),
        );
        let mut patience = crate::patience::Patience::new("the proxy's reader to take the cancel");
        while !self
            .asks
            .recv_timeout(LOOK_AGAIN)
            .is_ok_and(|taken| taken >= through)
        {
            patience.tick(|| format!("the reader is short of byte {through}"));
        }
    }

    pub(super) fn logged(&self, what: &str, times: usize) {
        let mut patience = crate::patience::Patience::new("the proxy's log");
        while !std::fs::read_to_string(&self.log).is_ok_and(|l| l.matches(what).count() >= times) {
            patience.tick(|| format!("the proxy's log has {what:?} under {times} times"));
            std::thread::sleep(LOOK_AGAIN);
        }
    }

    /// Reads until the answer to `id`; false once the proxy has ended.
    pub(super) fn until_answer(&mut self, id: &Value) -> bool {
        loop {
            let mut line = String::new();
            match std::io::BufRead::read_line(&mut self.reader, &mut line) {
                Ok(0) | Err(_) => return false,
                Ok(_) => {
                    let msg: Value = serde_json::from_str(&line).expect("the proxy writes JSON");
                    self.read.push(msg.clone());
                    if &msg["id"] == id && msg.get("method").is_none() {
                        return true;
                    }
                }
            }
        }
    }

    /// Everything the agent read, once its input is closed and the proxy
    /// has ended.
    pub(super) fn done(mut self) -> Vec<Value> {
        let _ = self.writer.shutdown(Shutdown::Write);
        while self.until_answer(&json!("never")) {}
        self.proxy.join().expect("the proxy ends");
        self.read
    }
}

/// A proxy whose first spyc went once the agent had initialized, with
/// nothing in flight; its jar names `mcp`, where nothing listens yet.
pub(super) fn went_idle(
    dir: &Path,
    mcp: &Path,
) -> (
    LaterLookup,
    WatchedAgent,
    std::thread::JoinHandle<Vec<Value>>,
) {
    let jar = later_lookup(dir, Vec::new(), later_fields(mcp));
    let (first, server_side) = UnixStream::pair().unwrap();
    let first_spyc =
        std::thread::spawn(move || goes_once_heard(server_side, "notifications/initialized", 1));
    let mut agent = WatchedAgent::start(dir, &jar, first);
    agent.say(&json!({"jsonrpc": "2.0", "id": 0, "method": "initialize", "params": {}}));
    assert!(
        agent.until_answer(&json!(0)),
        "premise: initialized: {:#?}",
        agent.read
    );
    agent.say(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));
    agent.logged("proxy: the spyc went", 1);
    (jar, agent, first_spyc)
}

/// #2132: the spyc went with nothing in flight, so the agent's next call
/// waits in a follow for a spyc to take the pane, and the agent cancels it
/// there. The cancel is read before any spyc listens, and the call never
/// reaches the spyc that then takes the pane, nor is it answered. The
/// agent stays until its next call is answered there: that spyc reads in
/// order, so a cancelled call sent on has reached it by then.
#[test]
fn a_call_cancelled_as_the_proxy_follows_for_it_never_reaches_the_spyc_that_takes_the_pane() {
    let dir = tempfile::Builder::new()
        .prefix("pf")
        .tempdir_in("/tmp")
        .unwrap();
    let mcp = dir.path().join("spyc.sock");
    let (_jar, mut agent, first_spyc) = went_idle(dir.path(), &mcp);
    agent.say(&call(&json!(1), "create_worktree"));
    agent.logged("proxy: stdin → socket", 3);
    agent.cancel(&json!(1));
    let listener = UnixListener::bind(&mcp).expect("bind the spyc that takes the pane");
    let spyc = std::thread::spawn(move || {
        let (conn, _) = listener.accept().expect("the proxy connects");
        stand_in(conn, &["2024-11-05"], json!({}), Duration::ZERO, false)
    });
    agent.say(&call(&json!(2), "get_spyc_context"));
    let two = agent.until_answer(&json!(2));
    let read = agent.done();
    let heard = spyc.join().expect("the spyc ends");
    first_spyc.join().expect("the first spyc ends");
    assert!(two, "premise: the later call was answered: {read:#?}");
    assert_eq!(
        initializes(&heard),
        1,
        "premise: the proxy bound there: {heard:#?}"
    );
    assert_eq!(
        calls_with(&heard, &json!(1)),
        0,
        "the call the agent cancelled went on: {heard:#?}"
    );
    assert!(answers_to(&read, &json!(1)).is_empty(), "{read:#?}");
}

/// #2132: as above, but no spyc takes the pane within the call's wait.
/// The agent reads no answer to the call it cancelled: MCP asks none for
/// a cancelled request.
#[test]
fn a_call_cancelled_as_no_spyc_takes_the_pane_is_not_answered() {
    let dir = tempfile::Builder::new()
        .prefix("pf")
        .tempdir_in("/tmp")
        .unwrap();
    let mcp = dir.path().join("spyc.sock");
    let (_jar, mut agent, first_spyc) = went_idle(dir.path(), &mcp);
    agent.say(&call(&json!(1), "get_spyc_context"));
    agent.logged("proxy: stdin → socket", 3);
    agent.cancel(&json!(1));
    let read = agent.done();
    first_spyc.join().expect("the first spyc ends");
    assert!(
        answers_to(&read, &json!(1)).is_empty(),
        "the agent read an answer to the call it cancelled: {read:#?}"
    );
}

/// #2132: a call the spyc the pane left answered "not run" is held while
/// the proxy follows, no spyc takes the pane within its wait, and the
/// agent cancels it in that wait. The agent reads no answer to it, not
/// even the "not run".
#[test]
fn a_held_call_cancelled_as_no_spyc_takes_the_pane_is_not_answered() {
    let dir = tempfile::Builder::new()
        .prefix("pf")
        .tempdir_in("/tmp")
        .unwrap();
    let mcp = dir.path().join("spyc.sock");
    let jar = later_lookup(dir.path(), Vec::new(), later_fields(&mcp));
    let (first, server_side) = UnixStream::pair().unwrap();
    let first_spyc = std::thread::spawn(move || errs_and_goes(server_side, &not_run(), true));
    let mut agent = WatchedAgent::start(dir.path(), &jar, first);
    agent.say(&json!({"jsonrpc": "2.0", "id": 0, "method": "initialize", "params": {}}));
    agent.say(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));
    agent.say(&call(&json!(1), "get_spyc_context"));
    agent.logged("proxy: the spyc went", 1);
    agent.cancel(&json!(1));
    let read = agent.done();
    first_spyc.join().expect("the first spyc ends");
    assert!(
        answers_to(&read, &json!(1)).is_empty(),
        "the agent read an answer to the call it cancelled: {read:#?}"
    );
}
