//! Random orders of an agent's messages and its spycs' ends, against a plain
//! model: what each spyc had whole, told from the bytes it read. A call never
//! runs twice, the agent hears of each once, and what it hears is true.

#![cfg(test)]

use std::collections::VecDeque;
use std::io::{Read as _, Write as _};
use std::net::Shutdown;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::Duration;

use serde_json::{Value, json};

use super::super::{SocketAgent, not_run};
use super::{
    IO_TIMEOUT, LaterLookup, Proxy, Read, Stepped, agent_read, home, initialized, later_fields,
    later_lookup, send_message, told_unknown,
};

/// The orders each test runs, by their seeds.
const ORDERS: u64 = 150;
/// The most bytes a spyc that goes reads, and the longest message: more than
/// a connection holds, so some writes wait.
const LONG: u64 = 300_000;
/// How long the agent waits for word before it says more: its pace, never a
/// verdict.
const PACE: Duration = Duration::from_millis(5);

struct Dice(u64);

impl Dice {
    /// The next of the seed's numbers, under `sides` (splitmix64).
    fn roll(&mut self, sides: u64) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        (z ^ (z >> 31)) % sides
    }

    /// A length: most of them short.
    fn length(&mut self) -> usize {
        let most = [40, 400, 9_000, LONG][self.roll(4) as usize];
        self.roll(most) as usize
    }
}

/// How a spyc goes, once it has read its bytes.
#[derive(Clone, Copy, PartialEq)]
enum End {
    /// Its side of the connection ends and it reads on, so all that reached
    /// it is known.
    Shuts,
    /// Its side ends and it reads nothing, so a write that waits waits on;
    /// what reached it is read once all is over.
    Stalls,
    /// It closes the connection, whatever is unread.
    Drops,
    /// Its pane moves: it answers the next request "not run", and closes.
    Moves,
}

struct Life {
    reads: usize,
    end: End,
    /// Of four requests, how many it answers.
    answers: u64,
    dice: Dice,
}

/// What a spyc had whole, but for the request it answered "not run".
#[derive(Default)]
struct Had {
    whole: Vec<String>,
    /// The bytes it read, and where the next message begins in them.
    bytes: Vec<u8>,
    at: usize,
    /// The connection of one that stalled.
    stalled: Option<UnixStream>,
}

impl Had {
    /// The next message all of which was read.
    fn next(&mut self) -> Option<String> {
        let (msg, next) = framed(&self.bytes, self.at)?;
        self.at = next;
        Some(msg)
    }

    /// All that reached a spyc that stalled.
    fn in_the_end(mut self) -> Self {
        if let Some(mut conn) = self.stalled.take() {
            let _ = conn.read_to_end(&mut self.bytes);
            while let Some(msg) = self.next() {
                self.whole.push(msg);
            }
        }
        self
    }
}

/// The whole message at `at` in `bytes`, and where the next begins.
fn framed(bytes: &[u8], at: usize) -> Option<(String, usize)> {
    let rest = &bytes[at..];
    let head = rest.windows(4).take(64).position(|w| w == b"\r\n\r\n")?;
    let length = std::str::from_utf8(&rest[..head]).unwrap();
    let length: usize = (length.strip_prefix("Content-Length: ").unwrap())
        .parse()
        .unwrap();
    let body = rest.get(head + 4..head + 4 + length)?;
    let next = at + head + 4 + length;
    Some((String::from_utf8(body.to_vec()).unwrap(), next))
}

/// The id `msg` is answered under, when it is a request.
fn asks(msg: &str) -> Option<Value> {
    let Ok(parsed) = serde_json::from_str::<Value>(msg) else {
        return Some(Value::Null);
    };
    parsed.get("method").and(parsed.get("id")).cloned()
}

impl Life {
    fn roll(dice: &mut Dice, shuts: bool) -> Self {
        let end = match dice.roll(if shuts { 2 } else { 4 }) {
            0 => End::Shuts,
            1 => End::Stalls,
            2 => End::Drops,
            _ => End::Moves,
        };
        Self {
            reads: dice.length(),
            end,
            answers: dice.roll(5),
            dice: Dice(dice.roll(u64::MAX)),
        }
    }

    /// One that stays, and answers all.
    const fn stays() -> Self {
        Self {
            reads: usize::MAX,
            end: End::Drops,
            answers: 4,
            dice: Dice(0),
        }
    }

