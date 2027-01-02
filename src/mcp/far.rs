//! spyc's tools for an agent in a tab on another host (#2182).
//!
//! Each remote tab has a [`Door`]: a socket of its own here, in a directory
//! only this user can enter, which that host's ssh connection brings what
//! arrives at the tab's socket there. So the connection itself says which tab,
//! project and host asks, and nothing the far side sends is asked about it
//! (SPYC-TRAP `far-agent-bound-by-door`). A door shares no code path with the
//! local server (`super::server`): it answers what [`calls`] lists, and refuses
//! the rest.
//!
//! What comes through is another machine's, which may be hostile, so each door
//! bounds what it takes, each bound its own tab's to spend: connections open
//! at once, a message's size, requests over time, reads at once and one wait
//! at once. A connection's thread waits on nothing the loop waits for, a
//! request reaches the loop one at a time for each connection, and a malformed
//! message ends its connection without a word on the user's screen.

mod calls;
mod git;
mod reads;

use std::collections::HashMap;
use std::io;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use serde_json::Value;
use spyc_jar::awaited::AwaitedIdle;

use super::framing::read_lsp_message_within;
use super::{PROXY_IO_TIMEOUT, mcp_log};
use crate::mcp_cmd::{FarAsk, McpCommand, McpRequest, McpResponse};

/// The connections a tab's door holds at once: its agent's, its subagents' and
/// their hooks'.
const CONNECTIONS: usize = 16;
/// The longest message a far agent may send.
const MESSAGE_MOST: usize = 1024 * 1024;
/// A door's requests: so many at once, then one each [`REQUEST_EVERY`]. More
/// wait their turn on their own connections.
const REQUEST_BURST: u32 = 40;
const REQUEST_EVERY: Duration = Duration::from_millis(100);
/// How many of a tab's reads of this machine's disk go on at once, one that
/// outlived its answer included.
const READS: usize = 2;
/// How long a door waits for the loop's answer.
const LOOP_WAIT: Duration = Duration::from_secs(5);
/// The pause after an `accept` that failed, as when no descriptor is left.
const ACCEPT_RETRY: Duration = Duration::from_millis(50);

/// The tab a door is for, as this spyc knows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FarCaller {
    pub pane_id: String,
    pub host: String,
    /// The directory there its program started in, when that is known whole.
    pub cwd: Option<String>,
}

/// A remote tab's own socket here. Dropping it closes every connection
/// through it and removes the socket.
#[derive(Debug)]
pub struct Door {
    path: PathBuf,
    inside: Arc<Inside>,
    /// Shut down to end the accepting thread, whoever else holds a copy.
    bell: UnixStream,
}

/// What a door's threads share.
#[derive(Debug)]
struct Inside {
    who: FarCaller,
    to_loop: Sender<McpRequest>,
    open: Mutex<Open>,
    requests: Pace,
    reading: AtomicUsize,
    waiting: AtomicBool,
}

/// The connections open now, by number; none is taken once `closed`.
#[derive(Debug, Default)]
struct Open {
    closed: bool,
    next: u64,
    streams: HashMap<u64, UnixStream>,
}

impl Door {
    /// Listen at `path`, in a directory of this user's alone, for the agent of
    /// `who`. Its requests go to the loop by `to_loop`.
    pub fn open(path: &Path, who: FarCaller, to_loop: Sender<McpRequest>) -> anyhow::Result<Self> {
        use anyhow::Context as _;
        use std::os::unix::fs::PermissionsExt as _;
        let at = || format!("a socket at {}", path.display());
        let dir = path.parent().context("a socket's path has a directory")?;
        crate::state::private::private_dir(dir)?;
        let listener = UnixListener::bind(path).with_context(at)?;
        // The directory lets no other user in; this says it of the socket too.
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).with_context(at)?;
        listener.set_nonblocking(true).with_context(at)?;
        let (bell, rung) = UnixStream::pair().with_context(at)?;
        let inside = Arc::new(Inside {
            who,
            to_loop,
            open: Mutex::default(),
            requests: Pace::new(REQUEST_BURST, REQUEST_EVERY),
            reading: AtomicUsize::new(0),
            waiting: AtomicBool::new(false),
        });
        let door = Self {
            path: path.to_path_buf(),
            inside: Arc::clone(&inside),
            bell,
        };
        std::thread::Builder::new()
            .name("far-agent-door".into())
            .spawn(move || accept(&listener, &rung, &inside))
            .with_context(at)?;
        Ok(door)
    }
}

impl Drop for Door {
    fn drop(&mut self) {
        let mut open = self.inside.open();
        open.closed = true;
        for stream in open.streams.values() {
            let _ = stream.shutdown(std::net::Shutdown::Both);
        }
        drop(open);
        let _ = self.bell.shutdown(std::net::Shutdown::Both);
        let _ = std::fs::remove_file(&self.path);
    }
}

