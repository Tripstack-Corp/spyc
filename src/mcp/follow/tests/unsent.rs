//! A request the spyc that went never had all of: that spyc can't have run it,
//! so it goes on, once, to the spyc that has the pane now.

// The guards that tell test files from production read this, not the
// inline `mod tests` that declares the module.
#![cfg(test)]

use std::io::{self, BufReader, Read as _, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};

use super::cancelled::WatchedAgent;
use super::{
    IO_TIMEOUT, LOOK_AGAIN, LaterLookup, Upstream, agent_read, answers_to, call, calls_with,
    initialized, later_fields, later_lookup, proxy_over, stand_in, told_unknown,
};
use crate::mcp::framing::{read_lsp_message, send_message};
use crate::mcp::proxy::{Event, Proxy};

mod model;

/// What the agent has read.
#[derive(Clone, Default)]
struct Read(Arc<Mutex<Vec<u8>>>);

impl Write for Read {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap().write(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// A proxy that takes what wakes it when the test says so, so the order of
/// the agent's lines and its spyc's end is the test's.
struct Stepped<'a> {
    proxy: Proxy<'a, Read>,
    events: Receiver<Event>,
    read: Read,
}

impl<'a> Stepped<'a> {
    /// The proxy, following `jar`, its session begun with the spyc whose end
    /// of the connection comes back.
    fn start(jar: &'a LaterLookup) -> (Self, BufReader<UnixStream>) {
        let (first, spyc) = UnixStream::pair().unwrap();
        let (tx, events) = mpsc::channel();
        let read = Read::default();
        let proxy = Proxy::at(read.clone(), first, &jar.socket, tx, IO_TIMEOUT);
        let mut stepped = Self {
            proxy,
            events,
            read,
        };
        stepped.say(&json!({"jsonrpc": "2.0", "id": 0, "method": "initialize", "params": {}}));
        let mut writer = spyc.try_clone().unwrap();
        let mut spyc = BufReader::new(spyc);
        let asked: Value = serde_json::from_str(&read_lsp_message(&mut spyc).unwrap()).unwrap();
        let answer = initialized(&asked, &["2024-11-05"], &json!({}));
        send_message(&mut writer, &answer.to_string()).unwrap();
        stepped.until_answer(0);
        (stepped, spyc)
    }

    fn say(&mut self, msg: &Value) {
        self.proxy.on_agent(&msg.to_string()).unwrap();
    }

    fn next(&self) -> Event {
        let mut event = None;
        crate::patience::until("word from the spyc", LOOK_AGAIN, || {
            event = self.events.try_recv().ok();
            event.is_some()
        });
        event.expect("until returns once one has come")
    }

    /// The word that the spyc went, not yet taken.
    fn end(&self) -> Event {
        let end = self.next();
        assert!(matches!(end, Event::SpycGone { .. }), "premise: it went");
        end
    }

    fn until_answer(&mut self, id: i64) {
        while answers_to(&self.lines(), &json!(id)).is_empty() {
            let event = self.next();
            self.proxy.takes(event).unwrap();
        }
    }