    fn hear(&mut self, conn: &mut UnixStream, msg: &str) {
        let Some(id) = asks(msg) else { return };
        let parsed = serde_json::from_str::<Value>(msg).unwrap_or_default();
        let answer = if parsed["method"] == "initialize" {
            initialized(&parsed, &["2024-11-05"], &json!({}))
        } else if self.dice.roll(4) < self.answers {
            json!({"jsonrpc": "2.0", "id": id, "result": {}})
        } else {
            return;
        };
        let _ = send_message(conn, &answer.to_string());
    }

    fn live(mut self, mut conn: UnixStream) -> Had {
        let mut had = Had::default();
        let mut chunk = vec![0; 1 << 16];
        let mut going = false;
        loop {
            let left = self.reads - had.bytes.len().min(self.reads);
            if left == 0 && !going {
                going = true;
                match self.end {
                    End::Drops => return had,
                    End::Shuts => conn.shutdown(Shutdown::Write).unwrap(),
                    End::Stalls => {
                        conn.shutdown(Shutdown::Write).unwrap();
                        had.stalled = Some(conn);
                        return had;
                    }
                    End::Moves => {}
                }
            }
            let most = if going {
                chunk.len()
            } else {
                left.min(chunk.len())
            };
            match conn.read(&mut chunk[..most]) {
                Ok(0) | Err(_) => return had,
                Ok(n) => had.bytes.extend(&chunk[..n]),
            }
            while let Some(msg) = had.next() {
                if !going {
                    self.hear(&mut conn, &msg);
                } else if self.end == End::Moves
                    && let Some(id) = asks(&msg).filter(|id| !id.is_null())
                {
                    let answer = json!({"jsonrpc": "2.0", "id": id, "error": not_run()});
                    let _ = send_message(&mut conn, &answer.to_string());
                    return had;
                }
                had.whole.push(msg);
            }
        }
    }
}

/// The spycs of one order, one after the other at `listener`, the last of them
/// staying until `over`: what each had.
fn lives(
    listener: &UnixListener,
    mut lives: VecDeque<Life>,
    over: &Arc<AtomicBool>,
) -> std::thread::JoinHandle<Vec<Had>> {
    let (listener, over) = (listener.try_clone().unwrap(), Arc::clone(over));
    std::thread::spawn(move || {
        let mut had: Vec<Had> = Vec::new();
        loop {
            let (conn, _) = listener.accept().expect("the proxy connects");
            if over.load(Ordering::SeqCst) {
                return had.into_iter().map(Had::in_the_end).collect();
            }
            had.push(lives.pop_front().unwrap_or_else(Life::stays).live(conn));
        }
    })
}

/// An agent on a proxy.
trait Agent {
    fn say(&mut self, msg: &str);
    /// Take what the spycs said, for `wait` at most.
    fn hear(&mut self, wait: Duration);
    fn lines(&mut self) -> Vec<Value>;
}

impl Agent for Stepped<'_> {
    fn say(&mut self, msg: &str) {
        self.proxy.on_agent(msg).unwrap();
    }

    fn hear(&mut self, wait: Duration) {
        while let Ok(event) = self.events.recv_timeout(wait) {
            self.proxy.takes(event).unwrap();
        }
    }

    fn lines(&mut self) -> Vec<Value> {
        Self::lines(self)
    }
}

/// The agent of a proxy that runs its own loop, and what it has read.
struct Looped {
    agent: SocketAgent,
    read: Vec<u8>,
}

impl Agent for Looped {
    fn say(&mut self, msg: &str) {
        writeln!(self.agent.writer, "{msg}").unwrap();
    }

    fn hear(&mut self, wait: Duration) {
        let from = self.agent.reader.get_mut();
        from.set_read_timeout(Some(wait.max(Duration::from_micros(1))))
            .unwrap();
        let mut chunk = [0; 4096];
        while let Ok(n) = from.read(&mut chunk) {
            assert!(n > 0, "the proxy ended");
            self.read.extend(&chunk[..n]);
        }
    }

    fn lines(&mut self) -> Vec<Value> {
        let whole = self
            .read
            .iter()
            .rposition(|b| *b == b'\n')
            .map_or(0, |n| n + 1);
        agent_read(&self.read[..whole])
    }
}

/// A request the agent made.
struct Asked {
    id: Value,
    text: String,
    cancelled: bool,
}

/// What the agents of all the orders were told, so a test that comes to none
/// of a kind fails.
#[derive(Default, Debug)]
struct Told {
    results: usize,
    unknown: usize,
    didnt_run: usize,
    refused: usize,
}

