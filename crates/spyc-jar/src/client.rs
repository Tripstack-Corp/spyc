//! The client's end of a jar's socket: connect, `hello`, then send and receive
//! frames. One thread may read while another writes.
//!
//! An owner that must never wait on its jar splits into an [`Outbox`]: frames
//! queue for a writer thread of their own, which pings whenever it has been
//! idle, so a jar that stops reading stalls nothing but that thread.
//!
//! An owner that leaves waits for its outbox: [`Outbox::close_and_wait`]
//! ends the connection once what is queued has been written, or at its
//! bound, a jar that stopped reading, and then names the frames it didn't
//! send, by kind, for its caller to log. A process that ends straight after
//! [`Outbox::close`] ends its writer too, and what that hadn't written is
//! lost: an exit's acknowledgement, an output's, a snapshot.

use std::io;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError, mpsc};
use std::time::{Duration, Instant};

use crate::clean;
use crate::proto::{self, Msg, Role};

pub mod rest;
mod rule;
mod written;
pub use rule::{UnknownKind, met_in};

/// A jar's refusal of a `hello`: its reason (`proto::reason`) and text. A
/// caller tells "another spyc owns it" from "this token is stale" by the
/// reason, through `anyhow::Error::downcast_ref`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal {
    pub reason: u16,
    pub why: String,
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "refused: {}", clean::shown(&self.why, SHOWN_AT_MOST))
    }
}

/// The most of a refusal's text a client shows, in columns: it is cut
/// and cleaned as any name spyc didn't write ([`crate::clean::shown`]).
/// A refusal's text as a client shows it.
///
/// It is [`clean::shown`] at [`SHOWN_AT_MOST`]. Deprecated, without the
/// attribute so a caller's `-D warnings` build still passes: it stays for
/// branches written before [`clean`], and new code calls [`clean::shown`].
pub fn shown(why: &str) -> String {
    clean::shown(why, SHOWN_AT_MOST)
}

pub const SHOWN_AT_MOST: usize = 300;

impl std::error::Error for Refusal {}

pub struct Client {
    read: std::io::BufReader<UnixStream>,
    timeout: Option<Duration>,
    /// When the rest of a frame is given up, before [`REST_OF_FRAME`]
    /// ([`Client::rest_by`]).
    rest_by: Option<Instant>,
    write: Arc<Mutex<UnixStream>>,
}

/// Which of a socket's timeouts [`set_timeout`] sets.
#[derive(Clone, Copy)]
pub enum Timeout {
    Read,
    Write,
}

/// Set a timeout on a jar's socket: every one this client sets goes through
/// here (spyc's `the_client_sets_a_jar_sockets_timeouts_in_one_place`).
/// macOS refuses one with `EINVAL` once the socket's peer has closed, where
/// Linux takes it, and so does a debug build asked to
/// ([`crate::pause::refuses_timeout`]).
fn set_timeout(sock: &UnixStream, which: Timeout, wait: Duration) -> io::Result<()> {
    if crate::pause::refuses_timeout(sock) {
        return Err(io::Error::from_raw_os_error(
            rustix::io::Errno::INVAL.raw_os_error(),
        ));
    }
    match which {
        Timeout::Read => sock.set_read_timeout(Some(wait)),
        Timeout::Write => sock.set_write_timeout(Some(wait)),
    }
}

/// [`set_timeout`] on a socket whose peer may have closed first (#1940).
///
/// The refusal macOS answers then is passed over, as the read or write that
/// follows doesn't wait, and says that the connection ended, as on Linux.
/// spyc sets one so on a connection to a spyc, and the jar on its holder's.
pub fn set_timeout_unless_closed(
    sock: &UnixStream,
    which: Timeout,
    wait: Duration,
) -> io::Result<()> {
    set_timeout(sock, which, wait).or_else(|e| {
        let closed = e.raw_os_error() == Some(rustix::io::Errno::INVAL.raw_os_error());
        if closed { Ok(()) } else { Err(e) }
    })
}

/// A [`Client::split_queued`] that failed: its error, and the connection's
/// receiving half, from which what the jar sent before the failure is still
/// read.
pub struct Unsplit {
    pub rx: Receiver,
    pub error: io::Error,
}

impl std::fmt::Debug for Unsplit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Unsplit")
            .field("error", &self.error)
            .finish_non_exhaustive()
    }
}

/// How long the rest of a frame may take once its first byte is in, however
/// short the caller's wait: a jar mid-frame is writing, and only one gone
/// silent that long is given up on.
const REST_OF_FRAME: Duration = Duration::from_secs(3600);

/// The least a connection waits for its welcome.
const WELCOME_WAIT: Duration = Duration::from_secs(5);
// spyc's `a_start_whose_jar_is_slow_to_welcome_is_not_called_taken_by_a_clock`
// looks at 10 s, past this wait, or a start given up on at its end would
// pass it.
const _: () = assert!(WELCOME_WAIT.as_secs() < 10);

impl Client {
    /// Connect to the jar at `socket` as `role`, presenting its `token`, and
    /// retrying until `wait` passes so a jar still starting is waited for.
    /// Returns the jar's `Welcome`, or its refusal as an error. The welcome is
    /// waited for as long as `wait`, and never less than [`WELCOME_WAIT`]: a
    /// jar that accepted may still be busy.
    pub fn connect(
        socket: &Path,
        role: Role,
        wait: Duration,
        token: &[u8],
    ) -> anyhow::Result<(Self, Msg)> {
        Self::connect_waiting(socket, role, wait, wait.max(WELCOME_WAIT), token)
    }

    /// [`Self::connect`], with the welcome waited for on this one connection
    /// for as long as `waiting` says, asked again after each
    /// [`WELCOME_WAIT`] of silence: a jar held for its first owner starts the
    /// program before it welcomes, and a loaded machine may take a while to
    /// start it (#1473). Never gives up the connection while `waiting`
    /// holds: one given up on may already be the jar's owner, and a second
    /// would be refused for it.
    pub fn connect_while(
        socket: &Path,
        role: Role,
        wait: Duration,
        token: &[u8],
        waiting: impl FnMut() -> bool,
    ) -> anyhow::Result<(Self, Msg)> {
        Self::reach(socket, role, wait, token)?.welcome_while(waiting)
    }

    /// [`Self::connect_while`], its connection tried without waiting, and
    /// tried again while `waiting` holds, asked between tries: a socket
    /// whose backlog is full takes a blocking connect on Linux for ever. Only
    /// `waiting` ends the tries, never a count of them or a clock (#1742); the
    /// clock only paces them.
    pub fn connect_asking(
        socket: &Path,
        role: Role,
        token: &[u8],
        mut waiting: impl FnMut() -> bool,
    ) -> anyhow::Result<(Self, Msg)> {
        let stream = connect_trying(socket, &mut waiting)?;
        Self::hello(stream, role, token)?.welcome_while(waiting)
    }

    /// [`Self::connect_within`], its connection tried without waiting, as
    /// [`Self::connect_asking`]'s is: for one that must go on at `wait`,
    /// whatever the jar does. A frame begun is given up then too, until
    /// [`Self::rest_by`] says otherwise.
    pub fn connect_at_most(
        socket: &Path,
        role: Role,
        wait: Duration,
        token: &[u8],
    ) -> anyhow::Result<(Self, Msg)> {
        let until = Instant::now() + wait;
        let stream = connect_trying(socket, &mut || Instant::now() < until)?;
        let mut client = Self::hello(stream, role, token)?;
        client.rest_by(until);
        client.welcome_within(until.saturating_duration_since(Instant::now()))
    }

    /// From now on give up at `until` on a frame whose rest hasn't come:
    /// for a client that then lets go of the connection, since what was read
    /// of that frame is lost (SPYC-TRAP `jar-frame-whole`).
    pub const fn rest_by(&mut self, until: Instant) {
        self.rest_by = Some(until);
    }

    /// The welcome on this connection, waited for as long as `waiting` says,
    /// asked again after each [`WELCOME_WAIT`] of silence.
    fn welcome_while(mut self, mut waiting: impl FnMut() -> bool) -> anyhow::Result<(Self, Msg)> {
        loop {
            match self.recv(WELCOME_WAIT)? {
                Some(w @ Msg::Welcome { .. }) => return Ok((self, w)),
                Some(Msg::Refused { reason, why }) => {
                    return Err(Refusal {
                        reason,
                        why: clean::shown(&why, SHOWN_AT_MOST),
                    }
                    .into());
                }
                Some(other) => anyhow::bail!("expected a welcome, got {other:?}"),
                None if waiting() => {}
                None => anyhow::bail!("expected a welcome, got None"),
            }
        }
    }

