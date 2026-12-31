//! The jar: one program on a PTY, an event log of what it printed and how big
//! its terminal was, and at most one owner.
//!
//! Threads, each blocking on one thing:
//! - the PTY reader appends output to the log, and pauses while a live owner
//!   is a window behind;
//! - the child waiter records the exit;
//! - the acceptor takes new connections;
//! - one reader and one writer per connection, and a lookup's one thread;
//! - the input writer feeds the PTY what the owner sends;
//! - the reaper ends the jar once its program has ended and the owner
//!   acknowledged it, or nobody came back within the linger time.
//!
//! The log never parses a byte. A client starts each connection with a
//! `Replay { from }` and gets every event at or after that offset, after a
//! `Gap` when `from` has already been dropped.
//!
//! Every thread that holds bytes in flight parks at a safe point when an
//! upgrade starts (`upgrade.rs`), so the whole jar can cross `exec` as a
//! [`Handover`](crate::handover::Handover) and its descriptors.
//!
//! No thread blocks on a peer while it holds a lock, and none blocks for good
//! on one that has stopped reading: only a connection's writer writes to its
//! socket, with a timeout; anything else it is to send waits in its [`outbox`];
//! a socket is shut down through the connection's one handle, with no lock; and
//! the program's input has a thread of its own ([`input`]). A connection
//! without the token can't hold the jar: a frame arrives whole by a deadline,
//! few such connections are open at once, and none waits for or crosses an
//! upgrade.
//!
//! - [`life`]: the program's life: its output, its exit, its linger.
//! - [`accept`]: a new connection and its `hello`.
//! - [`conn`]: a connection's loop, and the writer streaming it the log.
//! - [`outbox`]: what a connection's writer sends ahead of the log.
//! - [`input`]: the program's input, written off every connection's thread.
//! - [`describe`]: what the jar says about itself.
//!
//! Debug hooks, read only by a debug build, for tests to set up a moment no
//! clock can: the pause points (`pause.rs`), `SPYC_JAR_HOLD_WRITERS`
//! (writers take no new batch while a file exists), `SPYC_JAR_END_GAP`
//! (`end.rs`) and `SPYC_JAR_REAP_FAULT` (`life.rs`: the program reaped
//! before the jar's own wait). A release jar reads none of them.

mod accept;
pub(crate) use accept::peer_pid;
mod conn;
mod describe;
mod end;
mod input;
mod kitty;
mod life;
#[cfg(debug_assertions)]
mod lifeline;
mod outbox;

use std::collections::{HashMap, HashSet, VecDeque};
use std::fs::File;
use std::io::Read;
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::Context;

use crate::proto::{JarSignal, Msg, Role};
use crate::state::{Config, ConnState, Log, State};

pub use accept::peer_is;
pub(crate) use accept::{NO_SIGNAL, Room, no_sigpipe, pair};
pub(crate) use end::leave;
pub(crate) use input::Inbox;
pub(crate) use outbox::Outbox;

/// A live connection, shared by its reader and writer threads.
pub(crate) struct Conn {
    pub(crate) role: Role,
    /// The connecting process, 0 when the platform can't say.
    pub(crate) peer_pid: u32,
    /// The connection's one descriptor: its reader reads it, its writer (a
    /// lookup's one thread) writes it, and anyone may shut it down.
    pub(crate) sock: Arc<UnixStream>,
    pub(crate) outbox: Mutex<Outbox>,
    /// Where the writer is in the log; `None` until the first `Replay`.
    pub(crate) cursor: Mutex<Option<(u64, u64)>>,
    /// How many replays have set the cursor, changed with it under its lock.
    pub(crate) replays: AtomicU64,
    pub(crate) exit_sent: AtomicBool,
    pub(crate) fg_sent: AtomicU32,
    pub(crate) closed: AtomicBool,
    pub(crate) writer_done: AtomicBool,
    /// Let go (`conn::release`): an owner's connection holds the lease from
    /// its welcome until then.
    pub(crate) released: AtomicBool,
    /// A lookup's deadline: by when it asks its one question and takes every
    /// answer, from its welcome or from the end of an upgrade's park, when
    /// the acceptor closes it. `None` for every other role.
    pub(crate) answer_by: Mutex<Option<Instant>>,
}

/// A thread that may hold bytes in flight, and so parks for an upgrade.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(crate) enum Who {
    Pty,
    Waiter,
    Acceptor,
    Input,
    ConnRead(u64),
    ConnWrite(u64),
}