fn padded(mut msg: Value, dice: &mut Dice) -> String {
    msg["params"]["pad"] = "p".repeat(dice.length()).into();
    msg.to_string()
}

/// The agent's messages, in the seed's order, until each request is answered.
fn talk(agent: &mut impl Agent, dice: &mut Dice) -> Vec<Asked> {
    let ask = |id: i64, dice: &mut Dice| Asked {
        id: json!(id),
        text: padded(
            json!({"jsonrpc": "2.0", "id": id, "method": "tools/call",
                   "params": {"name": "create_worktree"}}),
            dice,
        ),
        cancelled: false,
    };
    let mut asked: Vec<Asked> = Vec::new();
    agent
        .say(&json!({"jsonrpc": "2.0", "id": 0, "method": "initialize", "params": {}}).to_string());
    if dice.roll(4) > 0 {
        while answers(&agent.lines(), &json!(0)).is_empty() {
            agent.hear(PACE);
        }
    }
    agent.say(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}).to_string());
    for n in 1..=3 + dice.roll(12) as i64 {
        match dice.roll(12) {
            0..=4 => {
                asked.push(ask(n, dice));
                agent.say(&asked[asked.len() - 1].text);
            }
            5 => {
                let text = format!("no JSON {n} {}", "p".repeat(dice.length()));
                agent.say(&text);
                asked.push(Asked {
                    id: Value::Null,
                    text,
                    cancelled: false,
                });
            }
            6 => agent.say(&padded(
                json!({"jsonrpc": "2.0", "method": "notifications/progress"}),
                dice,
            )),
            7 => agent.say(&json!({"jsonrpc": "2.0", "id": 900 + n, "result": {}}).to_string()),
            8 if !asked.is_empty() => {
                let one = dice.roll(asked.len() as u64) as usize;
                if !asked[one].id.is_null() {
                    asked[one].cancelled = true;
                    let cancel = json!({"jsonrpc": "2.0", "method": "notifications/cancelled",
                                        "params": {"requestId": asked[one].id}});
                    agent.say(&cancel.to_string());
                }
            }
            9 => std::thread::sleep(Duration::from_micros(dice.roll(400))),
            _ => agent.hear(Duration::from_micros(dice.roll(1_000))),
        }
    }
    // More calls, until every spyc that goes has: the last answers all. After
    // the first few, one now and then: a spyc that answers nothing goes only
    // once it has read enough, and those said as the proxy followed may all
    // have been lost with the one before.
    let mut patience = crate::patience::Patience::new("every request's answer");
    for look in 0.. {
        agent.hear(PACE);
        let read = agent.lines();
        if !waits(&read, &asked) {
            break;
        }
        patience.tick(|| {
            let lost = (asked.iter()).filter(|a| answers(&read, &a.id).is_empty());
            let lost: Vec<_> = lost.map(|a| (&a.id, a.cancelled)).collect();
            format!("no answer to {lost:?} (id, cancelled)")
        });
        if look < 12 || look % 100 == 0 {
            asked.push(ask(100 + look, dice));
            agent.say(&asked[asked.len() - 1].text);
            let fill = json!({"jsonrpc": "2.0", "method": "notifications/progress",
                              "params": {"pad": "p".repeat(LONG as usize)}});
            agent.say(&fill.to_string());
        }
    }
    asked
}

fn answers<'a>(read: &'a [Value], id: &Value) -> Vec<&'a Value> {
    super::answers_to(read, id)
}

/// Whether a request has no answer yet.
fn waits(read: &[Value], asked: &[Asked]) -> bool {
    let nulls = asked.iter().filter(|a| a.id.is_null()).count();
    answers(read, &json!(0)).is_empty()
        || answers(read, &Value::Null).len() < nulls
        || (asked.iter())
            .any(|a| !a.cancelled && !a.id.is_null() && answers(read, &a.id).is_empty())
}