    /// [`Self::connect`], with the welcome waited for no longer than `wait`
    /// either: for a question whose asker can't wait, and asks again later.
    pub fn connect_within(
        socket: &Path,
        role: Role,
        wait: Duration,
        token: &[u8],
    ) -> anyhow::Result<(Self, Msg)> {
        Self::connect_waiting(socket, role, wait, wait, token)
    }

    fn connect_waiting(
        socket: &Path,
        role: Role,
        wait: Duration,
        welcome: Duration,
        token: &[u8],
    ) -> anyhow::Result<(Self, Msg)> {
        Self::reach(socket, role, wait, token)?.welcome_within(welcome)
    }

    fn welcome_within(mut self, wait: Duration) -> anyhow::Result<(Self, Msg)> {
        match self.recv(wait)? {
            Some(w @ Msg::Welcome { .. }) => Ok((self, w)),
            Some(Msg::Refused { reason, why }) => Err(Refusal {
                reason,
                why: clean::shown(&why, SHOWN_AT_MOST),
            }
            .into()),
            other => Err(anyhow::anyhow!("expected a welcome, got {other:?}")),
        }
    }

    /// Connect to the jar at `socket`, retrying until `wait` passes so a jar
    /// still starting is waited for, and say `hello` as `role`.
    fn reach(socket: &Path, role: Role, wait: Duration, token: &[u8]) -> anyhow::Result<Self> {
        let until = Instant::now() + wait;
        let stream = loop {
            match UnixStream::connect(socket) {
                Ok(s) => break s,
                Err(error) if Instant::now() >= until || gone(socket, &error) => {
                    return Err(Unreached {
                        socket: socket.to_path_buf(),
                        error,
                    }
                    .into());
                }
                Err(_) => std::thread::sleep(CONNECT_RETRY),
            }
        };
        Self::hello(stream, role, token)
    }

    /// A client on `stream`, a connection made, once it has said `hello` as
    /// `role`.
    fn hello(stream: UnixStream, role: Role, token: &[u8]) -> anyhow::Result<Self> {
        let client = Self {
            read: std::io::BufReader::with_capacity(1 << 16, stream.try_clone()?),
            timeout: None,
            rest_by: None,
            write: Arc::new(Mutex::new(stream)),
        };
        client.send(&Msg::Hello {
            version: proto::VERSION,
            role,
            token: token.to_vec(),
        })?;
        Ok(client)
    }

    /// The process at the jar's end of this connection, as the kernel
    /// recorded it when it connected: the jar's own pid, with no question
    /// asked of it.
    pub fn peer_pid(&self) -> io::Result<u32> {
        crate::jar::peer_pid(self.read.get_ref())
    }

    pub fn send(&self, msg: &Msg) -> io::Result<()> {
        let mut w = self.write.lock().unwrap_or_else(PoisonError::into_inner);
        proto::write_msg(&mut *w, msg)
    }

    /// Bytes written as they are: a frame this version can't build, as a
    /// newer client would send it.
    pub fn send_raw(&self, bytes: &[u8]) -> io::Result<()> {
        use std::io::Write as _;
        let mut w = self.write.lock().unwrap_or_else(PoisonError::into_inner);
        w.write_all(bytes)?;
        w.flush()
    }

    /// The next frame, or `None` when `wait` passes before one begins. Once
    /// a frame's first byte is in, the rest is read under [`REST_OF_FRAME`]:
    /// a wait that ran out partway through would lose what was read of it
    /// (but [`Self::rest_by`], for a client done with the connection, and
    /// [`rest::while_wanted`], for a thread whose work nobody wants). A
    /// critical kind this client doesn't know closes the connection, every
    /// half of it, and is an [`UnknownKind`] (the client rule).
    pub fn recv(&mut self, wait: Duration) -> anyhow::Result<Option<Msg>> {
        use std::io::BufRead as _;
        let until = Instant::now() + wait;
        let mut left = wait;
        // SPYC-TRAP(jar-frame-whole): the wait bounds a frame's start, never
        // its rest; a timeout mid-frame loses what was read of it.
        loop {
            if self.read.buffer().is_empty() {
                // A socket takes no zero timeout: the least is a millisecond.
                // macOS refuses any timeout on a socket its peer has closed
                // (a lookup's ends with its answer), whose reads don't wait.
                if let Err(e) = self.read_timeout(left.max(crate::limits::SHORTEST_WAIT))
                    && !self.reads_at_once()
                {
                    return Err(e.into());
                }
                match self.read.fill_buf() {
                    Ok([]) => return Err(io::Error::from(io::ErrorKind::UnexpectedEof).into()),
                    Ok(_) => {}
                    Err(e)
                        if matches!(
                            e.kind(),
                            io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                        ) =>
                    {
                        return Ok(None);
                    }
                    // Linux fails a read with a timeout that a signal
                    // interrupts, `SA_RESTART` or not, and every one a stop
                    // and continue finds waiting. The connection is as it
                    // was: the wait goes on to its end, never past it.
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => {
                        left = until.saturating_duration_since(Instant::now());
                        if left.is_zero() {
                            return Ok(None);
                        }
                        continue;
                    }
                    Err(e) => return Err(e.into()),
                }
            }
            // macOS refuses a timeout on a socket its peer has closed, and
            // then the rest of the frame is in the buffer or never coming.
            let rest = self.rest_by.map_or_else(
                || wait.max(REST_OF_FRAME),
                |by| {
                    by.saturating_duration_since(Instant::now())
                        .max(crate::limits::SHORTEST_WAIT)
                },
            );
            let _ = self.read_timeout(rest::slice(rest));
            let mut frame = rest::Rest {
                read: &mut self.read,
                until: Instant::now() + rest,
            };
            match proto::read_msg(&mut frame) {
                Ok(Some(m)) => return Ok(Some(m)),
                Ok(None) => left = wait,
                // SPYC-TRAP(jar-client-rule): every client meets a critical kind
                // it doesn't know here; the rule closes the connection and names
                // the kind, and its holder connects again only when asked.
                Err(proto::ReadError::UnknownCritical(kind)) => {
                    return Err(rule::closed(self.read.get_ref(), kind).into());
                }
                Err(e) => return Err(e.into()),
            }
        }
    }

    /// Whether a read returns at once: bytes are waiting, or the peer has
    /// gone.
    fn reads_at_once(&self) -> bool {
        use rustix::event::{PollFd, PollFlags, Timespec, poll};
        let mut fds = [PollFd::new(self.read.get_ref(), PollFlags::IN)];
        let now = Timespec {
            tv_sec: 0,
            tv_nsec: 0,
        };
        poll(&mut fds, Some(&now)).is_ok_and(|n| n > 0)
    }

    fn read_timeout(&mut self, wait: Duration) -> io::Result<()> {
        if self.timeout != Some(wait) {
            set_timeout(self.read.get_ref(), Timeout::Read, wait)?;
            self.timeout = Some(wait);
        }
        Ok(())
    }

    /// Close both directions, as a crash would.
    pub fn drop_connection(self) {
        let _ = self.read.get_ref().shutdown(std::net::Shutdown::Both);
    }

    /// Split into the receiving half, for one reading thread, and a sending
    /// half any thread may clone.
    pub fn split(self) -> (Receiver, Sender) {
        let write = self_write(&self);
        (Receiver(self), Sender(write))
    }
}

impl Client {
    /// Split into the receiving half and an [`Outbox`] whose writer pings
    /// after `idle` with nothing to send, and gives up on a jar whose socket
    /// takes no bytes for `stall`. A failure gives the receiving half back
    /// with its error ([`Unsplit`]).
    pub fn split_queued(
        self,
        idle: Duration,
        stall: Duration,
    ) -> Result<(Receiver, Outbox), Unsplit> {
        let cloned = self
            .write
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .try_clone();
        let sock = match cloned.and_then(|s| set_timeout(&s, Timeout::Write, stall).map(|()| s)) {
            Ok(s) => Arc::new(s),
            Err(error) => {
                return Err(Unsplit {
                    rx: Receiver(self),
                    error,
                });
            }
        };
        let (queue, frames) = mpsc::channel();
        let queued = Arc::new(AtomicUsize::new(0));
        let writing = Arc::new(Writing::default());
        let writer = (Arc::clone(&sock), Arc::clone(&queued), Arc::clone(&writing));
        let started = crate::threads::start("jar-outbox", move || {
            let _ended = WriterEnded(&writer.2);
            write_queued(&writer.0, &frames, &writer.1, &writer.2, idle);
            // Gone before the pause, so a send after it fails.
            drop(frames);
            crate::pause::at("outbox-ended");
        });
        if let Err(error) = started {
            return Err(Unsplit {
                rx: Receiver(self),
                error,
            });
        }
        Ok((
            Receiver(self),
            Outbox {
                queue,
                sock,
                queued,
                writing,
                #[cfg(any(test, feature = "test-support"))]
                closing: Arc::default(),
                #[cfg(any(test, feature = "test-support"))]
                together: Arc::default(),
            },
        ))
    }
}