pub(crate) struct Shared {
    /// The jar's user: the one user a connection is served for.
    pub(crate) uid: u32,
    pub(crate) state: Mutex<State>,
    pub(crate) cv: Condvar,
    pub(crate) master: OwnedFd,
    /// What the owner sent the program that the PTY hasn't taken yet.
    pub(crate) inbox: Mutex<Inbox>,
    pub(crate) inbox_cv: Condvar,
    /// Replaced when its path goes missing ([`keep_socket`]).
    pub(crate) listener: Mutex<UnixListener>,
    /// Held to make a descriptor that isn't close-on-exec from its first
    /// instant (an accepted connection, the socket bound again) and to start
    /// the program (#1614), on every system: Linux makes its sockets
    /// close-on-exec as it makes them, and the lock costs it nothing. The
    /// last lock taken: the acceptor holds `listener` as it takes it, a
    /// socket check the jar's address (`end::ADDRESS`), an owner's hello
    /// `state`, and nothing is taken or waited on while it's held, so none
    /// of them can wait on another through it.
    pub(crate) fds: Mutex<()>,
    /// The program's pid; 0 while a jar started on its owner waits for one.
    pub(crate) child_pid: std::sync::atomic::AtomicU32,
    /// The PTY's slave, held for a program not yet started.
    pub(crate) pending: Mutex<Option<File>>,
    pub(crate) cfg: Config,
    pub(crate) conns: Mutex<HashMap<u64, Arc<Conn>>>,
    /// Connections that have shown no token: before their `hello`, and
    /// lookups. The oldest goes when there are too many ([`accept::admit`]).
    pub(crate) tokenless: Mutex<VecDeque<(u64, Arc<UnixStream>)>>,
    pub(crate) next_ticket: AtomicU64,
    /// An upgrade is under way: a second is refused.
    pub(crate) upgrade_claimed: AtomicBool,
    /// Every thread is to park for the handover. Set only once the new
    /// binary has passed its first validation.
    pub(crate) upgrading: AtomicBool,
    pub(crate) parked: Mutex<HashSet<Who>>,
    pub(crate) park_cv: Condvar,
    pub(crate) pty_done: AtomicBool,
    pub(crate) waiter_done: AtomicBool,
    /// The program was told to end while it was stopped, and hasn't been
    /// continued since: it acts on nothing but a kill. Not in a handover's
    /// blob, so an upgrade waits for the program to end.
    pub(crate) told_stopped: AtomicBool,
    /// The signal that last asked the program to end, and when, nobody having typed to
    /// it since: a kill that comes soon after, once the program has ended, is for that
    /// one, not for what it left (`life::deliver_for`), over any connection. Taken
    /// after `state` when both are held. Not in a handover's blob, whose bytes are
    /// version 1's: an upgrade forgets it.
    pub(crate) asked: Mutex<Option<(JarSignal, Instant)>>,
    /// The program's detaches, answered by the PTY pump. Taken after
    /// `state` when both are held.
    pub(crate) drain: Mutex<Drain>,
    /// Readable while an upgrade has every thread park: what wakes a thread
    /// waiting on a descriptor for it (issue #1425).
    pub(crate) park_bell: Bell,
    /// Rung as a lookup is welcomed: the acceptor, which closes each lookup
    /// at its deadline, looks at the lookups again.
    pub(crate) lookup_bell: Bell,
    /// Rung for the PTY pump alone: the program's exit is recorded, or a
    /// detach waits for its answer.
    pub(crate) pump_bell: Bell,
}

/// A pipe that wakes a thread waiting on a descriptor (issue #1425): it
/// waits on both, with no timer. Rung, it is readable until hushed. Made as
/// the jar is set up, before any of its threads runs, so no child it starts
/// meanwhile can inherit it before it is close-on-exec.
// SPYC-TRAP(jar-idle-sleeps): every wait in a jar ends on what it waits for,
// a bell, or a deadline it names; a timer that polls wakes every idle jar.
pub(crate) struct Bell {
    read: OwnedFd,
    write: OwnedFd,
}

impl Bell {
    pub(crate) fn new() -> anyhow::Result<Self> {
        let (read, write) = rustix::pipe::pipe().context("a bell's pipe")?;
        for end in [&read, &write] {
            rustix::io::fcntl_setfd(end, rustix::io::FdFlags::CLOEXEC)
                .context("a bell, close-on-exec")?;
            let flags = rustix::fs::fcntl_getfl(end).context("a bell's flags")?;
            rustix::fs::fcntl_setfl(end, flags | rustix::fs::OFlags::NONBLOCK)
                .context("a bell, non-blocking")?;
        }
        Ok(Self { read, write })
    }

    /// Make it readable.
    pub(crate) fn ring(&self) {
        let _ = rustix::io::write(&self.write, b"!");
    }

    /// Whether it has rung and not been hushed since.
    pub(crate) fn rung(&self) -> bool {
        ready(&self.read, rustix::event::PollFlags::IN, Duration::ZERO)
    }

    /// Read what it holds, so it is quiet again.
    pub(crate) fn hush(&self) {
        let mut buf = [0u8; 64];
        while matches!(rustix::io::read(&self.read, &mut buf), Ok(n) if n > 0) {}
    }
}