/// Hold what the agent `read` against what each spyc `had`. `one`: a single
/// spyc went. `all`: all that
/// reached each one that went is known.
fn check(asked: &[Asked], read: &[Value], had: &[Had], (one, all): (bool, bool), told: &mut Told) {
    assert_eq!(
        answers(read, &json!(0)).len(),
        1,
        "one answer to initialize"
    );
    let nulls = asked.iter().filter(|a| a.id.is_null()).count();
    assert_eq!(answers(read, &Value::Null).len(), nulls, "null-id answers");
    for a in asked {
        let ran: Vec<usize> = (had.iter().enumerate())
            .flat_map(|(n, h)| h.whole.iter().filter(|m| **m == a.text).map(move |_| n))
            .collect();
        let what = a.text.get(..80).unwrap_or(&a.text);
        assert!(ran.len() < 2, "ran in {ran:?}: {what}");
        if a.id.is_null() {
            continue;
        }
        let answers = answers(read, &a.id);
        if a.cancelled {
            assert!(answers.len() < 2, "{answers:?}: {what}");
            continue;
        }
        assert_eq!(answers.len(), 1, "{answers:?}: {what}");
        let answer = answers[0];
        let says = answer["error"]["message"].as_str().unwrap_or_default();
        if answer.get("result").is_some() {
            assert_eq!(ran.len(), 1, "{answer}: {what}");
            told.results += 1;
        } else if says.contains("so the call didn't run") {
            assert_eq!(ran.len(), 0, "{answer}: {what}");
            assert!(!one, "the next spyc was there: {what}");
            told.didnt_run += 1;
        } else if says.contains("not run") {
            assert_eq!(ran.len(), 0, "{answer}: {what}");
            told.refused += 1;
        } else {
            assert!(told_unknown(answer), "{answer}: {what}");
            assert!(!all || ran.len() == 1, "it can't have run: {what}");
            told.unknown += 1;
        }
    }
    for h in had {
        let order: Vec<usize> = (h.whole.iter())
            .filter_map(|m| asked.iter().position(|a| a.text == *m))
            .collect();
        assert!(order.is_sorted(), "in the agent's order: {order:?}");
    }
}

/// One order on the agent `start` makes over its first connection.
fn order<A: Agent>(
    seed: u64,
    (mcp, listener): (&Path, &UnixListener),
    stepped: bool,
    told: &mut Told,
    start: impl FnOnce(UnixStream) -> A,
) {
    let mut dice = Dice(seed);
    let shuts = dice.roll(2) == 0;
    let going: VecDeque<Life> = (0..=dice.roll(4))
        .map(|_| Life::roll(&mut dice, shuts))
        .collect();
    let (one, all) = (going.len() == 1, shuts);
    let over = Arc::new(AtomicBool::new(false));
    let spycs = lives(listener, going, &over);
    let mut agent = start(UnixStream::connect(mcp).unwrap());
    let asked = talk(&mut agent, &mut dice);
    let read = agent.lines();
    over.store(true, Ordering::SeqCst);
    drop(agent);
    let _wake = UnixStream::connect(mcp).unwrap();
    let had = spycs.join().unwrap();
    // The loop's own waits run out on a loaded machine, a call unread then.
    check(&asked, &read, &had, (one, all && stepped), told);
}

fn orders(mut run: impl FnMut(u64, &Path, &LaterLookup, &UnixListener, &mut Told)) {
    let dir = home();
    let mcp = dir.path().join("spyc.sock");
    let listener = UnixListener::bind(&mcp).unwrap();
    let jar = later_lookup(dir.path(), Vec::new(), later_fields(&mcp));
    let mut told = Told::default();
    for seed in 0..ORDERS {
        println!("order {seed}");
        run(seed, &mcp, &jar, &listener, &mut told);
    }
    println!("{told:?}");
    // Few are refused twice, which `a_call_not_run_twice_goes_on_once` has.
    let kinds = [told.results, told.unknown, told.didnt_run];
    assert!(kinds.iter().all(|n| *n > 0), "a kind never came: {told:?}");
}

#[test]
fn no_order_of_calls_and_ends_runs_a_call_twice_or_tells_the_agent_wrong() {
    orders(|seed, mcp, jar, listener, told| {
        order(seed, (mcp, listener), true, told, |first| {
            let (tx, events) = mpsc::channel();
            let read = Read::default();
            let proxy = Proxy::at(read.clone(), first, &jar.socket, tx, IO_TIMEOUT);
            Stepped {
                proxy,
                events,
                read,
            }
        });
    });
}

/// The same with the proxy's own loop, whose agent speaks and cancels while it
/// follows.
#[test]
fn no_order_runs_a_call_twice_in_the_proxys_own_loop() {
    orders(|seed, mcp, jar, listener, told| {
        let dir = mcp.parent().unwrap();
        order(seed, (mcp, listener), false, told, |first| Looped {
            agent: SocketAgent::start(dir, jar, first),
            read: Vec::new(),
        });
    });
}
