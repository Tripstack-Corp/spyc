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
//! One whose cancel was read while the loop was in a follow is never sent
//! ([`Proxy::held_back`]).
//! What goes to the spyc is written on a thread of its own
//! ([`Upstream::listen`]), so a spyc busy with a call holds up nothing else,
//! and the spyc counts as gone only when its side of the connection ends or
//! breaks.

use std::collections::VecDeque;
use std::io::{self, BufRead, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::follow::{Binding, Outgoing, PaneJar, Upstream, bind};
use super::pane_spyc::Unfound;
use super::server::{annotate_initialize, answer_in_place};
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
    /// The spyc's answer that it didn't run it, as its pane moved
    /// (`mcp::moved`): it goes on to the spyc the proxy follows to.
    not_run: Option<String>,
    /// Which of the messages sent to the spyc there it is
    /// ([`Upstream::send`]); 0 when a follow sent it as its bind.
    nth: u64,
    /// The spyc went before all of it was written, so it never ran it: it goes
    /// on as one answered "not run" does.
    unsent: bool,
}

impl Pending {
    fn is_initialize(&self) -> bool {
        self.parsed
            .as_ref()
            .is_some_and(|p| p["method"] == "initialize")
    }
}

/// The ids of the requests the agent cancelled in lines the proxy's loop
/// hasn't reached yet.
type Cancels = Arc<Mutex<Vec<Value>>>;