/// What ended a wait on a descriptor and bells.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Woke {
    /// The descriptor is ready, or has failed: a read or write says which.
    Ready,
    /// A bell rang.
    Bell,
    /// The deadline passed.
    Deadline,
}

/// Wait until `fd` is ready for `flags`, one of `bells` rings, or `until`
/// passes, if it is given: no timer of its own (issue #1425).
pub(crate) fn wait_for(
    fd: impl AsFd,
    flags: rustix::event::PollFlags,
    bells: &[&Bell],
    until: Option<Instant>,
) -> Woke {
    use rustix::event::{PollFd, PollFlags};
    loop {
        let left = until.map(|u| u.saturating_duration_since(Instant::now()));
        if left == Some(Duration::ZERO) {
            return Woke::Deadline;
        }
        let ts = left.map(|l| rustix::event::Timespec {
            tv_sec: i64::try_from(l.as_secs()).unwrap_or(i64::MAX),
            tv_nsec: i64::from(l.subsec_nanos()),
        });
        let mut fds = vec![PollFd::new(&fd, flags)];
        fds.extend(bells.iter().map(|b| PollFd::new(&b.read, PollFlags::IN)));
        match rustix::event::poll(&mut fds, ts.as_ref()) {
            Ok(_) if !fds[0].revents().is_empty() => return Woke::Ready,
            Ok(_) if fds[1..].iter().any(|f| !f.revents().is_empty()) => return Woke::Bell,
            Ok(_) | Err(rustix::io::Errno::INTR) => {}
            Err(_) => return Woke::Ready,
        }
    }
}

/// A program's detach waits for what it printed before asking
/// (`conn::detach_owner`): the PTY pump answers once it finds the PTY empty
/// after the ask, between reads, with everything read already in the log.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Drain {
    /// How many detaches the program has asked for.
    pub(crate) asked: u64,
    /// The last of them the pump has answered.
    pub(crate) answered: u64,
    /// The log's head when it answered.
    pub(crate) head: u64,
}

impl Shared {
    /// The program's pid; 0 until a jar started on its owner has one.
    pub(crate) fn child_pid(&self) -> u32 {
        self.child_pid.load(Ordering::SeqCst)
    }

    /// Start the program held for the first owner, under the state's lock,
    /// `st`: its pid, or `None` once it has started already.
    pub(crate) fn start_program(&self, st: &MutexGuard<'_, State>) -> anyhow::Result<Option<u32>> {
        let Some(slave) = self
            .pending
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
        else {
            return Ok(None);
        };
        // The first owner is in, and its welcome waits on the program's start.
        crate::pause::at("program-spawn");
        // SPYC-TRAP(jar-program-fds): the program starts only while the jar
        // makes no descriptor; one made in that moment would be the program's.
        #[cfg(debug_assertions)]
        if matches!(
            self.fds.try_lock(),
            Err(std::sync::TryLockError::WouldBlock)
        ) {
            crate::pause::at("program-waits-for-fds");
        }
        let fds = self.fds.lock().unwrap_or_else(PoisonError::into_inner);
        let pid = crate::pty::start(&self.cfg, slave);
        drop(fds);
        let pid = pid?;
        self.child_pid.store(pid, Ordering::SeqCst);
        self.wake_held(st);
        Ok(Some(pid))
    }

    // SPYC-TRAP(jar-wake-takes-the-lock): a waiter looks at what it waits for
    // under the condition's lock, then waits; a change made outside that lock
    // and notified without it can fall between the two and wake nobody.

    /// Wake every thread waiting on [`Self::cv`], after a change it waits
    /// for. Taking the state's lock first means a waiter that looked before
    /// the change is waiting by now. Never called holding the state's lock:
    /// [`Self::wake_held`] is for that.
    pub(crate) fn wake(&self) {
        drop(self.lock());
        self.cv.notify_all();
    }

    /// [`Self::wake`] for a caller holding the state's lock, `_held`.
    pub(crate) fn wake_held(&self, _held: &MutexGuard<'_, State>) {
        self.cv.notify_all();
    }

    /// Wake every thread waiting on [`Self::park_cv`], as [`Self::wake`]
    /// does on `cv`, taking the lock of what is parked first.
    pub(crate) fn wake_parked(&self) {
        drop(self.parked.lock().unwrap_or_else(PoisonError::into_inner));
        self.park_cv.notify_all();
    }

    /// [`Self::wake_parked`] for a caller holding the lock of what is parked.
    pub(crate) fn wake_parked_held(&self, _held: &MutexGuard<'_, HashSet<Who>>) {
        self.park_cv.notify_all();
    }

    /// Wake the input's writer, waiting on [`Self::inbox_cv`], taking the
    /// inbox's lock first.
    pub(crate) fn wake_inbox(&self) {
        drop(self.inbox.lock().unwrap_or_else(PoisonError::into_inner));
        self.inbox_cv.notify_all();
    }