enum Queued {
    /// Whole frames, one after the other, for one write, and how long each is.
    Frames(Vec<u8>, Vec<usize>),
    Close,
}

/// The sending half of an owner's connection: [`Outbox::send`] queues and
/// returns, and one writer thread does every write.
#[derive(Clone, Debug)]
pub struct Outbox {
    queue: mpsc::Sender<Queued>,
    sock: Arc<UnixStream>,
    queued: Arc<AtomicUsize>,
    writing: Arc<Writing>,
    /// [`Outbox::close`] or [`Outbox::abort`] has been called: a test's
    /// to read.
    #[cfg(any(test, feature = "test-support"))]
    closing: Arc<std::sync::atomic::AtomicBool>,
    /// The kinds of the frames of each [`Outbox::send_all`]: a test's to read.
    #[cfg(any(test, feature = "test-support"))]
    together: Arc<Mutex<Vec<Vec<u8>>>>,
}

/// What the writer thread has left to write, by kind, and whether it has
/// ended; [`Outbox::close_and_wait`] waits on it.
#[derive(Debug, Default)]
struct Writing {
    state: Mutex<Unwritten>,
}

#[derive(Debug, Default)]
struct Unwritten {
    /// The kind of each frame queued, or refused since the writer ended, and
    /// how many bytes typed it carries, oldest first.
    kinds: std::collections::VecDeque<(u8, usize)>,
    ended: bool,
    /// An `Input` frame among `kinds` may have gone whole ([`written::write_counted`]).
    unsure: bool,
    /// Whoever waits for the writer's end: each hears it as its channel
    /// closes, a wake no look can miss, since it is set up under the lock
    /// `ended` is read under.
    waiting: Vec<mpsc::Sender<()>>,
}

/// How many bytes typed `msg` carries.
const fn typed_in(msg: &Msg) -> usize {
    match msg {
        Msg::Input { bytes } => bytes.len(),
        _ => 0,
    }
}

impl Writing {
    fn lock(&self) -> std::sync::MutexGuard<'_, Unwritten> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Marks the writer ended as its thread ends, a panic included.
struct WriterEnded<'a>(&'a Writing);

impl Drop for WriterEnded<'_> {
    fn drop(&mut self) {
        let waiting = {
            let mut state = self.0.lock();
            state.ended = true;
            std::mem::take(&mut state.waiting)
        };
        drop(waiting);
    }
}

/// The frames an outbox closed without writing, by kind, oldest first: those
/// it had queued, and those sent once its writer had ended.
///
/// A frame over the limit is in neither: its sender was told. At least these:
/// on macOS a write just after the jar shut the connection can succeed, its
/// bytes dropped (#2205).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Unsent(pub Vec<u8>);

impl Unsent {
    pub const fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Those whose loss loses anything: not an acknowledgement of output, a
    /// ping or an upgrade asked for, which a jar that never took them does
    /// without (#2498), nor a stored screen, which holds nothing the user
    /// typed (#2635).
    #[must_use]
    pub fn lost(mut self) -> Self {
        self.0.retain(|kind| !proto::spared(*kind));
        self
    }
}

impl std::fmt::Display for Unsent {
    /// `typed input, a signal`: what each was, for a user to read after "its
    /// jar never took", once each, in the order it was first queued.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut said: Vec<&str> = Vec::new();
        for &kind in &self.0 {
            let words = proto::in_words(kind);
            if !said.contains(&words) {
                said.push(words);
            }
        }
        f.write_str(&said.join(", "))
    }
}

impl std::fmt::Debug for Queued {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Frames(b, lens) => write!(f, "Frames({}, {} bytes)", lens.len(), b.len()),
            Self::Close => f.write_str("Close"),
        }
    }
}

impl Outbox {
    /// Queue `msg`. An error only when it is over the frame limit or the
    /// connection has ended; a frame refused by an ended one is named in
    /// [`Unsent`] with those queued before it (#2206).
    pub fn send(&self, msg: &Msg) -> io::Result<()> {
        let frame = proto::encode(msg);
        if frame.len() - 4 > proto::MAX_FRAME {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("a frame of {} bytes, over the limit", frame.len() - 4),
            ));
        }
        let len = frame.len();
        let kind = frame[4];
        self.queued.fetch_add(len, Ordering::AcqRel);
        // Under the lock, so the kinds queue in the order the frames do.
        let mut writing = self.writing.lock();
        writing.kinds.push_back((kind, typed_in(msg)));
        let sent = self.queue.send(Queued::Frames(frame, vec![len]));
        drop(writing);
        sent.map_err(|_| {
            self.queued.fetch_sub(len, Ordering::AcqRel);
            io::Error::from(io::ErrorKind::BrokenPipe)
        })
    }

    /// Queue `msgs` one after the other, no other sender's frame between
    /// them: a jar answers a connection's frames in order, so a frame sent
    /// between two pings has its answer between their pongs. They go in one
    /// write, so a client stopped just after a frame it sent has sent the
    /// ping that asks for its answer too (#2608). Nothing is queued when one
    /// is over the frame limit. Each one an ended connection refuses is named
    /// in [`Unsent`], as [`Self::send`]'s is.
    pub fn send_all(&self, msgs: &[Msg]) -> io::Result<()> {
        let (mut frames, mut lens) = (Vec::new(), Vec::with_capacity(msgs.len()));
        let mut kinds = Vec::with_capacity(msgs.len());
        for msg in msgs {
            let frame = proto::encode(msg);
            if frame.len() - 4 > proto::MAX_FRAME {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!("a frame of {} bytes, over the limit", frame.len() - 4),
                ));
            }
            kinds.push((frame[4], typed_in(msg)));
            lens.push(frame.len());
            frames.extend(frame);
        }
        #[cfg(any(test, feature = "test-support"))]
        self.together
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(kinds.iter().map(|(kind, _)| *kind).collect());
        let len = frames.len();
        self.queued.fetch_add(len, Ordering::AcqRel);
        let mut writing = self.writing.lock();
        writing.kinds.extend(kinds);
        let sent = self.queue.send(Queued::Frames(frames, lens));
        drop(writing);
        sent.map_err(|_| {
            self.queued.fetch_sub(len, Ordering::AcqRel);
            io::Error::from(io::ErrorKind::BrokenPipe)
        })
    }

    /// Whether an `Input` frame sent here has never gone whole, so the jar
    /// can't have acted on it: a jar acts on whole frames alone. Asked of a
    /// connection that has ended: this end closes too, and its writer, whose
    /// write then fails, is waited for up to `bound`. One still in a write
    /// then may yet send it, and one whose last write doesn't say how far it
    /// got may have.
    pub fn input_never_went(&self, bound: Duration) -> bool {
        self.close_and_wait(bound);
        let writing = self.writing.lock();
        writing.ended && !writing.unsure && writing.kinds.iter().any(|(k, _)| proto::is_input(*k))
    }

    /// How many bytes typed the `Input` frames sent here and never written
    /// whole carry, those refused once the connection had ended included.
    pub fn typed_unsent(&self) -> usize {
        self.writing.lock().kinds.iter().map(|(_, n)| n).sum()
    }

    /// The process at the jar's end of this connection, as
    /// [`Client::peer_pid`] reads it.
    pub fn peer_pid(&self) -> io::Result<u32> {
        crate::jar::peer_pid(&self.sock)
    }

    /// The bytes queued and not yet written.
    pub fn queued(&self) -> usize {
        self.queued.load(Ordering::Acquire)
    }

    /// The kind of each frame sent and not written, oldest first.
    #[cfg(any(test, feature = "test-support"))]
    pub fn queued_kinds(&self) -> Vec<u8> {
        self.writing.lock().kinds.iter().map(|(k, _)| *k).collect()
    }

    /// The kinds of the frames of each [`Self::send_all`] so far.
    #[cfg(any(test, feature = "test-support"))]
    pub fn sent_together(&self) -> Vec<Vec<u8>> {
        self.together
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Whether the connection has been told to end: [`Self::close`] or
    /// [`Self::abort`].
    #[cfg(any(test, feature = "test-support"))]
    pub fn closing(&self) -> bool {
        self.closing.load(Ordering::Acquire)
    }

    /// End the connection once what is queued has been written.
    pub fn close(&self) {
        #[cfg(any(test, feature = "test-support"))]
        self.closing.store(true, Ordering::Release);
        if self.queue.send(Queued::Close).is_err() {
            written::shut(&self.sock);
        }
    }

    /// End the connection now, as a crash would: nothing still queued is
    /// written, however much was waiting. The jar reads what was already
    /// sent, then the end.
    pub fn abort(&self) {
        written::shut(&self.sock);
        #[cfg(any(test, feature = "test-support"))]
        self.closing.store(true, Ordering::Release);
        let _ = self.queue.send(Queued::Close);
    }

    /// End the connection as its jar does when it lets spyc go: nothing here
    /// knows until it reads or writes.
    #[cfg(any(test, feature = "test-support"))]
    pub fn cut(&self) {
        let _ = self.sock.shutdown(std::net::Shutdown::Both);
    }

    /// [`Self::close`], then wait up to `bound` for the writer to have
    /// written what was queued and ended; past it, [`Self::abort`]. What
    /// it didn't write, by kind: nothing when every frame went.
    pub fn close_and_wait(&self, bound: Duration) -> Unsent {
        self.close();
        crate::pause::at("outbox-closing");
        let (end, ends) = mpsc::channel::<()>();
        let mut writing = self.writing.lock();
        if !writing.ended {
            writing.waiting.push(end);
            drop(writing);
            let _ = ends.recv_timeout(bound);
            writing = self.writing.lock();
        }
        let ended = writing.ended;
        let unsent = Unsent(writing.kinds.iter().map(|(k, _)| *k).collect());
        drop(writing);
        if !ended {
            self.abort();
        }
        unsent
    }
}

