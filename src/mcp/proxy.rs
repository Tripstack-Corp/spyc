//! The stdio proxy's loop: the agent's messages to the spyc, and the spyc's to
//! the agent, each passed on as it comes (#1440). A thread reads the agent's
//! lines and another the spyc's messages, and both wake this loop through one
//! channel, so a call that waits blocks neither way: the agent's cancel, its
//! answer to a request of the spyc's and its next request reach the spyc
//! while the call runs, and the spyc's own requests and notifications reach
//! the agent. Each of the agent's requests waits for the reply with its id,
//! its wait starting once the requests before it are answered, as the spyc
//! answers them in turn. A request the agent cancels is answered no more and
//! its reply is dropped, but it stays before the requests after it until
//! that reply comes or its own wait runs out: a spyc that reads nothing while
//! a call runs reaches the next request only when the cancelled call ends.
//! What goes to the spyc is written on a thread of its own
//! ([`Upstream::listen`]), so a spyc busy with a call holds up nothing else,
//! and the spyc counts as gone only when its side of the connection ends or
//! breaks.

use std::collections::VecDeque;
use std::io::{self, BufRead, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::follow::{Binding, Outgoing, PaneJar, Upstream};
use super::server::annotate_initialize;
use super::{log_bodies, mcp_log};

/// What wakes the proxy's loop.
pub(super) enum Event {
    /// A line from the agent.
    Agent(String),
    /// The agent's input ended, or failed with the error.
    AgentEnded(Option<io::Error>),
    /// A message from the spyc on the proxy's connection `conn`.
    Spyc { conn: u64, msg: String },
    /// That connection ended or broke.
    SpycGone { conn: u64, error: io::Error },
}

/// A request of the agent's that waits for its reply.
struct Pending {
    /// Its id; null for a message that doesn't parse.
    id: Value,
    /// As sent: an `initialize` goes again to the spyc the proxy follows to.
    text: String,
    parsed: Option<Value>,
    /// When its wait runs out; set once the requests before it are answered.
    until: Option<Instant>,
    /// It was sent to a spyc the proxy had just followed to, and isn't
    /// followed again for.
    followed: bool,
    /// The agent cancelled it: it gets no answer, and its reply is dropped.
    cancelled: bool,
}

impl Pending {
    fn is_initialize(&self) -> bool {
        self.parsed
            .as_ref()
            .is_some_and(|p| p["method"] == "initialize")
    }
}

/// Read the agent's lines on a thread of its own, each an [`Event::Agent`].
fn read_agent<R: BufRead + Send + 'static>(mut stdin: R, tx: Sender<Event>) {
    std::thread::spawn(move || {
        loop {
            let mut line = String::new();
            let event = match stdin.read_line(&mut line) {
                Ok(0) => {
                    mcp_log("proxy: stdin closed");
                    Event::AgentEnded(None)
                }
                Ok(_) => Event::Agent(line),
                Err(e) => {
                    mcp_log(&format!("proxy: stdin read error: {e}"));
                    let failed = (e.kind() != io::ErrorKind::UnexpectedEof).then_some(e);
                    Event::AgentEnded(failed)
                }
            };
            let ended = matches!(event, Event::AgentEnded(_));
            if tx.send(event).is_err() || ended {
                return;
            }
        }
    });
}