    pub(crate) fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn drain(&self) -> MutexGuard<'_, Drain> {
        self.drain.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn parked(&self) -> MutexGuard<'_, HashSet<Who>> {
        self.parked.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn conns(&self) -> MutexGuard<'_, HashMap<u64, Arc<Conn>>> {
        self.conns.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Wait out an upgrade as `who`: counted as parked until it ends, which
    /// it does only by failing, since one that succeeds never returns.
    pub(crate) fn park(&self, who: Who) {
        let mut p = self.parked.lock().unwrap_or_else(PoisonError::into_inner);
        p.insert(who);
        self.wake_parked_held(&p);
        while self.upgrading.load(Ordering::SeqCst) {
            p = self.park_cv.wait(p).unwrap_or_else(PoisonError::into_inner);
        }
        p.remove(&who);
    }

    pub(super) fn upgrading(&self) -> bool {
        self.upgrading.load(Ordering::SeqCst)
    }
}

/// In a debug build, whether the file `SPYC_JAR_HOLD_WRITERS` names exists:
/// while it does, a connection's writer takes no new batch until an upgrade
/// parks it, so what it would send waits as it does behind a client that
/// stopped reading, without a test racing the park deadline to let the
/// writer park (#1368). A release build reads no environment for it.
#[cfg(debug_assertions)]
pub(super) fn writers_held() -> bool {
    crate::knobs::var_os("SPYC_JAR_HOLD_WRITERS").is_some_and(|f| Path::new(&f).exists())
}

#[cfg(not(debug_assertions))]
pub(super) const fn writers_held() -> bool {
    false
}

/// Whether `fd` has something to read within `wait`.
pub(super) fn readable(fd: impl AsFd, wait: Duration) -> bool {
    ready(fd, rustix::event::PollFlags::IN, wait)
}

/// Whether `fd` is ready for `flags` within `wait`.
pub(crate) fn ready(fd: impl AsFd, flags: rustix::event::PollFlags, wait: Duration) -> bool {
    matches!(poll_once(fd, flags, wait), Ok(true))
}

/// One `poll` of `fd` for `flags`, up to `wait`: whether it's ready, or the
/// poll's error, an interrupted one among them.
fn poll_once(
    fd: impl AsFd,
    flags: rustix::event::PollFlags,
    wait: Duration,
) -> rustix::io::Result<bool> {
    let mut fds = [rustix::event::PollFd::new(&fd, flags)];
    let ts = rustix::event::Timespec {
        tv_sec: i64::try_from(wait.as_secs()).unwrap_or(i64::MAX),
        tv_nsec: i64::from(wait.subsec_nanos()),
    };
    rustix::event::poll(&mut fds, Some(&ts)).map(|n| n > 0)
}

/// Wait until `until` for `poll`, given what's left, to say ready. A poll a
/// signal interrupts is asked again with what's left, never taken for a peer
/// gone silent; any other failure is `TimedOut`, as running out of time is.
fn ready_by(
    until: Instant,
    mut poll: impl FnMut(Duration) -> rustix::io::Result<bool>,
) -> std::io::Result<()> {
    loop {
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(std::io::ErrorKind::TimedOut.into());
        }
        match poll(left) {
            Ok(true) => return Ok(()),
            Err(rustix::io::Errno::INTR) => {}
            Ok(false) | Err(_) => return Err(std::io::ErrorKind::TimedOut.into()),
        }
    }
}

pub(super) const TICK: Duration = Duration::from_millis(100);

/// The most the PTY reader takes at once. A live owner can be a window plus
/// one read behind, so the window must leave this much of the ring free.
pub(crate) const PTY_READ: usize = 8192;

/// How long a frame that has begun may take to arrive whole.
pub(super) const FRAME_DEADLINE: Duration = Duration::from_secs(5);

/// Reads from a socket that give up at `until`: a frame arrives whole by its
/// deadline however its bytes trickle, since a peer that sends a byte at a
/// time would otherwise keep its reader from ever reaching a safe point.
pub(super) struct By<'a> {
    sock: &'a UnixStream,
    until: Instant,
    /// How the socket is polled: [`poll_once`], or a test's.
    poll: Poll,
    /// Some of the frame has been read.
    began: bool,
}

/// A poll of a socket for reading, up to a wait.
type Poll = fn(&UnixStream, Duration) -> rustix::io::Result<bool>;

/// [`poll_once`] for reading.
fn poll_in(sock: &UnixStream, wait: Duration) -> rustix::io::Result<bool> {
    poll_once(sock, rustix::event::PollFlags::IN, wait)
}

impl<'a> By<'a> {
    pub(super) fn frame(sock: &'a UnixStream) -> Self {
        Self::until(sock, Instant::now() + FRAME_DEADLINE)
    }

    pub(super) fn until(sock: &'a UnixStream, until: Instant) -> Self {
        Self {
            sock,
            until,
            poll: poll_in,
            began: false,
        }
    }
}