    fn lines(&self) -> Vec<Value> {
        agent_read(&self.read.0.lock().unwrap())
    }
}

/// A call too long for a connection to hold.
fn long_call(id: i64) -> Value {
    let mut long = call(&json!(id), "create_worktree");
    long["params"]["arguments"]["branch"] = "b".repeat(8 << 20).into();
    long
}

/// What a spyc does with its connection: what it heard.
type Serve = fn(UnixStream) -> Vec<Value>;

/// The spycs that listen at `mcp`, one after the other: what each heard.
fn spycs(mcp: &Path, serve: Vec<Serve>) -> std::thread::JoinHandle<Vec<Vec<Value>>> {
    let listener = UnixListener::bind(mcp).expect("bind the later spycs' socket");
    std::thread::spawn(move || {
        (serve.into_iter())
            .map(|serve| serve(listener.accept().expect("the proxy connects").0))
            .collect()
    })
}

fn serves(conn: UnixStream) -> Vec<Value> {
    stand_in(conn, &["2024-11-05"], json!({}), Duration::ZERO, false)
}

/// Reads the first request after `initialize`, all of it, and goes.
fn hears_one(conn: UnixStream) -> Vec<Value> {
    stand_in(conn, &["2024-11-05"], json!({}), Duration::ZERO, true)
}

/// Answers `initialize`, and goes with part of the next request read.
fn hears_a_part(conn: UnixStream) -> Vec<Value> {
    let mut writer = conn.try_clone().unwrap();
    let mut reader = BufReader::new(conn);
    let asked: Value = serde_json::from_str(&read_lsp_message(&mut reader).unwrap()).unwrap();
    let answer = initialized(&asked, &["2024-11-05"], &json!({}));
    send_message(&mut writer, &answer.to_string()).unwrap();
    reader.read_exact(&mut [0; 1000]).unwrap();
    vec![asked]
}

fn home() -> tempfile::TempDir {
    tempfile::Builder::new()
        .prefix("pf")
        .tempdir_in("/tmp")
        .unwrap()
}

/// The agent's call `id` was answered once, by the one spyc after the first.
fn ran_once(read: &[Value], later: std::thread::JoinHandle<Vec<Vec<Value>>>, id: i64) {
    let id = json!(id);
    let answers = answers_to(read, &id);
    assert_eq!(answers.len(), 1, "one answer");
    // Before the join: a proxy that never follows leaves that spyc waiting.
    assert!(answers[0].get("result").is_some(), "{}", answers[0]);
    let heard = later.join().unwrap();
    assert_eq!(
        calls_with(&heard[0], &id),
        1,
        "the next spyc has the call once"
    );
}

/// The agent's call reaches the proxy after its spyc has gone and before the
/// proxy has word of it: written to a closed connection, it goes on.
#[test]
fn a_call_taken_up_just_after_its_spyc_went_reaches_the_next_one_once() {
    let dir = home();
    let mcp = dir.path().join("spyc.sock");
    let later = spycs(&mcp, vec![serves]);
    let jar = later_lookup(dir.path(), Vec::new(), later_fields(&mcp));
    let (mut agent, first) = Stepped::start(&jar);
    drop(first);
    let end = agent.end();
    agent.say(&call(&json!(5), "create_worktree"));
    agent.proxy.takes(end).unwrap();
    agent.until_answer(5);
    let read = agent.lines();
    drop(agent);
    ran_once(&read, later, 5);
}

/// The spyc goes with part of a call read: it had no whole call to run, so the
/// call goes on.
#[test]
fn a_call_its_spyc_had_part_of_reaches_the_next_one_once() {
    let dir = home();
    let mcp = dir.path().join("spyc.sock");
    let later = spycs(&mcp, vec![serves]);
    let jar = later_lookup(dir.path(), Vec::new(), later_fields(&mcp));
    let (mut agent, mut first) = Stepped::start(&jar);
    agent.say(&long_call(5));
    first.read_exact(&mut [0; 1000]).unwrap();
    drop(first);
    agent.until_answer(5);
    let read = agent.lines();
    drop(agent);
    ran_once(&read, later, 5);
}

/// A spyc that reads nothing holds up the write of a long call, and stays so
/// as its side of the connection ends: the write ends with the connection the
/// proxy shuts, and the call goes on.
#[test]
fn a_write_held_by_a_spyc_that_reads_nothing_ends_as_the_proxy_follows() {
    let dir = home();
    let mcp = dir.path().join("spyc.sock");
    let later = spycs(&mcp, vec![serves]);
    let jar = later_lookup(dir.path(), Vec::new(), later_fields(&mcp));
    let (mut agent, first) = Stepped::start(&jar);
    agent.say(&long_call(5));
    let first = first.into_inner();
    let held = || rustix::io::ioctl_fionread(&first).unwrap();
    let mut had = 0;
    crate::patience::until("the write to wait", LOOK_AGAIN * 5, || {
        std::mem::replace(&mut had, held()) == had && had > 0
    });
    first.shutdown(std::net::Shutdown::Write).unwrap();
    agent.until_answer(5);
    let read = agent.lines();
    drop(agent);
    assert!(held() < 8 << 20, "premise: it never had all of the call");
    ran_once(&read, later, 5);
}

/// A call written whole, which its spyc went without reading, may have been
/// read for all the proxy knows: it goes nowhere.
#[test]
fn a_call_written_whole_and_never_read_is_told_its_outcome_is_unknown() {
    let dir = home();
    let mcp = dir.path().join("spyc.sock");
    let later = spycs(&mcp, vec![serves]);
    let jar = later_lookup(dir.path(), Vec::new(), later_fields(&mcp));
    let (mut agent, first) = Stepped::start(&jar);
    let lost = call(&json!(5), "create_worktree");
    agent.say(&lost);
    let whole = lost.to_string().len() as u64;
    crate::patience::until("the call to be written", LOOK_AGAIN, || {
        rustix::io::ioctl_fionread(first.get_ref()).unwrap() > whole
    });
    drop(first);
    agent.until_answer(5);
    agent.say(&json!({"jsonrpc": "2.0", "id": 6, "method": "ping"}));
    agent.until_answer(6);
    let read = agent.lines();
    drop(agent);
    let heard = later.join().unwrap();
    assert_eq!(calls_with(&heard[0], &json!(5)), 0, "it went again");
    let answers = answers_to(&read, &json!(5));
    assert_eq!(answers.len(), 1, "{answers:?}");
    assert!(told_unknown(answers[0]), "{}", answers[0]);
}

/// The spyc a call goes on to goes too: the call goes no further. Its outcome
/// is unknown when that spyc had all of it, and it didn't run when that one
/// had a part.
#[test]
fn a_call_sent_on_whose_next_spyc_goes_too_reaches_no_third() {
    let nexts: [(Serve, bool); 2] = [(hears_a_part, false), (hears_one, true)];
    for (next, whole) in nexts {
        let dir = home();
        let mcp = dir.path().join("spyc.sock");
        let later = spycs(&mcp, vec![next, serves]);
        let jar = later_lookup(dir.path(), Vec::new(), later_fields(&mcp));
        let (mut agent, first) = Stepped::start(&jar);
        drop(first);
        let end = agent.end();
        agent.say(&long_call(5));
        agent.proxy.takes(end).unwrap();
        agent.until_answer(5);
        let read = agent.lines();
        let answer = answers_to(&read, &json!(5))[0];
        assert_eq!(told_unknown(answer), whole, "{answer}");
        let says = answer["error"]["message"].as_str().unwrap();
        assert_eq!(says.contains("didn't run"), !whole, "{says}");
        agent.say(&json!({"jsonrpc": "2.0", "id": 6, "method": "ping"}));
        agent.until_answer(6);
        let read = agent.lines();
        drop(agent);
        assert_eq!(answers_to(&read, &json!(5)).len(), 1, "one answer");
        let heard = later.join().unwrap();
        assert_eq!(calls_with(&heard[0], &json!(5)), usize::from(whole));
        assert_eq!(calls_with(&heard[1], &json!(5)), 0, "a third had it");
    }
}

/// No spyc takes the pane within the call's wait, or there is no jar to ask:
/// the agent hears once that the call its spyc had part of didn't run.
#[test]
fn a_call_its_spyc_had_part_of_with_no_next_one_didnt_run() {
    for has_jar in [true, false] {
        let dir = home();
        let jar = later_lookup(dir.path(), Vec::new(), vec![("pid".into(), "4242".into())]);
        let (first, spyc) = UnixStream::pair().unwrap();
        let first_spyc = std::thread::spawn(move || hears_a_part(spyc));
        let mut lost = long_call(5);
        // Its wait is the proxy's shortest.
        lost["method"] = "tools/list".into();
        let begin = json!({"jsonrpc": "2.0", "id": 0, "method": "initialize", "params": {}});
        let read = proxy_over(dir.path(), first, has_jar.then_some(&jar), &[begin, lost]);
        first_spyc.join().unwrap();
        let answers = answers_to(&read, &json!(5));
        assert_eq!(answers.len(), 1, "{answers:?}");
        let says = answers[0]["error"]["message"].as_str().unwrap();
        assert!(
            says.contains("so the call didn't run: try it again"),
            "{says}"
        );
    }
}

/// The agent cancels such a call as the proxy follows for it: it reaches no
/// spyc, and is never answered. The next spyc reads in order, so a call sent
/// on has reached it by the answer to the one after.
#[test]
fn a_call_its_spyc_had_part_of_cancelled_in_the_follow_goes_nowhere() {
    let dir = home();
    let mcp = dir.path().join("spyc.sock");
    let jar = later_lookup(dir.path(), Vec::new(), later_fields(&mcp));
    let (first, spyc) = UnixStream::pair().unwrap();
    let first_spyc = std::thread::spawn(move || hears_a_part(spyc));
    let mut agent = WatchedAgent::start(dir.path(), &jar, first);
    agent.say(&json!({"jsonrpc": "2.0", "id": 0, "method": "initialize", "params": {}}));
    agent.say(&long_call(5));
    agent.logged("proxy: the spyc went", 1);
    agent.cancel(&json!(5));
    let later = spycs(&mcp, vec![serves]);
    agent.say(&call(&json!(6), "get_spyc_context"));
    assert!(agent.until_answer(&json!(6)), "{:?}", agent.read);
    let read = agent.done();
    first_spyc.join().unwrap();
    let heard = later.join().unwrap();
    assert_eq!(calls_with(&heard[0], &json!(5)), 0, "it went on");
    assert_eq!(calls_with(&heard[0], &json!(6)), 1, "premise: it reads on");
    assert!(answers_to(&read, &json!(5)).is_empty(), "{read:?}");
}

/// With no thread to write on, as when the connection can't be copied, each
/// message is counted as it is written, and one that fails isn't.
#[test]
fn a_message_written_with_no_writers_thread_is_counted_too() {
    let (ours, spyc) = crate::fork_lock::pair_unforked().unwrap();
    let end = ours.try_clone().unwrap();
    let mut up = Upstream::new(ours, IO_TIMEOUT).unwrap();
    assert_eq!([up.send("{}"), up.send("{}")], [1, 2]);
    // Not a drop alone: a program another test starts may hold a copy of it.
    crate::fork_lock::close_unforked(spyc, end);
    assert_eq!(up.send("{}"), 3);
    assert_eq!(up.end(), 2);
}

/// A message on its way out as the spyc goes counts too: the count waits for
/// the writer's thread.
#[test]
fn the_count_waits_for_a_write_under_way() {
    let (ours, _spyc) = UnixStream::pair().unwrap();
    let mut up = Upstream::new(ours, IO_TIMEOUT).unwrap();
    let whole = Arc::clone(&up.whole);
    let (ends_with_thread, writing) = mpsc::channel::<()>();
    up.writing = Some(writing);
    let writer = std::thread::spawn(move || {
        std::thread::sleep(LOOK_AGAIN * 5);
        whole.fetch_add(1, Ordering::SeqCst);
        drop(ends_with_thread);
    });
    assert_eq!(up.end(), 1);
    writer.join().unwrap();
}

/// A writer's thread that doesn't end may still write what it was given: the
/// spyc may have had all of it, so none of it goes on.
#[test]
fn a_writer_that_doesnt_end_may_have_written_all_it_was_given() {
    let (ours, _spyc) = UnixStream::pair().unwrap();
    let mut up = Upstream::new(ours, IO_TIMEOUT).unwrap();
    let (queue, _queued) = mpsc::channel();
    let (_writes_on, writing) = mpsc::channel();
    up.queue = Some(queue);
    up.writing = Some(writing);
    assert_eq!([up.send("{}"), up.send("{}")], [1, 2]);
    assert_eq!(up.end(), 2, "both may have been written");
}