/// Proxy the agent's `stdin_reader` and `stdout_writer` to the spyc at
/// `stream`, naming `pane_id` and `cwd` in the `initialize` it forwards,
/// waiting at least `io_timeout` on the spyc, and following the pane's `jar`
/// to the spyc that owns it when the one it reaches goes. It ends once the
/// agent's input has ended and every request is answered, or when the spyc
/// doesn't answer a request within its wait.
pub(super) fn proxy_following(
    stdin_reader: impl BufRead + Send + 'static,
    stdout_writer: impl Write,
    stream: UnixStream,
    (pane_id, cwd, jar): (Option<&str>, Option<&Path>, Option<&Path>),
    io_timeout: Duration,
) -> anyhow::Result<()> {
    let (tx, rx) = mpsc::channel();
    let mut upstream = Upstream::new(stream, io_timeout).map_err(|e| {
        mcp_log(&format!("proxy: stream clone failed: {e}"));
        e
    })?;
    upstream.listen(0, tx.clone());
    read_agent(stdin_reader, tx.clone());
    let mut proxy = Proxy {
        out: stdout_writer,
        upstream: Some(upstream),
        conn: 0,
        tx,
        binding: Binding::default(),
        jar: jar.map(PaneJar::new),
        io_timeout,
        pending: VecDeque::new(),
    };
    mcp_log("proxy: ready, waiting for stdin");
    let mut agent_open = true;
    while agent_open || proxy.waits() {
        // A queued event comes back from `recv_timeout` past its deadline, so
        // the clock is checked first: a backlog lengthens no wait.
        if proxy
            .pending
            .front()
            .and_then(|p| p.until)
            .is_some_and(|until| Instant::now() >= until)
        {
            if proxy.timed_out() {
                break;
            }
            continue;
        }
        let event = match proxy.pending.front().and_then(|p| p.until) {
            Some(until) => match rx.recv_timeout(until.saturating_duration_since(Instant::now())) {
                Ok(event) => event,
                Err(RecvTimeoutError::Timeout) => {
                    if proxy.timed_out() {
                        break;
                    }
                    continue;
                }
                Err(RecvTimeoutError::Disconnected) => break,
            },
            None => match rx.recv() {
                Ok(event) => event,
                Err(_) => break,
            },
        };
        match event {
            Event::Agent(line) => {
                let msg = line.trim();
                if !msg.is_empty() {
                    proxy.on_agent(&annotate_initialize(msg, pane_id, cwd))?;
                }
            }
            Event::AgentEnded(None) => agent_open = false,
            Event::AgentEnded(Some(e)) => return Err(e.into()),
            Event::Spyc { conn, msg } if conn == proxy.conn => proxy.on_spyc(&msg)?,
            Event::SpycGone { conn, error } if conn == proxy.conn => proxy.gone(&error)?,
            // From a connection the proxy has left.
            Event::Spyc { .. } | Event::SpycGone { .. } => {}
        }
    }
    Ok(())
}

/// The proxy's state between events.
struct Proxy<'a, W: Write> {
    out: W,
    upstream: Option<Upstream>,
    /// Which connection `upstream` is, so what an earlier one sent is left.
    conn: u64,
    tx: Sender<Event>,
    binding: Binding,
    jar: Option<PaneJar<'a>>,
    io_timeout: Duration,
    /// The agent's requests waiting for replies, in the order sent.
    pending: VecDeque<Pending>,
}