/// The writer: each queued frame in order, a ping after `idle` with none,
/// and the connection shut once a write fails or times out.
fn write_queued(
    sock: &UnixStream,
    frames: &mpsc::Receiver<Queued>,
    queued: &AtomicUsize,
    writing: &Writing,
    idle: Duration,
) {
    let mut pings = 0u64;
    loop {
        let (bytes, lens) = match frames.recv_timeout(idle) {
            Ok(Queued::Frames(bytes, lens)) => (bytes, lens),
            Err(mpsc::RecvTimeoutError::Timeout) => {
                pings += 1;
                (proto::encode(&Msg::Ping { n: pings }), Vec::new())
            }
            Ok(Queued::Close) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
        };
        crate::pause::at_once_ready("outbox-write");
        let (wrote, unsure) = written::write_counted(sock, &bytes, &lens);
        if unsure {
            writing.lock().unsure = true;
        }
        queued.fetch_sub(lens.iter().sum(), Ordering::AcqRel);
        let mut end = 0;
        for len in lens {
            end += len;
            if end <= wrote {
                writing.lock().kinds.pop_front();
            }
        }
        if wrote < bytes.len() {
            break;
        }
    }
    written::shut(sock);
}

fn self_write(c: &Client) -> Arc<Mutex<UnixStream>> {
    Arc::clone(&c.write)
}

/// Whether something accepts a connection at `socket` at once.
///
/// It never waits, so a socket whose backlog is full (a jar not accepting)
/// is answered for without the hang a blocking connect has on Linux. A
/// refusal says nothing on its own: macOS refuses a full backlog too.
pub fn answers_now(socket: &Path) -> bool {
    reach_now(socket).is_ok()
}

/// A connection to `socket` tried at once, as [`answers_now`] tries it: why
/// it failed, when it did. `ConnectionRefused` is `ECONNREFUSED`: nothing
/// listens there, or (on macOS) its backlog is full.
pub fn reach_now(socket: &Path) -> io::Result<()> {
    use rustix::net::{AddressFamily, SocketAddrUnix, SocketType};
    let addr = SocketAddrUnix::new(socket)?;
    let sock = rustix::net::socket(AddressFamily::UNIX, SocketType::STREAM, None)?;
    rustix::io::ioctl_fionbio(&sock, true)?;
    rustix::net::connect(&sock, &addr)?;
    Ok(())
}

/// A jar [`Client::connect`] couldn't reach before its wait ran out: no
/// connection was made, so none can be the jar's owner yet, and the caller
/// may try again. Found through `anyhow::Error::downcast_ref`.
#[derive(Debug)]
pub struct Unreached {
    socket: PathBuf,
    error: io::Error,
}

impl std::fmt::Display for Unreached {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "connect {}: {}", self.socket.display(), self.error)
    }
}

impl std::error::Error for Unreached {}

/// [`connect_now`], tried again while `waiting` holds.
fn connect_trying(socket: &Path, waiting: &mut impl FnMut() -> bool) -> anyhow::Result<UnixStream> {
    loop {
        match connect_now(socket) {
            Ok(stream) => return Ok(stream),
            Err(e) if !waiting() => {
                return Err(anyhow::anyhow!("connect {}: {e}", socket.display()));
            }
            Err(_) => std::thread::sleep(CONNECT_RETRY),
        }
    }
}

/// A connection to `socket` tried at once, as [`reach_now`] tries it, and
/// kept: one that would wait (a full backlog, on Linux) fails with
/// `WouldBlock`. The stream waits on its reads and writes as any other.
fn connect_now(socket: &Path) -> io::Result<UnixStream> {
    use rustix::net::{AddressFamily, SocketAddrUnix, SocketType};
    let addr = SocketAddrUnix::new(socket)?;
    // Close-on-exec, so a child started meanwhile doesn't keep the
    // connection: at once on Linux, straight after elsewhere.
    #[cfg(target_os = "linux")]
    let sock = rustix::net::socket_with(
        AddressFamily::UNIX,
        SocketType::STREAM,
        rustix::net::SocketFlags::CLOEXEC,
        None,
    )?;
    #[cfg(not(target_os = "linux"))]
    let sock = {
        let sock = rustix::net::socket(AddressFamily::UNIX, SocketType::STREAM, None)?;
        rustix::io::fcntl_setfd(&sock, rustix::io::FdFlags::CLOEXEC)?;
        sock
    };
    rustix::io::ioctl_fionbio(&sock, true)?;
    rustix::net::connect(&sock, &addr)?;
    rustix::io::ioctl_fionbio(&sock, false)?;
    Ok(UnixStream::from(sock))
}

/// Whether a refused connect to `socket` means its jar has gone: nothing
/// holds its lock, so no jar runs there, and trying again would only wait
/// out the deadline. A jar still starting holds its lock before it listens.
fn gone(socket: &Path, e: &io::Error) -> bool {
    e.kind() == io::ErrorKind::ConnectionRefused
        && crate::lock::state(socket) == crate::lock::LockState::Free
}

/// How long [`describe`] waits to reach a jar, and then for its answer.
const DESCRIBE_WAIT: Duration = Duration::from_secs(2);
/// How often [`describe`] looks for the answer.
const DESCRIBE_POLL: Duration = Duration::from_millis(200);
/// How often a client tries again to reach a jar it couldn't yet.
const CONNECT_RETRY: Duration = Duration::from_millis(10);

/// Ask the jar at `socket` to describe itself, as a [`Role::Lookup`], which
/// needs no token.
pub fn describe(socket: &Path) -> anyhow::Result<Vec<(String, String)>> {
    let (mut c, _) = Client::connect(socket, Role::Lookup, DESCRIBE_WAIT, &[])?;
    c.send(&Msg::Describe)?;
    let until = Instant::now() + DESCRIBE_WAIT;
    while Instant::now() < until {
        if let Some(Msg::Description { fields }) = c.recv(DESCRIBE_POLL)? {
            return Ok(fields);
        }
    }
    anyhow::bail!("{} didn't describe itself", socket.display())
}