impl Read for By<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let (sock, poll) = (self.sock, self.poll);
        // A debug build's test point only: a release build's read polls once.
        if cfg!(debug_assertions) && self.began && !matches!(poll(sock, Duration::ZERO), Ok(true)) {
            // Part of a frame read, and the rest still to come: no safe point.
            crate::pause::at("frame-waits");
        }
        ready_by(self.until, |left| poll(sock, left))?;
        let mut sock = self.sock;
        let read = sock.read(buf);
        if cfg!(debug_assertions) {
            self.began |= matches!(read, Ok(n) if n > 0);
        }
        read
    }
}

/// Spawn the program and serve the socket until the jar ends, holding
/// `told`, what its start says it holds. Never returns on success: the
/// reaper ends the process.
pub fn run(
    cfg: Config,
    listener: UnixListener,
    token: Vec<u8>,
    told: crate::cli::Info,
) -> anyhow::Result<()> {
    let (master, child_pid, pending) = if cfg.start_on_owner.is_some() {
        let (master, slave) = crate::pty::open(&cfg)?;
        (master, 0, Some(slave))
    } else {
        let (master, pid) = crate::pty::spawn(&cfg)?;
        (master, pid, None)
    };
    let mut state = State {
        log: Log {
            events: VecDeque::new(),
            next_seq: 0,
            head: 0,
            base: 0,
            held: 0,
            cap: cfg.ring_cap,
        },
        owner: None,
        acked: 0,
        snapshots: Vec::new(),
        exit: None,
        exit_acked: false,
        exit_sent_to: None,
        pty_eof: false,
        rows: cfg.rows,
        cols: cfg.cols,
        next_conn: 1,
        ownerless_since: Some(Instant::now()),
        fg: 0,
        had_owner: false,
        token,
        info: Vec::new(),
    };
    // What its start says it holds, as an owner's `SetInfo` would set it:
    // known before any owner comes, so before its program can run (#2230).
    for (key, value) in told {
        if crate::state::pair_fits(&state.info, &key, &value).is_ok() {
            conn::set_info(&mut state, &key, &value);
        }
    }
    let ready = prepare(
        cfg,
        state,
        (child_pid, pending),
        master,
        listener,
        Vec::new(),
    )?;
    if child_pid != 0 {
        life::watch_start(&ready.shared, child_pid, 0);
    }
    ready.serve()
}

/// A jar set up and not yet running: no thread started, so a new image that
/// fails here still holds everything that crossed (`held.rs`).
pub(crate) struct Ready {
    shared: Arc<Shared>,
    reader: File,
    input: File,
    conns: Vec<(u64, Arc<Conn>)>,
}

/// Set a jar up from `state`: everything [`run`] or an upgrade's new image does that can fail, and
/// nothing that starts a thread.
pub(crate) fn prepare(
    cfg: Config,
    mut state: State,
    (child_pid, pending): (u32, Option<File>),
    master: OwnedFd,
    listener: UnixListener,
    conns: Vec<(ConnState, UnixStream)>,
) -> anyhow::Result<Ready> {
    // An upgrade carries the owner's live connection: the exit went to it if
    // it was sent one (`State::exit_sent_to`).
    state.exit_sent_to = conns
        .iter()
        .map(|(cs, _)| cs)
        .find(|cs| cs.role == Role::Owner && cs.exit_sent && state.owner == Some(cs.id))
        .map(|cs| cs.id);
    // Neither the PTY's reader nor its writer may block on it: each polls,
    // and a write the program has no room for waits its turn.
    let flags = rustix::fs::fcntl_getfl(&master).context("the PTY's flags")?;
    rustix::fs::fcntl_setfl(&master, flags | rustix::fs::OFlags::NONBLOCK)
        .context("the PTY, non-blocking")?;
    let reader = File::from(master.try_clone().context("PTY reader")?);
    let input = File::from(master.try_clone().context("PTY writer")?);
    listener.set_nonblocking(true)?;
    let exited = state.exit.is_some();
    let pty_eof = state.pty_eof;
    let shared = Arc::new(Shared {
        uid: rustix::process::geteuid().as_raw(),
        state: Mutex::new(state),
        cv: Condvar::new(),
        master,
        inbox: Mutex::new(Inbox::default()),
        inbox_cv: Condvar::new(),
        listener: Mutex::new(listener),
        fds: Mutex::new(()),
        child_pid: std::sync::atomic::AtomicU32::new(child_pid),
        pending: Mutex::new(pending),
        cfg,
        conns: Mutex::new(HashMap::new()),
        tokenless: Mutex::new(VecDeque::new()),
        next_ticket: AtomicU64::new(1),
        upgrade_claimed: AtomicBool::new(false),
        upgrading: AtomicBool::new(false),
        parked: Mutex::new(HashSet::new()),
        park_cv: Condvar::new(),
        pty_done: AtomicBool::new(pty_eof),
        waiter_done: AtomicBool::new(exited),
        told_stopped: AtomicBool::new(false),
        asked: Mutex::new(None),
        drain: Mutex::new(Drain::default()),
        park_bell: Bell::new()?,
        lookup_bell: Bell::new()?,
        pump_bell: Bell::new()?,
    });
    let conns = conns
        .into_iter()
        .map(|(cs, stream)| {
            let conn = accept::register(&shared, cs.id, cs.role, Arc::new(stream));
            *conn.cursor.lock().unwrap_or_else(PoisonError::into_inner) = cs.cursor;
            conn.exit_sent.store(cs.exit_sent, Ordering::SeqCst);
            conn.fg_sent.store(cs.fg_sent, Ordering::SeqCst);
            (cs.id, conn)
        })
        .collect();
    Ok(Ready {
        shared,
        reader,
        input,
        conns,
    })
}