/// Read the agent's lines on a thread of its own, each an [`Event::Agent`].
/// The id a `notifications/cancelled` names goes on `cancels` as it is read,
/// so a follow that holds the loop up sees it ([`Proxy::gone`],
/// [`Proxy::on_agent`]).
fn read_agent<R: BufRead + Send + 'static>(mut stdin: R, tx: Sender<Event>, cancels: Cancels) {
    std::thread::spawn(move || {
        loop {
            let mut line = String::new();
            let event = match stdin.read_line(&mut line) {
                Ok(0) => {
                    mcp_log("proxy: stdin closed");
                    Event::AgentEnded(None)
                }
                Ok(_) => {
                    if line.contains("notifications/cancelled")
                        && let Some(id) = serde_json::from_str::<Value>(&line)
                            .ok()
                            .as_ref()
                            .and_then(cancelled_id)
                    {
                        lock(&cancels).push(id.clone());
                    }
                    Event::Agent(line)
                }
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

/// What a proxy starts on.
pub(super) enum Start<'a> {
    /// The spyc at the other end.
    Spyc(UnixStream),
    /// None yet that has the agent's pane.
    Alone(Alone<'a>),
}

/// How a proxy serves its agent until a spyc has the agent's pane: it looks
/// for one at each request, and answers in place, reading only, while there
/// is none (`mcp::pane_spyc`).
pub(super) struct Alone<'a> {
    pub(super) look: &'a dyn Fn() -> Result<UnixStream, Unfound>,
    /// What the last look found, the one it starts after to begin with; `None`
    /// before any. An `initialize` isn't kept waiting on a silent jar again: it
    /// is answered in place, and a spyc found later is sent it.
    pub(super) last: Option<Unfound>,
    /// The context file it answers from.
    pub(super) context: &'a Path,
}

/// [`proxy_from`] the spyc at `stream`.
#[cfg(test)]
pub(super) fn proxy_following(
    stdin_reader: impl BufRead + Send + 'static,
    stdout_writer: impl Write,
    stream: UnixStream,
    ids: (Option<&str>, Option<&Path>, Option<&Path>),
    io_timeout: Duration,
) -> anyhow::Result<()> {
    let start = Start::Spyc(stream);
    proxy_from(stdin_reader, stdout_writer, start, ids, io_timeout)
}

/// Proxy the agent's `stdin_reader` and `stdout_writer` to the spyc
/// `start` gives, naming `pane_id` and `cwd` in the `initialize` it forwards,
/// waiting at least `io_timeout` on the spyc, and following the pane's `jar`
/// to the spyc that owns it when the one it reaches goes. It ends once the
/// agent's input has ended, every request is answered and what the agent sent
/// is written ([`Upstream::finish`]). A request the spyc doesn't answer within
/// its wait ends nothing but that wait (#2076).
pub(super) fn proxy_from(
    stdin_reader: impl BufRead + Send + 'static,
    stdout_writer: impl Write,
    start: Start<'_>,
    (pane_id, cwd, jar): (Option<&str>, Option<&Path>, Option<&Path>),
    io_timeout: Duration,
) -> anyhow::Result<()> {
    let (tx, rx) = mpsc::channel();
    let (upstream, alone) = match start {
        Start::Spyc(stream) => {
            let mut upstream = Upstream::new(stream, io_timeout).map_err(|e| {
                mcp_log(&format!("proxy: stream clone failed: {e}"));
                e
            })?;
            upstream.listen(0, tx.clone());
            (Some(upstream), None)
        }
        Start::Alone(alone) => (None, Some(alone)),
    };
    let cancels = Cancels::default();
    read_agent(stdin_reader, tx.clone(), Arc::clone(&cancels));
    let mut proxy = Proxy {
        out: stdout_writer,
        upstream,
        alone,
        conn: 0,
        tx,
        binding: Binding::default(),
        jar: jar.map(PaneJar::new),
        io_timeout,
        pending: VecDeque::new(),
        cancels,
        held_back: Vec::new(),
    };
    mcp_log("proxy: ready, waiting for stdin");
    let mut agent_open = true;
    let mut failed = None;
    while agent_open || proxy.waits() {
        // A queued event comes back from `recv_timeout` past its deadline, so
        // the clock is checked first: a backlog lengthens no wait.
        if proxy
            .pending
            .front()
            .and_then(|p| p.until)
            .is_some_and(|until| Instant::now() >= until)
        {
            proxy.timed_out()?;
            continue;
        }
        let event = match proxy.pending.front().and_then(|p| p.until) {
            Some(until) => match rx.recv_timeout(until.saturating_duration_since(Instant::now())) {
                Ok(event) => event,
                Err(RecvTimeoutError::Timeout) => {
                    proxy.timed_out()?;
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
            Event::AgentEnded(Some(e)) => {
                failed = Some(e);
                break;
            }
            Event::Spyc { conn, msg } if conn == proxy.conn => proxy.on_spyc(&msg)?,
            Event::SpycGone { conn, error } if conn == proxy.conn => proxy.gone(&error)?,
            // From a connection the proxy has left.
            Event::Spyc { .. } | Event::SpycGone { .. } => {}
        }
    }
    if let Some(upstream) = proxy.upstream.take() {
        upstream.finish();
    }
    failed.map_or(Ok(()), |e| Err(e.into()))
}

/// What a follow reached.
enum Reached {
    /// No spyc took the pane within the wait.
    Nothing,
    /// A spyc, bound.
    Spyc,
    /// A spyc, bound by the agent's `initialize`, and its answer to it.
    Answered(String),
}

/// The proxy's state between events.
pub(super) struct Proxy<'a, W: Write> {
    out: W,
    upstream: Option<Upstream>,
    /// Until a spyc has the agent's pane, when it started with none.
    alone: Option<Alone<'a>>,
    /// Which connection `upstream` is, so what an earlier one sent is left.
    conn: u64,
    tx: Sender<Event>,
    binding: Binding,
    jar: Option<PaneJar<'a>>,
    io_timeout: Duration,
    /// The agent's requests waiting for replies, in the order sent.
    pending: VecDeque<Pending>,
    cancels: Cancels,
    /// The ids on `cancels` as the last follow ended: a request with one of
    /// them, reached before its cancel's line is, was cancelled in the follow,
    /// and is never sent (#2144). The rest of `cancels` holds nothing back: a
    /// call and its cancel both go to a spyc that stayed.
    held_back: Vec<Value>,
}

impl<W: Write> Proxy<'_, W> {
    /// Pass `msg` from the agent to the spyc. A request that waits for a
    /// follow, with no spyc there, and that the agent cancels in that wait is
    /// never sent (#2132), nor is one it cancelled while the proxy followed
    /// for an earlier one ([`Self::held_back`]), but for an `initialize`,
    /// which MCP lets no client cancel and which binds the session. An
    /// `initialize` given up here is still the session's bind
    /// ([`Binding::let_go`]).
    pub(super) fn on_agent(&mut self, msg: &str) -> io::Result<()> {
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
                // Its line is reached: one cancel fewer to come.
                take_one(&mut lock(&self.cancels), cancelled);
                take_one(&mut self.held_back, cancelled);
            }
            self.binding.sent(msg, parsed.as_ref());
            return self.send_once(msg);
        }
        let id = parsed
            .as_ref()
            .and_then(|p| p.get("id").cloned())
            .unwrap_or(Value::Null);
        if !out.is_initialize() && self.held_back.contains(&id) {
            mcp_log("proxy: a request the agent cancelled in a follow before it isn't sent on");
            return Ok(());
        }
        let mut answered = None;
        let followed = if self.upstream.is_none() {
            let opening = out.is_initialize().then_some(msg);
            let reached = if let Some(alone) = &self.alone {
                if out.is_initialize() && alone.last == Some(Unfound::SilentJar) {
                    Reached::Nothing
                } else {
                    self.look(opening)?
                }
            } else {
                let until = Instant::now() + self.wait_for(parsed.as_ref());
                self.follow(true, until, opening)?
            };
            if out.is_initialize() && !matches!(reached, Reached::Answered(_)) {
                self.binding.let_go(msg);
            }
            if !matches!(reached, Reached::Answered(_)) && self.cancelled_in_follow(&id) {
                return Ok(());
            }
            match reached {
                Reached::Nothing if self.alone.is_some() => {
                    return self.answer_alone(msg, out.is_initialize());
                }
                Reached::Nothing => {
                    return self.unanswered(
                        &id,
                        "spyc isn't running for this pane; the next call tries again",
                    );
                }
                Reached::Spyc => {}
                Reached::Answered(answer) => answered = Some(answer),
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
            not_run: None,
            nth: 0,
            unsent: false,
        });
        self.start_clock();
        if let Some(answer) = answered {
            // The follow sent it as its bind: the spyc's answer is the agent's.
            return self.on_spyc(&answer);
        }
        let nth = to_spyc(self.upstream.as_mut(), msg);
        if let Some(p) = self.pending.back_mut() {
            p.nth = nth;
        }
        Ok(())
    }

    /// Send a message that gets no reply to the spyc there now, following the
    /// jar once when there is none. A proxy still alone sends it nowhere: the
    /// next request looks for a spyc, which gets what binds the session then.
    fn send_once(&mut self, msg: &str) -> io::Result<()> {
        if self.alone.is_some() {
            return Ok(());
        }
        if self.upstream.is_none()
            && matches!(self.follow(false, Instant::now(), None)?, Reached::Nothing)
        {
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
    /// with its id, or, with none or a null one, or not parsing, the oldest
    /// whose id is null or didn't parse, once the null-id replies the spyc
    /// owes requests whose wait ran out are dropped. A null-id reply never
    /// answers a request with an id: an older spyc answers the agent's
    /// null-id response with one (#2128). A reply to no waiting request, or
    /// to one the agent cancelled, is dropped.
    fn on_spyc(&mut self, msg: &str) -> io::Result<()> {
        let parsed = serde_json::from_str::<Value>(msg).ok();
        if parsed.as_ref().is_some_and(|p| p.get("method").is_some()) {
            return to_agent(&mut self.out, msg);
        }
        let id = parsed
            .as_ref()
            .and_then(|p| p.get("id"))
            .filter(|id| !id.is_null());
        if id.is_none()
            && self
                .upstream
                .as_mut()
                .is_some_and(Upstream::settles_owed_null)
        {
            mcp_log("proxy: dropped a late null-id reply to a request whose wait ran out");
            return Ok(());
        }
        let answers = match id {
            Some(id) => {
                let at = self.pending.iter().position(|p| &p.id == id);
                if let Some(p) = at.and_then(|i| self.pending.get_mut(i))
                    && parsed.as_ref().is_some_and(super::moved::says_not_run)
                    && !p.followed
                    && !p.cancelled
                {
                    // The spyc goes next: `gone` sends it on.
                    mcp_log("proxy: the spyc didn't run a request, as its pane moved");
                    p.not_run = Some(msg.to_owned());
                    return Ok(());
                }
                at
            }
            None => self.pending.iter().position(|p| p.id.is_null()),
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

    /// The spyc went. A request that it may have read is never sent again, to
    /// it or to another (#1989): it may have run it, and a call sent twice runs
    /// twice. The agent hears at once, before any follow, that its outcome is
    /// unknown (#2063). Three kinds go on, and for those alone the proxy
    /// follows the pane's jar here to the spyc that owns it now; with none, the
    /// agent's next message has it follow. An `initialize` goes on, as a follow
    /// replays it to every spyc it reaches, but not one sent after a follow, or
    /// with no jar to follow; one no spyc has answered is the follow's bind, so
    /// a spyc that refuses it is passed by within its wait. A request the spyc
    /// answered "not run", by its id, before it went, as its pane had moved,
    /// goes on once to the spyc followed to (#2107); with none to go to, that
    /// answer is the agent's. So does a request never written whole, as when
    /// the agent sent it just after the spyc went: that spyc can't have run it
    /// ([`Upstream::end`]). One the agent cancelled is let go, and so is one it
    /// cancels as the proxy follows, never sent on nor answered. An
    /// `initialize` given up any of these ways is still the session's bind
    /// ([`Binding::let_go`]).
    fn gone(&mut self, error: &io::Error) -> io::Result<()> {
        mcp_log(&format!("proxy: the spyc went: {error}"));
        let whole = (self.upstream.take())
            .and_then(Upstream::end)
            .unwrap_or(u64::MAX);
        let mut chased = VecDeque::new();
        for mut p in std::mem::take(&mut self.pending) {
            p.unsent = p.nth > whole;
            let goes_on = p.not_run.is_some() || ((p.is_initialize() || p.unsent) && !p.followed);
            if goes_on && !p.cancelled && self.jar.is_some() {
                chased.push_back(p);
                continue;
            }
            if p.is_initialize() {
                self.binding.let_go(&p.text);
            }
            if p.cancelled {
                continue;
            }
            self.give_up(&p, ENDED)?;
        }
        let mut answered = None;
        while let Some(first) = chased.front() {
            let until = Instant::now() + self.wait_for(first.parsed.as_ref());
            let opening = first.is_initialize().then(|| first.text.clone());
            match self.follow(true, until, opening.as_deref())? {
                Reached::Nothing => {}
                Reached::Spyc => break,
                Reached::Answered(answer) => {
                    answered = Some(answer);
                    break;
                }
            }
            if let Some(p) = chased.pop_front() {
                if p.is_initialize() {
                    self.binding.let_go(&p.text);
                }
                if self.cancelled_in_follow(&p.id) {
                    continue;
                }
                self.give_up(&p, NO_SPYC)?;
            }
        }
        // The follow sent the first, the agent's `initialize`, as its bind:
        // the spyc's answer to it is the agent's.
        if let Some(answer) = answered
            && let Some(mut p) = chased.pop_front()
        {
            p.not_run = None;
            p.followed = true;
            self.pending.push_back(p);
            self.on_spyc(&answer)?;
        }
        for mut p in chased {
            if self.cancelled_in_follow(&p.id) {
                continue;
            }
            if p.not_run.take().is_some() || p.unsent {
                mcp_log("proxy: a request the spyc that went didn't run goes on, once");
            }
            p.followed = true;
            p.unsent = false;
            p.until = None;
            self.pending.push_back(p);
        }
        self.start_clock();
        for p in &mut self.pending {
            p.nth = to_spyc(self.upstream.as_mut(), &p.text);
        }
        Ok(())
    }

    /// Answer `p`, whose spyc went and which goes to no other: with that spyc's
    /// "not run", that it didn't run when none had all of it, or that its
    /// outcome is unknown, `lost` saying what happened to it.
    fn give_up(&mut self, p: &Pending, lost: &str) -> io::Result<()> {
        match &p.not_run {
            Some(answer) => to_agent(&mut self.out, answer),
            None if p.unsent => self.unanswered(&p.id, UNSENT),
            None => self.unanswered(&p.id, &outcome_unknown(lost)),
        }
    }

    /// Whether the agent cancelled its request `id` in a line the loop hasn't
    /// reached, as the proxy followed for it: the reader has put the id on
    /// `cancels`. Such a request is never sent on and gets no answer, as MCP
    /// asks none for a cancelled request.
    fn cancelled_in_follow(&self, id: &Value) -> bool {
        let cancelled = lock(&self.cancels).contains(id);
        if cancelled {
            mcp_log("proxy: a request the agent cancelled as the proxy followed isn't sent on");
        }
        cancelled
    }

    /// Connect to the spyc that owns the pane's jar now, asking until
    /// `until`; `needed` for a request that can't be served without one.
    /// `opening` is the agent's `initialize` when it waits on this follow:
    /// with none answered to replay, it is the bind ([`PaneJar::follow`]).
    /// What the spyc sends unasked as it binds goes to the agent. The cancels
    /// read by its end are [`Self::held_back`].
    fn follow(
        &mut self,
        needed: bool,
        until: Instant,
        opening: Option<&str>,
    ) -> io::Result<Reached> {
        let mut unasked = Vec::new();
        let found = self.jar.as_mut().and_then(|jar| {
            jar.follow(
                &self.binding,
                opening,
                self.io_timeout,
                until,
                needed,
                &mut unasked,
            )
        });
        self.reached(found, &unasked)
    }

    /// Look once for the spyc that has the agent's pane, and bind to it as
    /// [`Self::follow`] does.
    fn look(&mut self, opening: Option<&str>) -> io::Result<Reached> {
        let mut unasked = Vec::new();
        let found = (self.alone.as_mut())
            .and_then(|alone| (alone.look)().map_err(|why| alone.last = Some(why)).ok())
            .and_then(|stream| Upstream::new(stream, self.io_timeout).ok())
            .and_then(|up| bind(up, &self.binding, opening, self.io_timeout, &mut unasked));
        self.reached(found, &unasked)
    }

    /// Answer `msg` in place, reading only. An `initialize` answered so is
    /// replayed to the spyc a later look finds.
    fn answer_alone(&mut self, msg: &str, initialize: bool) -> io::Result<()> {
        let Some(alone) = &self.alone else {
            return Ok(());
        };
        let unfound = alone.last.unwrap_or_default();
        let Some(answer) = answer_in_place(msg, alone.context, unfound)? else {
            return Ok(());
        };
        if initialize {
            self.binding.answered(msg, &answer);
        }
        to_agent(&mut self.out, &answer)
    }

    /// Take the spyc `found`, if any, as the proxy's, and pass what it sent
    /// `unasked` to the agent.
    fn reached(
        &mut self,
        found: Option<(Upstream, Option<String>)>,
        unasked: &[String],
    ) -> io::Result<Reached> {
        self.held_back.clone_from(&lock(&self.cancels));
        for msg in unasked {
            to_agent(&mut self.out, msg)?;
        }
        let Some((mut up, answer)) = found else {
            return Ok(Reached::Nothing);
        };
        self.alone = None;
        self.conn += 1;
        up.listen(self.conn, self.tx.clone());
        self.upstream = Some(up);
        Ok(answer.map_or(Reached::Spyc, Reached::Answered))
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

    /// The oldest request's wait ran out: it is let go, its reply dropped
    /// should one come, and the next one's wait starts. The agent hears that
    /// its outcome is unknown, as the spyc may still run it, unless it
    /// cancelled it. The connection stays: a wait that runs out never says
    /// the spyc has gone, as one stopped or starved comes back (#2076). The
    /// request is never sent again (#1989). One whose id is null, or that
    /// didn't parse, is owed a null-id reply, which then answers nothing. An
    /// `initialize` let go is still the session's bind, which a follow
    /// replays as it does an answered one (#2235).
    fn timed_out(&mut self) -> io::Result<()> {
        let Some(p) = self.pending.pop_front() else {
            return Ok(());
        };
        if p.is_initialize() {
            self.binding.let_go(&p.text);
        }
        if p.id.is_null()
            && let Some(up) = self.upstream.as_mut()
        {
            up.owes_null_reply();
        }
        self.start_clock();
        if p.cancelled {
            mcp_log("proxy: a cancelled request's wait ran out; the next one's starts");
            return Ok(());
        }
        mcp_log("proxy: the spyc didn't answer within the request's wait");
        self.unanswered(&p.id, &outcome_unknown(TIMED_OUT))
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

#[cfg(test)]
impl<'a, W: Write> Proxy<'a, W> {
    /// A proxy at the spyc at `stream`, following `jar`, for a test that
    /// takes what wakes it from the other end of `tx` ([`Self::takes`]).
    pub(super) fn at(
        out: W,
        stream: UnixStream,
        jar: &'a Path,
        tx: Sender<Event>,
        io_timeout: Duration,
    ) -> Self {
        let mut upstream = Upstream::new(stream, io_timeout).unwrap();
        upstream.listen(0, tx.clone());
        Self {
            out,
            upstream: Some(upstream),
            alone: None,
            conn: 0,
            tx,
            binding: Binding::default(),
            jar: Some(PaneJar::new(jar)),
            io_timeout,
            pending: VecDeque::new(),
            cancels: Cancels::default(),
            held_back: Vec::new(),
        }
    }

    /// Act on `event`, a spyc's, as the loop does.
    pub(super) fn takes(&mut self, event: Event) -> io::Result<()> {
        match event {
            Event::Spyc { conn, msg } if conn == self.conn => self.on_spyc(&msg),
            Event::SpycGone { conn, error } if conn == self.conn => self.gone(&error),
            _ => Ok(()),
        }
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
/// No spyc had all of the request, so none ran it.
const UNSENT: &str =
    "spyc's connection ended before this call reached it, so the call didn't run: try it again";
/// No spyc took the pane back within the wait of an `initialize`.
const NO_SPYC: &str =
    "spyc's connection ended during this call and no spyc took this pane back in time";
/// The spyc didn't answer within the request's wait.
const TIMED_OUT: &str = "spyc did not respond to this call within its wait";

/// `cancels`, locked: a list of ids is whole whatever panicked.
fn lock(cancels: &Cancels) -> std::sync::MutexGuard<'_, Vec<Value>> {
    cancels.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Take one `id` off `ids`, if it is there: an id is on a list of cancels
/// once for each line that cancels it.
fn take_one(ids: &mut Vec<Value>, id: &Value) {
    if let Some(at) = ids.iter().position(|on| on == id) {
        ids.remove(at);
    }
}

/// The request `msg` cancels, when it is `notifications/cancelled`. One with
/// an id of its own is no notification, and cancels nothing.
pub(super) fn cancelled_id(msg: &Value) -> Option<&Value> {
    (msg["method"] == "notifications/cancelled" && msg.get("id").is_none())
        .then(|| msg["params"].get("requestId"))
        .flatten()
}

/// Send `text` to the spyc `upstream` reaches, if any: which of the messages
/// sent to it that is ([`Upstream::send`]).
fn to_spyc(upstream: Option<&mut Upstream>, text: &str) -> u64 {
    upstream.map_or(0, |up| up.send(text))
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