/// [`describe`], each wait bounded by `wait`: an error when the jar doesn't
/// answer in time.
pub fn describe_within(socket: &Path, wait: Duration) -> anyhow::Result<Vec<(String, String)>> {
    let until = Instant::now() + wait;
    let (mut c, _) = Client::connect_within(socket, Role::Lookup, wait, &[])?;
    c.send(&Msg::Describe)?;
    loop {
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            anyhow::bail!("{} didn't describe itself", socket.display());
        }
        if let Some(Msg::Description { fields }) = c.recv(left.min(DESCRIBE_POLL))? {
            return Ok(fields);
        }
    }
}

/// The receiving half of a [`Client`].
pub struct Receiver(Client);

impl Receiver {
    pub fn recv(&mut self, wait: Duration) -> anyhow::Result<Option<Msg>> {
        self.0.recv(wait)
    }
}

/// The sending half of a [`Client`].
#[derive(Clone, Debug)]
pub struct Sender(Arc<Mutex<UnixStream>>);

impl Sender {
    /// Send over `client`'s connection from now on, every clone of this
    /// sender included, and return its receiving half: a reconnect that the
    /// rest of the client never sees.
    pub fn rebind(&self, client: Client) -> io::Result<Receiver> {
        let stream = client
            .write
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .try_clone()?;
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = stream;
        Ok(Receiver(client))
    }
}

impl Sender {
    pub fn send(&self, msg: &Msg) -> io::Result<()> {
        let mut w = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        proto::write_msg(&mut *w, msg)
    }

    /// Close the connection, which ends the receiving half too.
    pub fn close(&self) {
        let w = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let _ = w.shutdown(std::net::Shutdown::Both);
    }
}