/// Where a jar's threads wait until every one of them has started: `Some`
/// once it is settled whether they run (`true`) or go untouched.
#[derive(Default)]
struct Gate {
    open: Mutex<Option<bool>>,
    cv: Condvar,
}

impl Gate {
    /// Wait until it is settled, and say whether to run.
    fn wait(&self) -> bool {
        let open = self.open.lock().unwrap_or_else(PoisonError::into_inner);
        *self
            .cv
            .wait_while(open, |o| o.is_none())
            .unwrap_or_else(PoisonError::into_inner)
            == Some(true)
    }

    fn settle(&self, run: bool) {
        *self.open.lock().unwrap_or_else(PoisonError::into_inner) = Some(run);
        self.cv.notify_all();
    }
}

/// A thread of a jar's start, and what it runs.
type Job = (&'static str, Box<dyn FnOnce() + Send>);

impl Ready {
    /// Start the jar's threads and serve its socket until the jar ends.
    /// Never returns on success: the reaper ends the process.
    pub(crate) fn serve(self) -> anyhow::Result<()> {
        let shared = self.launch()?;
        accept_loop(&shared)
    }

    /// Start the jar's threads, all or none: each waits at a gate until
    /// every one has started, and a thread the OS refuses fails the start with
    /// the others gone untouched, so a new image still holds what crossed. The
    /// acceptor is left to the caller.
    pub(crate) fn launch(self) -> anyhow::Result<Arc<Shared>> {
        let Self {
            shared,
            reader,
            input,
            conns,
        } = self;
        let mut jobs: Vec<Job> = Vec::new();
        for (id, conn) in conns {
            let shared = Arc::clone(&shared);
            jobs.push((
                "jar-resumed",
                Box::new(move || {
                    let build = crate::store::build_of(
                        &crate::upgrade::own_image(),
                        &crate::upgrade::copies_dir(&shared),
                    );
                    conn.send(&shared, &Msg::Upgraded { build });
                    conn::run_conn(&shared, id, &conn);
                }),
            ));
        }
        if !shared.pty_done.load(Ordering::SeqCst) {
            let shared = Arc::clone(&shared);
            jobs.push(("jar-pty", Box::new(move || life::pump_pty(&shared, reader))));
        }
        {
            let shared = Arc::clone(&shared);
            // spyc finds this thread by its name (`pane::unread`).
            jobs.push((
                "jar-input",
                Box::new(move || input::feed_pty(&shared, input)),
            ));
        }
        if !shared.waiter_done.load(Ordering::SeqCst) {
            let shared = Arc::clone(&shared);
            jobs.push(("jar-waiter", Box::new(move || life::wait_child(&shared))));
        }
        {
            let shared = Arc::clone(&shared);
            jobs.push(("jar-reaper", Box::new(move || life::reap(&shared))));
        }
        if let Some(wait) = shared.cfg.start_on_owner
            && shared.child_pid() == 0
        {
            let shared = Arc::clone(&shared);
            jobs.push((
                "jar-first-owner",
                Box::new(move || life::await_first_owner(&shared, wait)),
            ));
        }
        let gate = Arc::new(Gate::default());
        for (name, job) in jobs {
            let waits = Arc::clone(&gate);
            let started = crate::threads::start(name, move || {
                if waits.wait() {
                    job();
                }
            });
            if let Err(e) = started {
                gate.settle(false);
                return Err(anyhow::Error::new(e).context(format!("start the jar's {name} thread")));
            }
        }
        end::on_panic(shared.cfg.socket.clone());
        // Opened before the gate lets a thread begin, so before the jar
        // serves anyone.
        #[cfg(debug_assertions)]
        let tie = lifeline::tie();
        gate.settle(true);
        #[cfg(debug_assertions)]
        lifeline::watch(&shared, tie);
        Ok(shared)
    }
}

/// Take new connections until the jar ends.
pub(crate) fn accept_loop(shared: &Arc<Shared>) -> ! {
    end::checks_here();
    let mut next_check = Instant::now() + first_socket_check();
    let mut room = Room::new();
    loop {
        if shared.upgrading() {
            shared.park(Who::Acceptor);
            // A jar's own pause for an upgrade starts a lookup's 5 s over
            // (#1788).
            accept::restart_lookups(shared, Instant::now());
            continue;
        }
        // Hushed before the lookups are looked at, so one welcomed meanwhile
        // rings it again.
        shared.lookup_bell.hush();
        let lookup_due = accept::close_lookups_due(shared);
        if Instant::now() >= next_check {
            crate::pause::at("socket-check");
            let (fresh, in_place) = check_address(&shared.cfg.socket, Some(&shared.fds));
            if let Some(fresh) = fresh
                && fresh.set_nonblocking(true).is_ok()
            {
                *shared
                    .listener
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner) = fresh;
            }
            next_check = Instant::now() + next_socket_check(in_place);
            crate::pause::at("socket-checked");
        }
        let listener = shared
            .listener
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        // Until a connection comes, a park, a lookup's welcome or deadline,
        // or the next socket check.
        let woke = wait_for(
            &*listener,
            rustix::event::PollFlags::IN,
            &[&shared.park_bell, &shared.lookup_bell],
            Some(lookup_due.map_or(next_check, |by| by.min(next_check))),
        );
        if woke != Woke::Ready {
            continue;
        }
        let accepted = {
            let _fds = shared.fds.lock().unwrap_or_else(PoisonError::into_inner);
            // A test stops here, the connection about to be taken (#1614).
            crate::pause::at_once_ready("accepting");
            room.accept(&listener)
        };
        drop(listener);
        let Some(accepted) = accepted else {
            // No descriptor to take one with: the connection waits in the
            // queue, and the listener stays readable, so wait a tick rather
            // than spin.
            crate::pause::at("accept-full");
            thread::sleep(TICK);
            continue;
        };
        let Ok((stream, _)) = accepted else {
            thread::sleep(TICK);
            continue;
        };
        let _ = stream.set_nonblocking(false);
        // Before the jar's first write to it, a refusal included.
        no_sigpipe(&stream);
        let sock = Arc::new(stream);
        let ticket = accept::admit(shared, &sock);
        let started = {
            let shared = Arc::clone(shared);
            let sock = Arc::clone(&sock);
            crate::threads::start("jar-conn", move || accept::serve(&shared, sock, ticket))
        };
        // A connection the jar has no thread for is closed unanswered, and the
        // jar takes the next.
        if started.is_err() {
            accept::let_go(shared, ticket);
            let _ = sock.shutdown(std::net::Shutdown::Both);
        }
    }
}