/// Take what arrives at `listener` until the door's end shuts `rung` down.
fn accept(listener: &UnixListener, rung: &UnixStream, inside: &Arc<Inside>) {
    use rustix::event::{PollFd, PollFlags, poll};
    let arrivals = Pace::new(REQUEST_BURST, REQUEST_EVERY);
    loop {
        let mut fds = [
            PollFd::new(rung, PollFlags::IN),
            PollFd::new(listener, PollFlags::IN),
        ];
        match poll(&mut fds, None) {
            Ok(_) if !fds[0].revents().is_empty() => return,
            Ok(_) => {}
            Err(rustix::io::Errno::INTR) => continue,
            Err(_) => return,
        }
        arrivals.take();
        let Ok((stream, _)) = listener.accept() else {
            std::thread::sleep(ACCEPT_RETRY);
            continue;
        };
        // Refused: another user's, one past what a tab may hold, or one there
        // is no thread for. It closes, and the far side sees that.
        let uid = rustix::process::geteuid().as_raw();
        if stream.set_nonblocking(false).is_err() || !spyc_jar::jar::peer_is(&stream, uid) {
            continue;
        }
        let Some(held) = Held::take(inside, &stream) else {
            continue;
        };
        let _ = std::thread::Builder::new()
            .name("far-agent".into())
            .spawn(move || held.serve(stream));
    }
}

/// One connection's place among its door's, given up when it drops.
struct Held {
    number: u64,
    inside: Arc<Inside>,
}

impl Held {
    fn take(inside: &Arc<Inside>, stream: &UnixStream) -> Option<Self> {
        let mut open = inside.open();
        if open.closed || open.streams.len() >= CONNECTIONS {
            return None;
        }
        let number = open.next;
        open.next += 1;
        open.streams.insert(number, stream.try_clone().ok()?);
        drop(open);
        Some(Self {
            number,
            inside: Arc::clone(inside),
        })
    }

    /// Answer what comes over `stream` until it ends, or sends what isn't a
    /// message.
    fn serve(self, stream: UnixStream) {
        // A far side that reads nothing holds this thread no longer than this.
        let _ = stream.set_write_timeout(Some(PROXY_IO_TIMEOUT));
        let Ok(reads) = stream.try_clone() else {
            return;
        };
        // Waiting in no read, which can miss the door's end on macOS.
        let (mut reader, mut writer) = (io::BufReader::new(AwaitedIdle(reads)), stream);
        while let Ok(message) = read_lsp_message_within(&mut reader, MESSAGE_MOST) {
            self.inside.requests.take();
            if calls::answer(&mut writer, &message, &self.inside).is_err() {
                break;
            }
        }
        let _ = writer.shutdown(std::net::Shutdown::Both);
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        self.inside.open().streams.remove(&self.number);
    }
}

impl Inside {
    fn open(&self) -> std::sync::MutexGuard<'_, Open> {
        self.open.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// `command`'s answer from the loop, or why there is none.
    // SPYC-TRAP(far-agent-bound-by-door): the tab and the host are the door's
    // own, whatever the message named.
    fn send(&self, command: McpCommand, wait: Duration) -> Result<String, String> {
        let (reply, answered) = std::sync::mpsc::channel();
        let request = McpRequest {
            command,
            reply,
            project: None,
            pane_id: Some(self.who.pane_id.clone()),
            conn: None,
        };
        // Asked under the lock its closing takes, so no request that waited its
        // turn is sent for the program that follows in the tab.
        let open = self.open();
        if open.closed {
            return Err("this tab's way to spyc has closed".into());
        }
        let sent = self.to_loop.send(request);
        drop(open);
        sent.map_err(|_| "spyc is not running".to_string())?;
        match answered.recv_timeout(wait) {
            Ok(McpResponse::Ok { message }) => Ok(message),
            Ok(McpResponse::Error { message }) => Err(message),
            Err(_) => Err(format!("spyc did not respond within {}s", wait.as_secs())),
        }
    }

    /// The loop's JSON answer to `ask` for this door's tab.
    fn ask(&self, ask: FarAsk) -> Result<Value, String> {
        let command = McpCommand::Far {
            pane_id: self.who.pane_id.clone(),
            host: self.who.host.clone(),
            ask,
        };
        let said = self.send(command, LOOP_WAIT)?;
        serde_json::from_str(&said).map_err(|_| "spyc gave no answer".to_string())
    }

    /// A place among the tab's reads, or why there is none.
    fn read(self: &Arc<Self>) -> Result<Reading, String> {
        let taken = |n: usize| (n < READS).then_some(n + 1);
        self.reading
            .try_update(Ordering::AcqRel, Ordering::Acquire, taken)
            .map(|_| Reading(Arc::clone(self)))
            .map_err(|_| format!("this tab has {READS} reads under way: try again after them"))
    }