/// A jar's token as a file holds it: the text, without surrounding
/// whitespace.
pub fn read_token_file(path: &Path) -> anyhow::Result<Vec<u8>> {
    let text = std::fs::read(path).map_err(|e| anyhow::anyhow!("read {}: {e}", path.display()))?;
    Ok(text.trim_ascii().to_vec())
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// A client on one end of a socket pair, and the jar's end.
    pub fn pair() -> (Client, UnixStream) {
        let (ours, jar) = UnixStream::pair().unwrap();
        let client = Client {
            read: std::io::BufReader::new(ours.try_clone().unwrap()),
            timeout: None,
            rest_by: None,
            write: Arc::new(Mutex::new(ours)),
        };
        (client, jar)
    }

    /// What [`next`] waits for, as the guard on its read names it.
    const NEXT: &str = "the client's next frame, or its connection's end";

    /// The client's next frame, or `None` once its connection has ended.
    pub fn next(jar: &mut UnixStream) -> Option<Msg> {
        next_within(jar, crate::patience::HANG_GUARD)
    }

    /// [`next`], a read that outlasts `guard` failing the test, which names
    /// [`NEXT`]: only the end of the connection reads as the end.
    fn next_within(jar: &mut UnixStream, guard: Duration) -> Option<Msg> {
        let mut patience = crate::patience::Patience::guarded(NEXT, guard);
        // macOS refuses a timeout on a socket whose peer has closed, whose
        // reads then don't wait.
        let _ = jar.set_read_timeout(Some(guard));
        match proto::read_msg(jar) {
            Ok(Some(msg)) => Some(msg),
            Ok(None) => panic!("the client sent a frame of a kind it doesn't know"),
            Err(proto::ReadError::Io(e)) if e.kind() == io::ErrorKind::UnexpectedEof => None,
            Err(proto::ReadError::Io(e))
                if matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                ) =>
            {
                patience.tick(String::new);
                panic!("the read of {NEXT} timed out before its guard, {guard:?}")
            }
            Err(e) => panic!("the jar's read of {NEXT}: {e}"),
        }
    }

    /// A read that times out is no end of the connection (#2055): it fails at
    /// its guard, which names what it waited for. The client here stays open
    /// and says nothing.
    #[test]
    fn a_read_that_times_out_is_never_the_connections_end() {
        let (_client, mut jar) = pair();
        let reading = std::thread::spawn(move || next_within(&mut jar, STALL));
        let failed = reading
            .join()
            .expect_err("a read that timed out was taken for the connection's end");
        let said = failed.downcast_ref::<String>().map_or("", String::as_str);
        assert!(said.contains(NEXT), "the guard named no wait: {said:?}");
    }

    /// The client rule: a client that meets a critical kind it doesn't know
    /// closes its connection, every half of it, so the jar sees it end and an
    /// owner's lease goes, and says which kind it met.
    #[test]
    fn a_critical_kind_the_client_does_not_know_closes_its_connection_and_is_named() {
        use std::io::{Read as _, Write as _};
        let (mut client, mut jar) = pair();
        // Set while the client is open: macOS refuses a timeout on a socket
        // whose peer has closed.
        jar.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        jar.write_all(&[0, 0, 0, 2, 250, proto::CRITICAL]).unwrap();
        let e = client.recv(Duration::from_secs(5)).unwrap_err();
        assert!(format!("{e:#}").contains("kind 250"), "{e:#}");
        let mut buf = [0u8; 64];
        assert!(
            matches!(jar.read(&mut buf), Ok(0)),
            "the client kept a connection it stopped reading"
        );
    }

    /// A frame as a later side would build it.
    fn frame(kind: u8, flags: u8, payload: &[u8]) -> Vec<u8> {
        let len = u32::try_from(payload.len() + 2).expect("a small frame");
        let mut f = len.to_be_bytes().to_vec();
        f.extend([kind, flags]);
        f.extend(payload);
        f
    }

    /// A later jar's `welcome`: an ancillary frame of a kind version 1
    /// doesn't know before it and after it, and its payload grown at its end.
    fn later_welcome(conn: &mut UnixStream) {
        use std::io::Write as _;
        let mut welcome = proto::encode(&Msg::Welcome {
            version: 1,
            child_pid: 4242,
            head: 0,
            base: 0,
            rows: 24,
            cols: 80,
        });
        welcome.extend(b"\x00\x03\x01later-field");
        let len = u32::try_from(welcome.len() - 4).expect("a small frame");
        welcome[..4].copy_from_slice(&len.to_be_bytes());
        conn.write_all(&frame(251, 0, b"before the welcome"))
            .unwrap();
        conn.write_all(&welcome).unwrap();
        conn.write_all(&frame(251, 0, b"after the welcome"))
            .unwrap();
    }

    /// A lookup that meets a critical kind it doesn't know before its answer
    /// keeps the client rule: it ends, naming the kind, and closes its
    /// connection, so the jar reads its end; it never hangs, and never reads
    /// on past the kind to the answer.
    #[test]
    fn a_lookup_meeting_an_unknown_critical_kind_ends_naming_it_and_closes() {
        use std::io::{Read as _, Write as _};
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("jar-later-lookup-{nanos}"));
        std::fs::create_dir_all(&dir).unwrap();
        let socket = dir.join("l.sock");
        let listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(describe(&socket).map_err(|e| format!("{e:#}")));
        });
        let (mut conn, _) = listener.accept().unwrap();
        drop(listener);
        assert!(
            matches!(next(&mut conn), Some(Msg::Hello { .. })),
            "premise: the lookup's hello"
        );
        later_welcome(&mut conn);
        assert_eq!(
            next(&mut conn),
            Some(Msg::Describe),
            "premise: the describe"
        );
        // Set while the lookup is open: macOS refuses a timeout on a socket
        // whose peer has closed.
        conn.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        conn.write_all(&frame(251, proto::CRITICAL, b"a later order"))
            .unwrap();
        let _ = proto::write_msg(
            &mut conn,
            &Msg::Description {
                fields: vec![("pid".into(), "4242".into())],
            },
        );
        // The lookup's own wait bounds it: a lookup that read on past the
        // kind answers that it got no description.
        let asked = rx
            .recv()
            .expect("the lookup's thread ended without an answer");
        let e = asked.expect_err("the lookup read on past a critical kind it doesn't know");
        assert!(
            e.contains("kind 251"),
            "the lookup didn't name the kind: {e}"
        );
        let mut buf = [0u8; 64];
        // A client that closes with the answer unread reads, on Linux, as a
        // reset: the end of its connection too.
        let ended = match conn.read(&mut buf) {
            Ok(n) => n == 0,
            Err(e) => e.kind() == std::io::ErrorKind::ConnectionReset,
        };
        assert!(ended, "the lookup kept a connection it stopped reading");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A refused connect to a jar whose lock is free gives up then: no jar
    /// runs there, and retrying only waited out the deadline (20 s for a
    /// tab taken back), so a tab whose jar died was marked `[jar lost]`
    /// that much later, and under load past what a caller waits.
    #[test]
    fn a_connect_to_a_jar_that_has_gone_gives_up_at_once() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("jar-gone-{nanos}"));
        std::fs::create_dir_all(&dir).unwrap();
        let socket = dir.join("g.sock");
        // A jar that died: its socket's path and its lock file are left,
        // nothing listens, and nothing holds the lock.
        crate::dead_socket::dead_socket(&socket);
        std::fs::write(crate::lock::path(&socket), b"").unwrap();
        assert_eq!(
            crate::lock::state(&socket),
            crate::lock::LockState::Free,
            "premise"
        );
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let tried = Client::connect(&socket, Role::Lookup, Duration::from_secs(3600), b"");
            let _ = tx.send(tried.map(|_| ()).map_err(|e| format!("{e:#}")));
        });
        let tried = rx
            .recv_timeout(Duration::from_secs(30))
            .expect("the connect to a jar that has gone still waits");
        assert!(tried.is_err(), "{tried:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A refusal's text comes off a socket: what a client shows of it (its
    /// error, as `spyc-jar attach` prints it to its terminal, and its
    /// `why`) keeps its words, holds no control character, and is a few
    /// lines at most. What it hid is escaped, so the user sees it was there
    /// (#1868).
    #[test]
    fn a_refusals_text_is_shown_without_control_characters_and_bounded() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("jar-refusal-{nanos}"));
        std::fs::create_dir_all(&dir).unwrap();
        let socket = dir.join("r.sock");
        let listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
        let why = format!(
            "go\x1b]0;away\x07 \x1b[2Jnow\u{202E}\u{200B}\u{2028}{}",
            "x".repeat(100_000)
        );
        std::thread::spawn(move || {
            let (mut jar, _) = listener.accept().unwrap();
            let _ = proto::read_msg(&mut jar);
            let refused = Msg::Refused {
                reason: proto::reason::INVALID,
                why,
            };
            proto::write_msg(&mut jar, &refused).unwrap();
        });
        let e = Client::connect(&socket, Role::Lookup, Duration::from_secs(5), b"")
            .map(|_| ())
            .unwrap_err();
        let refusal = e.downcast_ref::<Refusal>().expect("a refusal").clone();
        for shown in [format!("{e:#}"), refusal.to_string(), refusal.why] {
            assert!(!shown.chars().any(char::is_control), "{shown:?}");
            assert!(!shown.contains(['\u{202E}', '\u{200B}']), "{shown:?}");
            assert!(
                shown.contains("go\\u{1b}]0;away\\u{7} \\u{1b}[2Jnow\\u{202e}\\u{200b} x"),
                "{shown:?}"
            );
            assert!(
                shown.chars().count() <= SHOWN_AT_MOST + "refused: ".len(),
                "{} characters",
                shown.chars().count()
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A jar that answered and closed before the client asked again (a
    /// lookup's, which ends with its one answer) still has its answer read:
    /// macOS refuses a new timeout on a socket its peer has closed, and that
    /// is no reason to lose what's in it.
    #[test]
    fn an_answer_from_a_jar_that_closed_is_still_read() {
        let (mut client, mut jar) = pair();
        assert_eq!(client.recv(Duration::from_millis(50)).unwrap(), None);
        proto::write_msg(&mut jar, &Msg::Pong { n: 7 }).unwrap();
        drop(jar);
        // Another wait than the last: the socket is asked for a new timeout.
        assert_eq!(
            client.recv(Duration::from_millis(200)).unwrap(),
            Some(Msg::Pong { n: 7 })
        );
    }

    /// A jar that reads nothing holds up no sender. Sixty-four MiB is far past
    /// what the socket's buffer takes.
    #[test]
    fn a_send_returns_while_the_jar_reads_nothing() {
        let (client, _jar) = pair();
        let (_rx, out) = client
            .split_queued(Duration::from_secs(60), Duration::from_secs(60))
            .unwrap();
        // Every send returns with the jar reading nothing, and what the
        // socket can't take waits in the queue: a send that waited on the
        // socket would hold here until the stall ended the connection.
        for _ in 0..64 {
            out.send(&Msg::Input {
                bytes: vec![b'x'; 1 << 20],
            })
            .unwrap();
        }
        assert!(out.queued() > 32 << 20, "the frames wait in the queue");
    }

    /// A wait that runs out partway through a frame loses none of it: the
    /// wait bounds a frame's start, never its rest. A zero wait is a wait
    /// that runs out, not an error.
    #[test]
    fn a_frame_split_across_a_wait_arrives_whole() {
        use std::io::Write as _;
        let (mut client, mut jar) = pair();
        assert_eq!(client.recv(Duration::ZERO).unwrap(), None);
        let msg = Msg::Output {
            offset: 7,
            bytes: b"split across the wait".to_vec(),
        };
        let frame = proto::encode(&msg);
        jar.write_all(&frame[..3]).unwrap();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(200));
            jar.write_all(&frame[3..]).unwrap();
            std::thread::sleep(Duration::from_secs(5));
        });
        assert_eq!(
            client.recv(Duration::from_millis(50)).unwrap(),
            Some(msg),
            "begun inside the wait, finished after it"
        );
    }

    /// #2608: an input that went is told from one that never went whole, so
    /// a client knows which it may send again.
    #[test]
    fn an_outbox_knows_an_input_that_never_went_whole() {
        let ask = |bytes: Vec<u8>| [Msg::Ping { n: 1 }, Msg::Input { bytes }, Msg::Ping { n: 2 }];
        for (len, never) in [(1, false), (1 << 20, true)] {
            let (client, mut jar) = pair();
            let (_rx, out) = client
                .split_queued(Duration::from_secs(60), Duration::from_secs(60))
                .unwrap();
            out.send_all(&ask(vec![b'k'; len])).unwrap();
            // The ping goes; the larger input is more than the socket holds.
            assert_eq!(next(&mut jar), Some(Msg::Ping { n: 1 }));
            if !never {
                assert!(matches!(next(&mut jar), Some(Msg::Input { .. })));
                assert_eq!(next(&mut jar), Some(Msg::Ping { n: 2 }));
                crate::patience::until(
                    "the writer to count what it wrote",
                    Duration::from_millis(10),
                    || out.queued() == 0,
                );
            }
            drop(jar);
            assert_eq!(
                out.input_never_went(Duration::from_secs(3600)),
                never,
                "an input of {len} bytes"
            );
        }
    }

    /// A jar that ends the lease shuts its writing half alone and leaves what
    /// the client sent unread: the client's own end still shuts, so a write in
    /// hand ends, and an input cut off in it is known never to have gone.
    #[test]
    fn an_outbox_shut_after_its_jar_shut_its_writing_half_ends_its_write() {
        let (client, mut jar) = pair();
        let (_rx, out) = client
            .split_queued(Duration::from_secs(3600), Duration::from_secs(3600))
            .unwrap();
        out.send(&Msg::Input {
            bytes: vec![b'k'; 1 << 20],
        })
        .unwrap();
        // Its write is in hand: part of it waits in the socket.
        assert!(crate::jar::ready(
            &jar,
            rustix::event::PollFlags::IN,
            crate::patience::HANG_GUARD
        ));
        jar.shutdown(std::net::Shutdown::Write).unwrap();
        out.abort();
        assert!(out.input_never_went(crate::patience::HANG_GUARD));
        assert_eq!(
            next(&mut jar),
            None,
            "the jar reads part of a frame, then the end"
        );
    }

    /// An outbox no writer serves, over `sock`, and what it queues.
    fn unserved(sock: UnixStream) -> (Outbox, mpsc::Receiver<Queued>) {
        let (queue, frames) = mpsc::channel();
        let out = Outbox {
            queue,
            sock: Arc::new(sock),
            queued: Arc::default(),
            writing: Arc::default(),
            closing: Arc::default(),
            together: Arc::default(),
        };
        (out, frames)
    }

    /// #2608: frames sent together go to the writer as one write, so a client
    /// stopped just after an input it sent has sent the ping that asks for
    /// its answer too.
    #[test]
    fn frames_sent_together_go_in_one_write() {
        let (ours, _jar) = UnixStream::pair().unwrap();
        let (out, frames) = unserved(ours);
        let msgs = [
            Msg::Ping { n: 1 },
            Msg::Input {
                bytes: b"k".to_vec(),
            },
            Msg::Ping { n: 2 },
        ];
        out.send_all(&msgs).unwrap();
        let Ok(Queued::Frames(bytes, lens)) = frames.try_recv() else {
            panic!("nothing was queued");
        };
        let each = msgs.each_ref().map(proto::encode);
        assert_eq!(bytes, each.concat(), "one write holds every frame");
        assert_eq!(lens, each.map(|frame| frame.len()));
        assert!(frames.try_recv().is_err(), "a second write was queued");
    }

    /// #2608: an input whose write is still in hand once the wait is out may
    /// yet go, so nothing says that it never went until the writer has ended.
    #[test]
    fn an_input_still_being_written_may_yet_go() {
        let (ours, _jar) = UnixStream::pair().unwrap();
        let (out, _frames) = unserved(ours);
        let input = Msg::Input {
            bytes: b"k".to_vec(),
        };
        out.send(&input).unwrap();
        assert!(
            !out.input_never_went(Duration::ZERO),
            "its writer hasn't ended"
        );
        drop(WriterEnded(&out.writing));
        assert!(
            out.input_never_went(Duration::ZERO),
            "its writer ended without it"
        );
    }

    /// Pings keep the jar's deadline when the owner has nothing to say.
    #[test]
    fn an_idle_outbox_pings() {
        let (client, mut jar) = pair();
        let (_rx, _out) = client
            .split_queued(Duration::from_millis(50), Duration::from_secs(5))
            .unwrap();
        assert_eq!(next(&mut jar), Some(Msg::Ping { n: 1 }));
        assert_eq!(next(&mut jar), Some(Msg::Ping { n: 2 }));
    }

    #[test]
    fn close_writes_what_was_queued_first() {
        let (client, mut jar) = pair();
        let (_rx, out) = client
            .split_queued(Duration::from_secs(60), Duration::from_secs(5))
            .unwrap();
        out.send(&Msg::Ack { offset: 1 }).unwrap();
        out.send(&Msg::Ack { offset: 2 }).unwrap();
        out.close();
        assert_eq!(next(&mut jar), Some(Msg::Ack { offset: 1 }));
        assert_eq!(next(&mut jar), Some(Msg::Ack { offset: 2 }));
        assert_eq!(next(&mut jar), None, "then the connection ends");
    }

    /// A close that waits returns once every frame is written, naming none.
    #[test]
    fn close_and_wait_returns_once_all_is_written() {
        let (client, mut jar) = pair();
        let (_rx, out) = client
            .split_queued(Duration::from_secs(60), Duration::from_secs(5))
            .unwrap();
        out.send(&Msg::Ack { offset: 1 }).unwrap();
        out.send(&Msg::Ack { offset: 2 }).unwrap();
        let reader = std::thread::spawn(move || [next(&mut jar), next(&mut jar), next(&mut jar)]);
        assert_eq!(
            out.close_and_wait(Duration::from_secs(60)),
            Unsent::default()
        );
        assert_eq!(
            reader.join().unwrap(),
            [
                Some(Msg::Ack { offset: 1 }),
                Some(Msg::Ack { offset: 2 }),
                None
            ]
        );
    }

    /// Frames past what the socket holds, then an `Ack`: the writer stays in
    /// a write until the jar reads.
    fn writer_held(out: &Outbox) {
        for _ in 0..4 {
            out.send(&Msg::Input {
                bytes: vec![b'x'; 1 << 20],
            })
            .unwrap();
        }
        out.send(&Msg::Ack { offset: 1 }).unwrap();
    }

    /// [`Outbox::close_and_wait`] on a thread of its own.
    fn closing(out: &Outbox, bound: Duration) -> std::thread::JoinHandle<Unsent> {
        let out = out.clone();
        std::thread::spawn(move || out.close_and_wait(bound))
    }

    /// Past its bound, a close that waits returns with the writer still in a
    /// write to a jar that never reads, naming what wasn't sent. The writer's
    /// own stall is far past the hang guard: only the bound ends the wait.
    #[test]
    fn close_and_wait_returns_at_its_bound() {
        let (client, _jar) = pair();
        let (_rx, out) = client
            .split_queued(Duration::from_secs(3600), Duration::from_secs(3600))
            .unwrap();
        writer_held(&out);
        let close = closing(&out, Duration::ZERO);
        crate::patience::until(
            "the close to return at its bound",
            Duration::from_millis(10),
            || close.is_finished(),
        );
        let unsent = close.join().unwrap();
        assert_eq!(unsent.0.last(), Some(&4), "{unsent}");
    }

    /// [`writer_held`], then a close with an hour's bound on a thread of its
    /// own, returned once it waits for its writer: the jar has read nothing.
    fn a_close_waiting_on_its_writer(out: &Outbox) -> std::thread::JoinHandle<Unsent> {
        writer_held(out);
        let close = closing(out, Duration::from_secs(3600));
        crate::patience::until(
            "the close to wait for its writer",
            Duration::from_millis(10),
            || {
                assert!(
                    !close.is_finished(),
                    "the close returned before its writer had written what was queued"
                );
                out.writing.lock().waiting.len() == 1
            },
        );
        close
    }

    /// What the jar's read of the writer's end waits for, as the guard on
    /// that read names it.
    const WRITERS_END: &str = "the writer to shut the connection, the jar reading to its end";

    /// The jar reads what the writer wrote, to the end of the connection
    /// that the writer's shutdown gives. Each read waits a little, and the
    /// wait for the end fails past `guard`, naming [`WRITERS_END`]: a writer
    /// that never shuts fails the test there, never holds it for ever.
    fn read_to_the_writers_end(jar: &mut UnixStream, guard: Duration) {
        use std::io::Read as _;
        // macOS refuses a timeout on a socket whose peer has closed, whose
        // reads then don't wait.
        let _ = jar.set_read_timeout(Some(Duration::from_millis(10)));
        let mut patience = crate::patience::Patience::guarded(WRITERS_END, guard);
        let mut read = 0usize;
        let mut buf = vec![0u8; 1 << 16];
        loop {
            match jar.read(&mut buf) {
                Ok(0) => return,
                Ok(n) => read += n,
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::WouldBlock
                            | io::ErrorKind::TimedOut
                            | io::ErrorKind::Interrupted
                    ) =>
                {
                    patience.tick(|| format!("{read} bytes read"));
                }
                Err(e) => panic!("the jar's read of what the writer wrote: {e}"),
            }
        }
    }

    /// A close that waits stays until its writer has written what was
    /// queued, and returns as the writer ends: the jar reads only once the
    /// close waits, and the bound is far past the hang guard, which the
    /// jar's read waits under too (#2046).
    #[test]
    fn close_and_wait_returns_as_its_writer_ends() {
        let (client, mut jar) = pair();
        let (_rx, out) = client
            .split_queued(Duration::from_secs(3600), Duration::from_secs(3600))
            .unwrap();
        let close = a_close_waiting_on_its_writer(&out);
        // The writer shuts the connection once it has written the lot.
        read_to_the_writers_end(&mut jar, crate::patience::HANG_GUARD);
        crate::patience::until(
            "the close to return as its writer ended",
            Duration::from_millis(10),
            || close.is_finished(),
        );
        assert_eq!(close.join().unwrap(), Unsent::default());
    }

    /// A writer that never shuts its connection fails the jar's read of the
    /// writer's end at that read's own guard, which names what it waited for
    /// (#2046): on a macOS runner the read waited with no bound, and the job
    /// ran until it was cancelled. The writer is held here by the lock it
    /// counts each written frame under, taken while the jar has read
    /// nothing, so the writer is still in its first write.
    #[test]
    fn a_writer_that_never_shuts_fails_the_jars_read_at_its_own_guard() {
        let (client, mut jar) = pair();
        let (_rx, out) = client
            .split_queued(Duration::from_secs(3600), Duration::from_secs(3600))
            .unwrap();
        let _close = a_close_waiting_on_its_writer(&out);
        let held = out.writing.lock();
        let reading = std::thread::spawn(move || {
            read_to_the_writers_end(&mut jar, Duration::from_secs(1));
        });
        crate::patience::until(
            "the jar's read to end at its own guard",
            Duration::from_millis(10),
            || reading.is_finished(),
        );
        drop(held);
        let failed = reading
            .join()
            .expect_err("the jar read to an end that the held writer never gave");
        let said = failed.downcast_ref::<String>().map_or("", String::as_str);
        assert!(
            said.contains(WRITERS_END),
            "the read's guard didn't name what it waited for: {said:?}"
        );
    }

    /// The stall a test's outbox counts once its frames are queued.
    const STALL: Duration = Duration::from_millis(200);

    /// Hold the sending thread between two sends past [`STALL`], as a
    /// loaded machine may hold it (#1966): it sleeps for [`STALL`], then
    /// waits until the writer has ended, or its own limit is longer than
    /// [`STALL`], so it can't have counted one. The sends after it say what
    /// the hold cost.
    fn hold_past_the_stall(out: &Outbox) {
        std::thread::sleep(STALL);
        crate::patience::until(
            "the writer to end, or a limit on it past the stall",
            Duration::from_millis(10),
            || {
                out.writing.lock().ended
                    || out
                        .sock
                        .write_timeout()
                        .ok()
                        .flatten()
                        .is_some_and(|limit| limit > STALL)
            },
        );
    }

    /// Start the writer's stall at [`STALL`], every frame queued (#1966): the
    /// limit is set on its socket, then the jar reads past what the socket
    /// holds, so the writer's next wait for room is one under the new limit,
    /// and stops reading. Its read waits no longer than the hang guard.
    fn stall_from_now(out: &Outbox, jar: &mut UnixStream) {
        use std::io::Read as _;
        set_timeout(&out.sock, Timeout::Write, STALL).unwrap();
        jar.set_read_timeout(Some(crate::patience::HANG_GUARD))
            .unwrap();
        let mut past_the_buffer = vec![0u8; 512 << 10];
        jar.read_exact(&mut past_the_buffer)
            .expect("the writer wrote past what the socket holds");
    }

    /// A jar that stops reading: the wait ends with the writer, at its
    /// stall, and names each frame the jar never read, by kind. The sending
    /// thread is held past the stall between its first two sends, and the
    /// stall starts once every frame is queued.
    #[test]
    fn close_and_wait_names_what_a_stalled_jar_never_read() {
        let (client, mut jar) = pair();
        let (_rx, out) = client
            .split_queued(Duration::from_secs(60), Duration::from_secs(3600))
            .unwrap();
        for i in 0..16 {
            if i == 1 {
                hold_past_the_stall(&out);
            }
            out.send(&Msg::Input {
                bytes: vec![b'x'; 1 << 20],
            })
            .unwrap();
        }
        out.send(&Msg::Ack { offset: 1 }).unwrap();
        stall_from_now(&out, &mut jar);
        // Past the hang guard, so only the writer's end returns it (#1986).
        let close = closing(&out, Duration::from_secs(3600));
        crate::patience::until(
            "the close to return as its writer ended at its stall",
            Duration::from_millis(10),
            || close.is_finished(),
        );
        assert!(out.writing.lock().ended, "the close outran its writer");
        let unsent = close.join().unwrap();
        assert!(unsent.0.len() >= 2, "{unsent}");
        assert!(
            unsent.0[..unsent.0.len() - 1].iter().all(|&k| k == 2),
            "{unsent}"
        );
        assert_eq!(unsent.0.last(), Some(&4), "{unsent}");
    }

    /// #2635: a screen (kind 7) the jar never stored loses nothing the user
    /// typed, so a quit says nothing of it; input (kind 2) is said in words a
    /// user reads.
    #[test]
    fn what_a_jar_never_took_is_said_only_of_what_was_lost_and_in_words() {
        assert_eq!(Unsent(vec![7, 7]).lost(), Unsent::default());
        let said = Unsent(vec![7, 2, 2]).lost().to_string();
        assert!(said.contains("typed input"), "{said}");
        for told in ["kind", "frame"] {
            assert!(!said.contains(told), "{said}");
        }
    }

    /// #2206: once its writer has ended, a send is refused, and the frame is
    /// named among what the jar never took, after the ones queued before it.
    #[test]
    fn a_frame_sent_after_the_writer_ended_is_named_unsent() {
        let out = outbox_whose_writer_ended();
        let refused = out.send(&Msg::Ack { offset: 1 });
        assert_eq!(
            refused.map_err(|e| e.kind()),
            Err(io::ErrorKind::BrokenPipe),
            "a send after the writer ended"
        );
        assert_eq!(out.queued(), 0, "nothing waits for a writer that has ended");
        assert_eq!(
            out.close_and_wait(Duration::from_secs(60)),
            Unsent(vec![
                kind_of(&Msg::Input { bytes: Vec::new() }),
                kind_of(&Msg::Ack { offset: 1 }),
            ])
        );
    }

    /// #2206: the same of frames sent as one: each of them is named, not
    /// only the first refused.
    #[test]
    fn frames_sent_as_one_after_the_writer_ended_are_all_named_unsent() {
        let out = outbox_whose_writer_ended();
        let refused = out.send_all(&[
            Msg::Ping { n: 1 },
            Msg::Ack { offset: 1 },
            Msg::Ping { n: 2 },
        ]);
        assert_eq!(
            refused.map_err(|e| e.kind()),
            Err(io::ErrorKind::BrokenPipe),
            "a send after the writer ended"
        );
        assert_eq!(out.queued(), 0, "nothing waits for a writer that has ended");
        let ping = kind_of(&Msg::Ping { n: 1 });
        assert_eq!(
            out.close_and_wait(Duration::from_secs(60)),
            Unsent(vec![
                kind_of(&Msg::Input { bytes: Vec::new() }),
                ping,
                kind_of(&Msg::Ack { offset: 1 }),
                ping,
            ])
        );
    }

    fn kind_of(msg: &Msg) -> u8 {
        proto::encode(msg)[4]
    }

    /// An outbox whose connection is over and whose writer has ended on it:
    /// the one frame it was given, an `Input`, failed. The connection is shut
    /// at this end, since a jar's end dropped here may live on for a moment in
    /// a process another test is starting, and a write then succeeds.
    fn outbox_whose_writer_ended() -> Outbox {
        let (client, _jar) = pair();
        let (_rx, out) = client
            .split_queued(Duration::from_secs(3600), Duration::from_secs(3600))
            .unwrap();
        out.sock.shutdown(std::net::Shutdown::Both).unwrap();
        out.send(&Msg::Input {
            bytes: b"x".to_vec(),
        })
        .unwrap();
        crate::patience::until(
            "the writer to end on a connection that is over",
            Duration::from_millis(10),
            || out.writing.lock().ended,
        );
        out
    }

    /// An aborted connection ends at once, what was queued unwritten: the
    /// jar hears it close, not the frames still waiting behind a full socket.
    #[test]
    fn abort_ends_the_connection_at_once() {
        let (client, mut jar) = pair();
        let (_rx, out) = client
            .split_queued(Duration::from_secs(60), Duration::from_secs(60))
            .unwrap();
        for _ in 0..16 {
            out.send(&Msg::Input {
                bytes: vec![b'x'; 1 << 20],
            })
            .unwrap();
        }
        out.abort();
        jar.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let mut read = 0usize;
        let mut buf = vec![0u8; 1 << 16];
        loop {
            match std::io::Read::read(&mut jar, &mut buf) {
                Ok(0) => break,
                Ok(n) => read += n,
                Err(e) => panic!("the connection didn't end: {e}"),
            }
        }
        assert!(read < 16 << 20, "what was queued was written: {read} bytes");
    }

    /// A jar that takes no bytes for `stall` loses the connection, and the
    /// sender hears so rather than queueing for ever.
    #[test]
    fn a_stalled_jar_ends_the_connection() {
        let (client, _jar) = pair();
        let (_rx, out) = client
            .split_queued(Duration::from_secs(60), Duration::from_millis(200))
            .unwrap();
        let until = Instant::now() + Duration::from_secs(5);
        let mut ended = false;
        while Instant::now() < until {
            if out
                .send(&Msg::Input {
                    bytes: vec![b'x'; 1 << 16],
                })
                .is_err()
            {
                ended = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(
            ended,
            "a send still queued 5 s after the jar stopped reading"
        );
    }

    #[test]
    fn a_frame_over_the_limit_is_refused_at_once() {
        let (client, _jar) = pair();
        let (_rx, out) = client
            .split_queued(Duration::from_secs(60), Duration::from_secs(5))
            .unwrap();
        let e = out
            .send(&Msg::Input {
                bytes: vec![0; proto::MAX_FRAME],
            })
            .unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::InvalidInput);
        assert_eq!(out.queued(), 0);
    }
}