/// How often the jar checks that its socket's path is still there, and
/// freshens its files' times: once a minute, a cleaner of `$TMPDIR`
/// working in days (issue #1425).
pub const SOCKET_CHECK: Duration = Duration::from_secs(60);

/// [`SOCKET_CHECK`], or in a debug build `SPYC_JAR_SOCKET_CHECK_MS`, for a
/// test that deletes a jar's socket or lock file and waits for it back. A
/// release build reads no environment for it.
#[cfg(debug_assertions)]
fn socket_check() -> Duration {
    crate::knobs::var("SPYC_JAR_SOCKET_CHECK_MS")
        .ok()
        .and_then(|ms| ms.parse().ok())
        .map_or(SOCKET_CHECK, Duration::from_millis)
}

#[cfg(not(debug_assertions))]
const fn socket_check() -> Duration {
    SOCKET_CHECK
}

/// When the jar's first socket check runs: [`socket_check`]'s interval
/// after it starts, or in a debug build `SPYC_JAR_SOCKET_FIRST_CHECK_MS`,
/// for a test that needs one check soon and none after it for a long time.
#[cfg(debug_assertions)]
fn first_socket_check() -> Duration {
    crate::knobs::var("SPYC_JAR_SOCKET_FIRST_CHECK_MS")
        .ok()
        .and_then(|ms| ms.parse().ok())
        .map_or_else(socket_check, Duration::from_millis)
}

#[cfg(not(debug_assertions))]
const fn first_socket_check() -> Duration {
    socket_check()
}

/// The socket's path is the jar's one address, and a cleaner may delete it:
/// macOS removes what's left untouched in `$TMPDIR` for days, and a
/// listening socket's file is never touched. A jar whose path has gone binds
/// a new socket there; one whose path holds something else leaves it be.
/// It binds only in a directory that is its user's alone, as at its start: one
/// another user made where the jar's was, or can write in, could hold their
/// socket at its address. It says so once, and looks again at the next check.
/// Hands back the listener it bound, and whether the path holds something.
fn keep_socket(path: &Path, fds: Option<&Mutex<()>>) -> (Option<UnixListener>, bool) {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    static SAID: AtomicBool = AtomicBool::new(false);
    if path.symlink_metadata().is_ok() {
        return (None, true);
    }
    if let Some(dir) = path.parent() {
        let _ = std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir);
        if let Err(e) = crate::store::private_dir(dir) {
            if !SAID.swap(true, Ordering::SeqCst) {
                crate::said::say(format_args!(
                    "spyc-jar: not listening again at {}: its directory is open to others or \
                     not this user's ({e:#})",
                    path.display()
                ));
            }
            return (None, false);
        }
    }
    let bound = {
        let _fds = fds.map(|fds| fds.lock().unwrap_or_else(PoisonError::into_inner));
        UnixListener::bind(path)
    };
    let Ok(fresh) = bound else {
        return (None, false);
    };
    let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
    (Some(fresh), true)
}

