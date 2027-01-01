//! The calls of one connection that wait in the loop (`wait_for_scope_clear`),
//! and the lock its messages are written under (#817). A thread of its own
//! waits for each such call's answer, so the connection's thread reads on: it
//! answers other calls meanwhile, and sees a cancel and the connection's end
//! as they come.
//!
//! A call is on [`Line`]'s list until its answer is written or it is ended,
//! and whoever takes it off decides what the agent hears. The answer takes it
//! off and is written whole under the one lock, so a cancel comes before the
//! answer, and nothing is written, or after all of it, and does nothing. The
//! loop is told of each call that ended without its answer
//! (`McpCommand::WaitEnded`), and drops it from its own list.

use std::io::{self, Write};
use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::Duration;

use serde_json::Value;

use super::framing::{send_tool_error, send_tool_result};
use super::mcp_log;
use super::protocol::tell;
use super::proxy::cancelled_id;
use crate::mcp_cmd::{McpCommand, McpRequest, McpResponse};

/// The calls one connection may have waiting: each has a thread.
const MOST: usize = 8;

/// The threads one connection's calls may have, a cancelled call's included,
/// which stays until the loop hears.
const THREADS_MOST: usize = 2 * MOST;

/// Numbers each waiting call, for the loop to know it by.
static NEXT_CALL: AtomicU64 = AtomicU64::new(1);

/// A connection's writing end and its waiting calls. The connection's thread
/// alone keeps it: a waiting call's thread holds it only as it writes, so the
/// connection closes as its own thread leaves it.
#[derive(Debug)]
pub(super) struct Line {
    inner: Mutex<Inner>,
    /// Each waiting call's thread holds one too, to be counted by.
    threads: Arc<()>,
}

#[derive(Debug)]
struct Inner {
    stream: UnixStream,
    parked: Vec<Parked>,
}

/// A call that waits: the agent's id for it, and spyc's number.
#[derive(Debug)]
struct Parked {
    id: Value,
    call: u64,
}

impl Inner {
    /// `done`, or the connection ended with why not: what went out may be part
    /// of a message, and nothing may follow it.
    fn or_end<T>(&self, done: io::Result<T>) -> io::Result<T> {
        if done.is_err() {
            let _ = self.stream.shutdown(std::net::Shutdown::Both);
        }
        done
    }
}

impl Line {
    pub(super) fn new(stream: UnixStream) -> Arc<Self> {
        Arc::new(Self {
            inner: Mutex::new(Inner {
                stream,
                parked: Vec::new(),
            }),
            threads: Arc::new(()),
        })
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Where the connection's own thread writes its messages.
    pub(super) const fn writer(&self) -> Writer<'_> {
        Writer {
            line: self,
            held: None,
        }
    }

    /// Make room for the call `id` and start the thread that waits for its
    /// answer, `budget` at most: the call's number, and where the loop sends
    /// the answer. Else why the call isn't run.
    pub(super) fn admit_wait(
        self: &Arc<Self>,
        id: &Value,
        budget: Duration,
    ) -> Result<(u64, Sender<McpResponse>), String> {
        let call = NEXT_CALL.fetch_add(1, Ordering::Relaxed);
        {
            let mut line = self.lock();
            if line.parked.len() >= MOST {
                return Err(format!(
                    "not run: {MOST} calls already wait on this connection, the most that may. \
                     Cancel one, or try again once one is answered"
                ));
            }
            if Arc::strong_count(&self.threads) > THREADS_MOST {
                return Err(
                    "not run: spyc hasn't yet let go of the calls cancelled on this \
                     connection. Try again in a moment"
                        .into(),
                );
            }
            let id = id.clone();
            line.parked.push(Parked { id, call });
        }
        let (reply, answer) = channel();
        let waiting = Waiting {
            line: Arc::downgrade(self),
            id: id.clone(),
            call,
            answer,
            budget,
            _counted: Arc::clone(&self.threads),
        };
        match waiting.start_waiting() {
            Ok(()) => Ok((call, reply)),
            Err(e) => {
                self.strike_off(call);
                Err(format!("not run: {}", crate::threads::refused(&e)))
            }
        }
    }

    /// Take `call` off the list: whether it was still there.
    pub(super) fn strike_off(&self, call: u64) -> bool {
        strike(&mut self.lock().parked, call)
    }