    /// The tab's one wait, or why it can't be had.
    fn wait(&self) -> Result<Waiting<'_>, String> {
        if self.waiting.swap(true, Ordering::AcqRel) {
            return Err("this tab waits for a scope already: one wait at a time".into());
        }
        Ok(Waiting(self))
    }
}

/// A read under way: it counts until the thread that does it has ended and its
/// answer is sent.
struct Reading(Arc<Inside>);

impl Drop for Reading {
    fn drop(&mut self) {
        self.0.reading.fetch_sub(1, Ordering::AcqRel);
    }
}

struct Waiting<'a>(&'a Inside);

impl Drop for Waiting<'_> {
    fn drop(&mut self) {
        self.0.waiting.store(false, Ordering::Release);
    }
}

/// So many at once, then one at a time: it holds back whoever takes one too
/// many, and refuses nothing.
#[derive(Debug)]
struct Pace {
    burst: u32,
    every: Duration,
    /// How many may go now, and when that was last reckoned.
    left: Mutex<(u32, Instant)>,
}

impl Pace {
    fn new(burst: u32, every: Duration) -> Self {
        Self {
            burst,
            every,
            left: Mutex::new((burst, Instant::now())),
        }
    }

    fn take(&self) {
        loop {
            let mut left = self.left.lock().unwrap_or_else(PoisonError::into_inner);
            let since = left.1.elapsed();
            let earned = u32::try_from(since.as_millis() / self.every.as_millis().max(1))
                .unwrap_or(u32::MAX);
            if earned >= self.burst {
                *left = (self.burst, Instant::now());
            } else if earned > 0 {
                left.0 = left.0.saturating_add(earned).min(self.burst);
                left.1 += self.every * earned;
            }
            if left.0 > 0 {
                left.0 -= 1;
                return;
            }
            let pause = self.every.saturating_sub(left.1.elapsed());
            drop(left);
            std::thread::sleep(pause);
        }
    }
}

/// Say in spyc's MCP log that the tab `who` names has no tools, and why.
pub fn no_tools(who: &str, host: &str, why: &str) {
    let why = spyc_jar::clean::shown(why, spyc_jar::client::SHOWN_AT_MOST);
    mcp_log(&format!("far: no tools for tab {who} on {host}: {why}"));
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A request held back until after its door closed reaches no loop: the
    /// tab may run another program by then.
    #[test]
    fn a_closed_door_sends_nothing_more() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().canonicalize().unwrap();
        std::fs::set_permissions(&dir, std::os::unix::fs::PermissionsExt::from_mode(0o700))
            .unwrap();
        let (to_loop, requests) = std::sync::mpsc::channel();
        let who = FarCaller {
            pane_id: "p".into(),
            host: "box".into(),
            cwd: None,
        };
        let door = Door::open(&dir.join("s"), who, to_loop).unwrap();
        let inside = Arc::clone(&door.inside);
        drop(door);
        let said = inside.send(McpCommand::ClearPicks, Duration::ZERO);
        assert!(said.is_err(), "{said:?}");
        assert!(requests.try_recv().is_err(), "the loop was asked");
    }

    /// What serves a far agent waits in no read, as on macOS one that waits as
    /// the door shuts the connection can miss that and wait for good: one made
    /// with nothing there fails here, and the connection would close on it.
    #[test]
    fn a_far_connection_waits_in_no_read() {
        use crate::mcp::test_support::{framed, read_byte_by_byte};
        let (to_loop, _requests) = std::sync::mpsc::channel();
        let inside = Arc::new(Inside {
            who: FarCaller {
                pane_id: "p".into(),
                host: "box".into(),
                cwd: None,
            },
            to_loop,
            open: Mutex::default(),
            requests: Pace::new(REQUEST_BURST, REQUEST_EVERY),
            reading: AtomicUsize::new(0),
            waiting: AtomicBool::new(false),
        });
        let (mut agent, stream) = UnixStream::pair().unwrap();
        let same = stream.try_clone().unwrap();
        let held = Held::take(&inside, &stream).expect("a place");
        let serving = std::thread::spawn(move || held.serve(stream));
        let ping = framed(r#"{"jsonrpc":"2.0","id":7,"method":"ping"}"#);
        read_byte_by_byte(&mut agent, &same, &ping, || serving.is_finished());
        drop(same);
        let answer = crate::mcp::framing::read_lsp_message(&mut io::BufReader::new(&agent));
        drop(agent);
        serving.join().unwrap();
        let answer = answer.expect("an agent still there was given up on");
        assert!(answer.contains(r#""id":7"#), "{answer}");
    }
}