impl<W: Write> Proxy<'_, W> {
    /// Pass `msg` from the agent to the spyc.
    fn on_agent(&mut self, msg: &str) -> io::Result<()> {
        if log_bodies() {
            mcp_log(&format!(
                "proxy: stdin → socket ({} bytes): {msg}",
                msg.len()
            ));
        } else {
            mcp_log(&format!("proxy: stdin → socket ({} bytes)", msg.len()));
        }
        let parsed = serde_json::from_str::<Value>(msg).ok();
        let out = Outgoing {
            text: msg,
            parsed: parsed.as_ref(),
        };
        if !out.is_request() {
            if let Some(cancelled) = parsed.as_ref().and_then(cancelled_id) {
                // It keeps its place and its wait: the spyc may reach the
                // requests after it only when it ends.
                for p in self.pending.iter_mut().filter(|p| &p.id == cancelled) {
                    p.cancelled = true;
                }
            }
            self.binding.sent(msg, parsed.as_ref());
            return self.send_once(msg);
        }
        let id = parsed
            .as_ref()
            .and_then(|p| p.get("id").cloned())
            .unwrap_or(Value::Null);
        let followed = if self.upstream.is_none() {
            let until = Instant::now() + self.wait_for(parsed.as_ref());
            if !self.follow(true, until)? {
                return self.unanswered(
                    &id,
                    "spyc isn't running for this pane; the next call tries again",
                );
            }
            true
        } else {
            false
        };
        self.pending.push_back(Pending {
            id,
            text: msg.to_owned(),
            parsed,
            until: None,
            followed,
            cancelled: false,
        });
        self.start_clock();
        to_spyc(self.upstream.as_mut(), msg);
        Ok(())
    }

    /// Send a message that gets no reply to the spyc there now, following the
    /// jar once when there is none.
    fn send_once(&mut self, msg: &str) -> io::Result<()> {
        if self.upstream.is_none() && !self.follow(false, Instant::now())? {
            return Ok(());
        }
        to_spyc(self.upstream.as_mut(), msg);
        Ok(())
    }

    /// Whether a request the agent still waits on is pending.
    fn waits(&self) -> bool {
        self.pending.iter().any(|p| !p.cancelled)
    }

    /// Pass `msg` from the spyc to the agent: a reply answers the request
    /// with its id, or, with none or a null one, or not parsing, the oldest;
    /// a reply to no waiting request, or to one the agent cancelled, is
    /// dropped.
    fn on_spyc(&mut self, msg: &str) -> io::Result<()> {
        let parsed = serde_json::from_str::<Value>(msg).ok();
        if parsed.as_ref().is_some_and(|p| p.get("method").is_some()) {
            return to_agent(&mut self.out, msg);
        }
        let answers = match parsed.as_ref().and_then(|p| p.get("id")) {
            Some(id) if !id.is_null() => self.pending.iter().position(|p| &p.id == id),
            _ => (!self.pending.is_empty()).then_some(0),
        };
        let Some(answers) = answers.and_then(|i| self.pending.remove(i)) else {
            mcp_log("proxy: dropped a reply to a request it isn't waiting on");
            return Ok(());
        };
        if answers.is_initialize() {
            if let Some(up) = self.upstream.as_mut() {
                up.take_budgets(msg);
            }
            self.binding.answered(&answers.text, msg);
        }
        self.start_clock();
        if answers.cancelled {
            mcp_log("proxy: dropped the reply to a request the agent cancelled");
            return Ok(());
        }
        to_agent(&mut self.out, msg)
    }

    /// The spyc went: follow the pane's jar to the spyc that owns it now, for
    /// the requests to come. A request sent to the spyc that went is never
    /// sent again, to it or to another (#1989): that spyc may have read it and
    /// run it, and a call sent twice runs twice. The agent hears that its
    /// outcome is unknown, but for `initialize`, which a follow replays to
    /// every spyc it reaches; so does an `initialize` sent after a follow, or
    /// with no jar to follow, or that no spyc takes back within its wait. One
    /// the agent cancelled is let go.
    fn gone(&mut self, error: &io::Error) -> io::Result<()> {
        mcp_log(&format!("proxy: the spyc went: {error}"));
        self.upstream = None;
        let mut chased = VecDeque::new();
        for p in std::mem::take(&mut self.pending) {
            if p.cancelled {
                continue;
            }
            if p.followed || self.jar.is_none() {
                self.unanswered(&p.id, &outcome_unknown(ENDED))?;
            } else {
                chased.push_back(p);
            }
        }
        while let Some(first) = chased.front() {
            let until = Instant::now() + self.wait_for(first.parsed.as_ref());
            if self.follow(true, until)? {
                break;
            }
            if let Some(p) = chased.pop_front() {
                self.unanswered(&p.id, &outcome_unknown(NO_SPYC))?;
            }
        }
        for mut p in chased {
            if !p.is_initialize() {
                mcp_log("proxy: a request the spyc that went may have read isn't sent again");
                self.unanswered(&p.id, &outcome_unknown(ENDED))?;
                continue;
            }
            p.followed = true;
            p.until = None;
            self.pending.push_back(p);
        }
        self.start_clock();
        for p in &self.pending {
            to_spyc(self.upstream.as_mut(), &p.text);
        }
        Ok(())
    }

    /// Connect to the spyc that owns the pane's jar now, asking until
    /// `until`; `needed` for a request that can't be served without one.
    /// What it sends as it binds goes to the agent.
    fn follow(&mut self, needed: bool, until: Instant) -> io::Result<bool> {
        let mut unasked = Vec::new();
        let found = self.jar.as_mut().and_then(|jar| {
            jar.follow(&self.binding, self.io_timeout, until, needed, &mut unasked)
        });
        for msg in &unasked {
            to_agent(&mut self.out, msg)?;
        }
        let Some(mut up) = found else {
            return Ok(false);
        };
        self.conn += 1;
        up.listen(self.conn, self.tx.clone());
        self.upstream = Some(up);
        Ok(true)
    }

    /// Start the oldest request's wait, when it hasn't started.
    fn start_clock(&mut self) {
        let wait = match self.pending.front() {
            Some(head) if head.until.is_none() => self.wait_for(head.parsed.as_ref()),
            _ => return,
        };
        if let Some(head) = self.pending.front_mut() {
            head.until = Some(Instant::now() + wait);
        }
    }

    /// How long the spyc there now may take over `request`.
    fn wait_for(&self, request: Option<&Value>) -> Duration {
        super::deadline::proxy_wait(
            request.unwrap_or(&Value::Null),
            self.io_timeout,
            self.upstream.as_ref().and_then(Upstream::budgets),
        )
    }

    /// The oldest request's wait ran out. One the agent cancelled is let go,
    /// and the next one's wait starts. For any other the agent gets an error
    /// saying its outcome is unknown, as the spyc may still run it, and the
    /// proxy ends: true.
    fn timed_out(&mut self) -> bool {
        let Some(p) = self.pending.pop_front() else {
            return true;
        };
        if p.cancelled {
            mcp_log("proxy: a cancelled request's wait ran out; the next one's starts");
            self.start_clock();
            return false;
        }
        mcp_log("proxy: the spyc didn't answer within the request's wait");
        let _ = self.unanswered(&p.id, &outcome_unknown(TIMED_OUT));
        true
    }

    /// Answer the agent's request `id` with an error saying `why`, so its
    /// call returns rather than hangs.
    fn unanswered(&mut self, id: &Value, why: &str) -> io::Result<()> {
        let err = json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": { "code": -32000, "message": why },
        });
        writeln!(self.out, "{err}")?;
        self.out.flush()
    }
}