/// One socket check of the jar at `socket`, holding the jar's address: the
/// socket bound again and the lock file made again when they have gone,
/// both freshened (SPYC-TRAP `jar-files-stay-fresh`). Hands back a listener
/// it bound, and whether both files are in place. The acceptor runs it, and
/// so does a held jar's keeper (`held.rs`). The bind holds `fds`, the jar's
/// [`Shared::fds`] when it may start its program meanwhile.
pub(crate) fn check_address(
    socket: &Path,
    fds: Option<&Mutex<()>>,
) -> (Option<UnixListener>, bool) {
    end::check_begins();
    let address = end::address();
    let (fresh, socket_there) = keep_socket(socket, fds);
    let lock_there = crate::lock::keep(socket);
    crate::lock::freshen(socket);
    drop(address);
    end::check_done();
    (fresh, socket_there && lock_there)
}

/// How soon a short check follows one that couldn't put the jar's files
/// back: a logout on Linux removes `$XDG_RUNTIME_DIR`, which the jar can't make
/// again, and the next login brings it back empty. A spyc that looks before the
/// jar's files are back starts the program again, so the jar looks this often
/// until they are.
const SOCKET_RETRY: Duration = Duration::from_secs(2);

/// When the next socket check runs: a minute away with the jar's files in
/// place, [`SOCKET_RETRY`] while they can't be put back.
// SPYC-TRAP(jar-address-back-soon): a check that can't put the files back
// is followed within 2 s; a minute's wait after a login is a minute in which
// a restore starts the program twice.
pub(crate) fn next_socket_check(in_place: bool) -> Duration {
    if in_place {
        socket_check()
    } else {
        SOCKET_RETRY.min(socket_check())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A wait for an owner's frame that a signal interrupts goes on to its
    /// deadline; a poll that finds nothing, or fails any other way, ends it as
    /// the deadline does.
    #[test]
    fn an_interrupted_poll_is_asked_again_within_the_deadline() {
        use std::io::ErrorKind::TimedOut;
        let until = Instant::now() + Duration::from_secs(5);
        let mut polls = 0;
        let waited = ready_by(until, |_| {
            polls += 1;
            if polls < 3 {
                Err(rustix::io::Errno::INTR)
            } else {
                Ok(true)
            }
        });
        assert!(
            waited.is_ok(),
            "an interrupted poll ended the wait: {waited:?}"
        );
        assert_eq!(polls, 3, "asked again after each interruption");
        let kind = |r: std::io::Result<()>| r.unwrap_err().kind();
        assert_eq!(kind(ready_by(until, |_| Ok(false))), TimedOut);
        assert_eq!(
            kind(ready_by(until, |_| Err(rustix::io::Errno::BADF))),
            TimedOut
        );
        assert_eq!(kind(ready_by(Instant::now(), |_| Ok(true))), TimedOut);
    }

    /// Through `By::read` itself: a read whose poll a signal interrupts reads
    /// the frame's bytes once the poll answers, rather than end as a deadline
    /// passed. The jar installs no handler, so the interruption is a poll's of
    /// the test's.
    #[test]
    fn a_read_whose_poll_is_interrupted_reads_what_comes() {
        use std::io::Write as _;
        use std::sync::atomic::{AtomicUsize, Ordering};
        static POLLS: AtomicUsize = AtomicUsize::new(0);
        fn interrupted_once(sock: &UnixStream, wait: Duration) -> rustix::io::Result<bool> {
            if POLLS.fetch_add(1, Ordering::SeqCst) == 0 {
                return Err(rustix::io::Errno::INTR);
            }
            poll_in(sock, wait)
        }
        let (ours, mut theirs) = UnixStream::pair().unwrap();
        theirs.write_all(b"frame").unwrap();
        let mut by = By {
            poll: interrupted_once,
            ..By::until(&ours, Instant::now() + Duration::from_secs(5))
        };
        let mut buf = [0u8; 8];
        let read = by.read(&mut buf).map_err(|e| e.kind());
        assert_eq!(read, Ok(5), "an interrupted poll ended the read");
        assert_eq!(&buf[..5], b"frame");
        assert_eq!(
            POLLS.load(Ordering::SeqCst),
            2,
            "asked again after the interruption"
        );
    }
}