    /// End the waiting calls `msg` cancels, when it is a cancel, and tell the
    /// loop. MCP asks for no answer to them.
    pub(super) fn hear_cancel(&self, msg: &str, cmd_tx: &Sender<McpRequest>) {
        if self.lock().parked.is_empty() {
            return;
        }
        let Ok(msg) = serde_json::from_str::<Value>(msg) else {
            return;
        };
        let Some(id) = cancelled_id(&msg) else {
            return;
        };
        let ended: Vec<Parked> = self.lock().parked.extract_if(.., |p| p.id == *id).collect();
        for Parked { call, .. } in ended {
            mcp_log("socket: a waiting call was cancelled");
            tell(cmd_tx, McpCommand::WaitEnded { call });
        }
    }

    /// The connection's thread leaves it: end every waiting call and tell the
    /// loop. With `moved`, its pane having gone to another spyc, each is
    /// answered "not run" first, so the agent's proxy sends it on there
    /// (`mcp::moved`): a wait that ended changed nothing here.
    pub(super) fn end_waits(&self, moved: bool, cmd_tx: &Sender<McpRequest>) {
        let ended = std::mem::take(&mut self.lock().parked);
        for Parked { id, call } in ended {
            if moved {
                let answered = super::moved::send_not_run(&mut self.writer(), &id);
                if let Err(e) = answered {
                    mcp_log(&format!(
                        "socket: a waiting call's \"not run\" answer wasn't written: {e}"
                    ));
                }
            }
            tell(cmd_tx, McpCommand::WaitEnded { call });
        }
    }

    /// Write `frame`, the answer to `call`, unless the call has ended.
    fn answer_wait(&self, call: u64, frame: &[u8]) -> io::Result<()> {
        let mut line = self.lock();
        if !strike(&mut line.parked, call) {
            return Ok(());
        }
        let wrote = line.stream.write_all(frame);
        line.or_end(wrote)
    }
}

fn strike(parked: &mut Vec<Parked>, call: u64) -> bool {
    let at = parked.iter().position(|p| p.call == call);
    at.map(|at| parked.swap_remove(at)).is_some()
}

/// The thread of a call that waits.
struct Waiting {
    line: Weak<Line>,
    id: Value,
    call: u64,
    answer: Receiver<McpResponse>,
    budget: Duration,
    /// Its place among [`Line`]'s threads.
    _counted: Arc<()>,
}

impl Waiting {
    fn start_waiting(self) -> io::Result<()> {
        crate::threads::refusable(std::thread::Builder::new())
            .spawn(move || self.await_answer())
            .map(drop)
    }

    /// Wait for the loop's answer and write it. A call that ended has its
    /// reply dropped by the loop, which ends the wait here too.
    fn await_answer(self) {
        let answer = self.answer.recv_timeout(self.budget).ok();
        let mut frame = Vec::new();
        let written = send_answer(&mut frame, &self.id, answer, self.budget, None).and_then(|()| {
            let line = self.line.upgrade();
            line.map_or(Ok(()), |line| line.answer_wait(self.call, &frame))
        });
        if let Err(e) = written {
            mcp_log(&format!("socket: a waiting call's answer: {e}"));
        }
    }
}

/// Answer the call `id` with the loop's `answer`, or that none came within
/// `budget`, and what may still come `later`.
pub(super) fn send_answer(
    w: &mut impl Write,
    id: &Value,
    answer: Option<McpResponse>,
    budget: Duration,
    later: Option<&str>,
) -> io::Result<()> {
    match answer {
        Some(McpResponse::Ok { message }) => send_tool_result(w, id, &message),
        Some(McpResponse::Error { message }) => send_tool_error(w, id, &message),
        None => {
            let mut why = format!("spyc did not respond within {}s", budget.as_secs());
            if let Some(later) = later {
                why.push_str(": ");
                why.push_str(later);
            }
            send_tool_error(w, id, &why)
        }
    }
}

/// Writes messages to a [`Line`], each whole: the lock is taken at a
/// message's first byte and let go at the flush that ends it.
pub(super) struct Writer<'a> {
    line: &'a Line,
    held: Option<MutexGuard<'a, Inner>>,
}

impl Write for Writer<'_> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let line = self.held.get_or_insert_with(|| self.line.lock());
        let wrote = line.stream.write(buf);
        // `write_all` tries an interrupted write again.
        match wrote {
            Err(e) if e.kind() == io::ErrorKind::Interrupted => Err(e),
            wrote => line.or_end(wrote),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        let Some(line) = self.held.take() else {
            return Ok(());
        };
        let mut stream = &line.stream;
        let flushed = stream.flush();
        line.or_end(flushed)
    }
}