/// What the agent hears for a request the proxy won't send again or wait on
/// any longer: `lost`, what happened to it, and that its outcome is unknown.
fn outcome_unknown(lost: &str) -> String {
    format!(
        "{lost}, so whether the call took effect is unknown: check before trying it again \
         (list_worktrees and list_scopes show what it made)"
    )
}

/// The request was sent to the spyc that went.
const ENDED: &str = "spyc's connection ended during this call";
/// No spyc took the pane back within the request's wait.
const NO_SPYC: &str =
    "spyc's connection ended during this call and no spyc took this pane back in time";
/// The spyc didn't answer within the request's wait.
const TIMED_OUT: &str = "spyc did not respond to this call within its wait";

/// The request `msg` cancels, when it is `notifications/cancelled`.
fn cancelled_id(msg: &Value) -> Option<&Value> {
    (msg["method"] == "notifications/cancelled")
        .then(|| msg["params"].get("requestId"))
        .flatten()
}

/// Send `text` to the spyc `upstream` reaches, if any. A send that fails
/// means its writer's thread has ended on a broken connection, whose reader
/// says so with an [`Event::SpycGone`].
fn to_spyc(upstream: Option<&mut Upstream>, text: &str) {
    if let Some(up) = upstream
        && let Err(e) = up.send(text)
    {
        mcp_log(&format!("proxy: the spyc's writer has ended: {e}"));
    }
}

/// Write `msg`, from the spyc, to the agent, newline-delimited as Claude Code
/// expects.
fn to_agent(stdout_writer: &mut impl Write, msg: &str) -> io::Result<()> {
    if log_bodies() {
        mcp_log(&format!(
            "proxy: socket → stdout ({} bytes): {}",
            msg.len(),
            msg
        ));
    } else {
        mcp_log(&format!("proxy: socket → stdout ({} bytes)", msg.len()));
    }
    writeln!(stdout_writer, "{msg}")?;
    stdout_writer.flush()
}
