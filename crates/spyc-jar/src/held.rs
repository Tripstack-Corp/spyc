//! A new image that took over an upgrade and couldn't resume holds what it
//! was handed, rather than lose the program with itself
//! (`docs/architecture/jars/wire-v1.md` → "Upgrading: where each check runs",
//! the new image's containment).
//!
//! What crossed the `exec` stays open: the PTY master, drained so the
//! program never blocks on a full terminal; the listener; and every
//! connection. Each connection that crossed hears why once, as reason 7
//! ([`reason::UPGRADE_FAILED`]), then has `Ping` and `Describe` answered and
//! everything else refused the same way. A new connection may look the jar
//! up; any other role is refused with reason 7, since nothing can attach.
//!
//! The jar ends with its program. Once no connection that crossed is left,
//! nobody can reach the program again, so the jar ends it as a closed
//! terminal would and goes.

use std::collections::VecDeque;
use std::fs::File;
use std::io::Read;
use std::os::fd::OwnedFd;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use crate::proto::{self, Msg, Role, reason};

/// What crossed the `exec`, in the order the old image sent it.
pub struct Crossed {
    pub listener: Option<UnixListener>,
    pub master: Option<OwnedFd>,
    pub conns: Vec<UnixStream>,
}

struct Held {
    /// The jar's user: the one user a connection is answered for.
    uid: u32,
    why: String,
    socket: Option<PathBuf>,
    master: Option<OwnedFd>,
    /// The program's pid, the leader of the PTY's session (`pty-child`
    /// calls `setsid` and `exec`s it), read as the hold begins: a held jar
    /// knows it without the blob (#1722), and lives no longer than it.
    /// `0` if the PTY can't say.
    program_pid: u32,
    /// Bytes the program printed that nobody will read.
    drained: AtomicU64,
    /// Connections that crossed and are still open.
    open: Mutex<usize>,
    /// No child is left to reap.
    childless: Mutex<bool>,
    childless_cv: Condvar,
    lookups: Mutex<VecDeque<Arc<Lookup>>>,
    /// The acceptor on the socket now at the jar's path, which a rebind
    /// stops before it starts the next.
    acceptor: Mutex<Option<Acceptor>>,
}

/// A lookup's connection, and when the acceptor closes it.
struct Lookup {
    sock: UnixStream,
    /// By when its `hello` comes, from its accept; once it is welcomed
    /// (`true`), by when it asks its question and takes every answer.
    by: Mutex<(Instant, bool)>,
}

impl Lookup {
    /// One just accepted: its `hello` is due within [`WAIT`].
    fn accepted(sock: UnixStream) -> Self {
        Self {
            sock,
            by: Mutex::new((Instant::now() + WAIT, false)),
        }
    }

    fn deadline(&self) -> (Instant, bool) {
        *self.by.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Start its 5 s for its question and answers, as its welcome goes.
    /// False, and no welcome, once its `hello`'s deadline has passed: the
    /// acceptor no longer waits on it then.
    fn welcome(&self) -> bool {
        let mut by = self.by.lock().unwrap_or_else(PoisonError::into_inner);
        let now = Instant::now();
        if now >= by.0 {
            return false;
        }
        *by = (now + WAIT, true);
        true
    }
}

/// Close every welcomed lookup past its deadline, earliest first: the
/// acceptor's part, the one place a lookup is closed at its deadline,
/// whatever its thread is doing (#1789). One still unwelcomed past its
/// `hello`'s deadline is its own thread's to refuse. Returns the next
/// deadline to come.
fn close_lookups_due(held: &Held) -> Option<Instant> {
    let now = Instant::now();
    let mut due = Vec::new();
    let mut next: Option<Instant> = None;
    for lookup in held
        .lookups
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .iter()
    {
        let (by, welcomed) = lookup.deadline();
        if by > now {
            next = Some(next.map_or(by, |n| n.min(by)));
        } else if welcomed {
            due.push((by, Arc::clone(lookup)));
        }
    }
    due.sort_by_key(|(by, _)| *by);
    for (_, lookup) in due {
        let _ = lookup.sock.shutdown(std::net::Shutdown::Both);
    }
    next
}

/// One acceptor: the bell that stops it, and its thread, which the
/// hold's own thread, the first, has none of.
struct Acceptor {
    stop: Option<Arc<crate::jar::Bell>>,
    thread: Option<thread::JoinHandle<()>>,
}

/// How long a lookup's question and every answer to it may take from its
/// welcome, and how often the drain looks again for output.
const WAIT: Duration = Duration::from_secs(5);
/// How long the program has to go after `SIGHUP` before `SIGKILL`.
const HANGUP_GRACE: Duration = Duration::from_secs(2);
/// The most lookups open at once; the oldest is closed to admit another.
const MAX_LOOKUPS: usize = 16;

/// Hold `crossed` after a resume that failed with `cause`, until the program
/// ends or nobody is left to reach it. Never returns.
pub fn hold(crossed: Crossed, cause: &str) -> ! {
    let Crossed {
        listener,
        master,
        conns,
    } = crossed;
    let socket = listener
        .as_ref()
        .and_then(|l| l.local_addr().ok())
        .and_then(|a| a.as_pathname().map(Path::to_path_buf));
    if let Some(socket) = &socket {
        crate::record::note(
            socket,
            crate::record::Kind::Failure,
            &format!("the upgrade's new image holds its program: {cause}"),
        );
    }
    let program_pid = master
        .as_ref()
        .and_then(crate::process::session_of_terminal)
        .and_then(|p| u32::try_from(p).ok())
        .unwrap_or(0);
    let held = Arc::new(Held {
        uid: rustix::process::geteuid().as_raw(),
        why: format!(
            "the upgrade's new binary couldn't resume ({cause}); the jar holds its program and serves nothing else"
        ),
        socket,
        master,
        program_pid,
        drained: AtomicU64::new(0),
        open: Mutex::new(conns.len()),
        childless: Mutex::new(false),
        childless_cv: Condvar::new(),
        lookups: Mutex::new(VecDeque::new()),
        acceptor: Mutex::new(None),
    });
    // A thread the OS refuses here costs what it would have done, never what is
    // held: undrained, the program waits on a full terminal; unreaped, the jar
    // ends with its last connection instead.
    if let Some(pty) = held.master.as_ref().and_then(|m| m.try_clone().ok()) {
        let held = Arc::clone(&held);
        let _ = crate::threads::start("held-drain", move || drain(&held, File::from(pty)));
    }
    {
        let held = Arc::clone(&held);
        let _ = crate::threads::start("held-reaper", move || reap(&held));
    }
    if let Some(socket) = held.socket.clone() {
        let held = Arc::clone(&held);
        let _ = crate::threads::start("held-keeper", move || keep(&held, &socket));
    }
    if conns.is_empty() {
        end(&held);
    }
    for sock in conns {
        let sock = Arc::new(sock);
        let started = {
            let held = Arc::clone(&held);
            let sock = Arc::clone(&sock);
            crate::threads::start("held-conn", move || carried(&held, &sock))
        };
        if started.is_err() {
            let _ = sock.shutdown(std::net::Shutdown::Both);
            gone(&held);
        }
    }
    // The hold's own thread is the first acceptor, until a rebind stops it.
    if let Some(listener) = listener {
        let stop = crate::jar::Bell::new().ok().map(Arc::new);
        *held.acceptor.lock().unwrap_or_else(PoisonError::into_inner) = Some(Acceptor {
            stop: stop.clone(),
            thread: None,
        });
        accept(&held, &listener, stop.as_deref());
    }
    loop {
        thread::park();
    }
}

/// Read the program's output and drop it, so the program never waits on a
/// terminal nobody reads.
fn drain(held: &Held, mut pty: File) {
    let mut buf = vec![0u8; 8192];
    loop {
        if !crate::jar::ready(&pty, rustix::event::PollFlags::IN, WAIT) {
            continue;
        }
        match pty.read(&mut buf) {
            Ok(0) => return,
            Ok(n) => {
                held.drained.fetch_add(n as u64, Ordering::Relaxed);
            }
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted
                ) => {}
            // The program's side has closed.
            Err(_) => return,
        }
    }
}

/// Reap the program, writing how it ended to the record (#1792), and end
/// the jar once no child is left. Another child's end, a holder's the resume
/// failed too soon to end, is a note: only the program's is how the program
/// ended (#2090). With no pid from the PTY, any child's is taken for it.
fn reap(held: &Held) {
    use crate::record::Kind;
    loop {
        match rustix::process::wait(rustix::process::WaitOptions::empty()) {
            Ok(Some((pid, status))) => {
                if let Some(socket) = &held.socket {
                    let pid = pid.as_raw_nonzero().get();
                    let programs = held.program_pid == 0
                        || u32::try_from(pid).is_ok_and(|p| p == held.program_pid);
                    let (kind, line) = if programs {
                        (
                            Kind::ProgramEnd,
                            crate::record::program_ended(pid, status.into()),
                        )
                    } else {
                        let how = crate::record::ended(status.into());
                        (Kind::Note, format!("another child, pid {pid}, {how}"))
                    };
                    crate::record::note(socket, kind, &line);
                }
            }
            Ok(None) | Err(rustix::io::Errno::INTR) => {}
            Err(_) => break,
        }
    }
    *held
        .childless
        .lock()
        .unwrap_or_else(PoisonError::into_inner) = true;
    held.childless_cv.notify_all();
    finish(held);
}

/// One connection that crossed: told why, then answered until it goes.
/// It has gone when it closes: a write to a client that stops reading waits
/// for it, since a stalled write says the client is slow, not gone, and the
/// last connection's end ends the program (#1922).
fn carried(held: &Held, sock: &UnixStream) {
    crate::jar::no_sigpipe(sock);
    let _ = sock.set_nonblocking(false);
    let _ = sock.set_read_timeout(None);
    let _ = sock.set_write_timeout(None);
    let refused = || Msg::Refused {
        reason: reason::UPGRADE_FAILED,
        why: held.why.clone(),
    };
    let mut s = sock;
    // Its end is all that ends the program once spyc has gone, and a read
    // that waits can miss it (#2582).
    let mut from = crate::awaited::Awaited(sock);
    if proto::write_msg(&mut s, &refused()).is_ok() {
        loop {
            let reply = match proto::read_msg(&mut from) {
                Ok(Some(Msg::Ping { n })) => Msg::Pong { n },
                Ok(Some(Msg::Describe)) => Msg::Description {
                    fields: describe(held),
                },
                Ok(Some(_)) => refused(),
                Ok(None) => continue,
                Err(proto::ReadError::UnknownCritical(kind)) => Msg::Unsupported { kind },
                Err(_) => break,
            };
            if proto::write_msg(&mut s, &reply).is_err() {
                break;
            }
        }
    }
    let _ = sock.shutdown(std::net::Shutdown::Both);
    gone(held);
}

/// A connection that crossed has gone; the jar ends with the last.
fn gone(held: &Held) {
    let mut open = held.open.lock().unwrap_or_else(PoisonError::into_inner);
    *open = open.saturating_sub(1);
    if *open == 0 {
        drop(open);
        end(held);
    }
}

/// Keep the jar's socket and lock file as a running jar's acceptor does
/// (SPYC-TRAP `jar-files-stay-fresh`, `jar-address-back-soon`): a held jar
/// may be left for days, and a cleaner or a logout that took both would let a
/// spyc start its program again beside it. A socket bound again replaces the
/// acceptor ([`serve`]).
fn keep(held: &Arc<Held>, socket: &Path) -> ! {
    let mut wait = crate::jar::next_socket_check(true);
    loop {
        thread::sleep(wait);
        let (fresh, in_place) = crate::jar::check_address(socket, None);
        if let Some(listener) = fresh {
            serve(held, listener);
        }
        wait = crate::jar::next_socket_check(in_place);
    }
}

/// Serve `listener`, bound again at the jar's path, in place of the acceptor
/// on the socket that went: that one is stopped and, run on a thread of its
/// own, joined, so it and its descriptors don't outlive its socket. An acceptor
/// with no bell, made when a pipe couldn't be, is left to wait on.
fn serve(held: &Arc<Held>, listener: UnixListener) {
    let stop = crate::jar::Bell::new().ok().map(Arc::new);
    let started = {
        let held = Arc::clone(held);
        let stop = stop.clone();
        crate::threads::start("held-accept", move || {
            accept(&held, &listener, stop.as_deref());
        })
    };
    let Ok(thread) = started else {
        return;
    };
    let previous = held
        .acceptor
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .replace(Acceptor {
            stop,
            thread: Some(thread),
        });
    if let Some(Acceptor {
        stop: Some(stop),
        thread,
    }) = previous
    {
        stop.ring();
        if let Some(thread) = thread {
            let _ = thread.join();
        }
    }
}

/// How often a held socket tries again after a failed accept.
const ACCEPT_RETRY: Duration = Duration::from_millis(100);

/// Take new connections: lookups are answered, nothing else is let in.
/// Waits for one, or for `stop` to ring, when it returns.
fn accept(held: &Arc<Held>, listener: &UnixListener, stop: Option<&crate::jar::Bell>) {
    use crate::jar::{Woke, wait_for};
    let _ = listener.set_nonblocking(true);
    let mut room = crate::jar::Room::new();
    let stopped = || stop.is_some_and(crate::jar::Bell::rung);
    loop {
        let bells: Vec<&crate::jar::Bell> = stop.into_iter().collect();
        let due = close_lookups_due(held);
        // The stop before the listener: one stopped at the descriptor limit
        // with a connection queued would otherwise try for it until a
        // descriptor frees, its keeper waiting to join it.
        match wait_for(listener, rustix::event::PollFlags::IN, &bells, due) {
            Woke::Bell => return,
            Woke::Deadline => continue,
            Woke::Ready if stopped() => return,
            Woke::Ready => {}
        }
        let Some(Ok((sock, _))) = room.accept(listener) else {
            thread::sleep(ACCEPT_RETRY);
            continue;
        };
        let conn = Arc::new(Lookup::accepted(sock));
        {
            let mut open = held.lookups.lock().unwrap_or_else(PoisonError::into_inner);
            open.push_back(Arc::clone(&conn));
            while open.len() > MAX_LOOKUPS {
                if let Some(oldest) = open.pop_front() {
                    let _ = oldest.sock.shutdown(std::net::Shutdown::Both);
                }
            }
        }
        let forget = |held: &Held, conn: &Arc<Lookup>| {
            held.lookups
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .retain(|l| !Arc::ptr_eq(l, conn));
        };
        let started = {
            let held = Arc::clone(held);
            let conn = Arc::clone(&conn);
            crate::threads::start("held-lookup", move || {
                lookup(&held, &conn);
                forget(&held, &conn);
            })
        };
        if started.is_err() {
            let _ = conn.sock.shutdown(std::net::Shutdown::Both);
            forget(held, &conn);
        }
    }
}

/// A new connection: its `hello`, then one question if it is a lookup.
fn lookup(held: &Held, conn: &Lookup) {
    let sock = &conn.sock;
    if !crate::jar::peer_is(sock, held.uid) {
        return;
    }
    crate::jar::no_sigpipe(sock);
    let _ = sock.set_nonblocking(false);
    let _ = sock.set_write_timeout(Some(WAIT));
    let answer = |msg: &Msg| proto::write_msg(&mut &*sock, msg).is_ok();
    // Each read waits for what is left of one deadline, polled again after a
    // signal, rather than a socket's read timeout, which each read of a frame
    // starts over.
    let mut hello = crate::jar::By::until(sock, conn.deadline().0);
    let Ok(Some(Msg::Hello { version, role, .. })) =
        proto::read_msg_max(&mut hello, proto::MAX_HELLO)
    else {
        answer(&Msg::Refused {
            reason: reason::INVALID,
            why: "expected a hello".into(),
        });
        return;
    };
    if version == 0 {
        answer(&Msg::Refused {
            reason: reason::VERSION_NOT_SERVED,
            why: format!("jar speaks version {}", proto::VERSION),
        });
        return;
    }
    if role != Role::Lookup {
        answer(&Msg::Refused {
            reason: reason::UPGRADE_FAILED,
            why: held.why.clone(),
        });
        return;
    }
    // From the welcome on, the acceptor closes the lookup at its 5 s,
    // whatever a read or a write is doing (#1789): neither has a time of its
    // own.
    if !conn.welcome() || sock.set_write_timeout(None).is_err() {
        return;
    }
    let (rows, cols) = held
        .master
        .as_ref()
        .and_then(|m| rustix::termios::tcgetwinsize(m).ok())
        .map_or((0, 0), |w| (w.ws_row, w.ws_col));
    let welcomed = answer(&Msg::Welcome {
        version: version.min(proto::VERSION),
        child_pid: 0,
        head: 0,
        base: 0,
        rows,
        cols,
    });
    if !welcomed {
        return;
    }
    // The frame rule, as `carried` keeps it: an unknown kind is skipped if
    // ancillary and answered if critical, and the question is still to come,
    // within one deadline however many frames come first.
    let mut question = sock;
    let reply = loop {
        match proto::read_msg(&mut question) {
            Ok(Some(Msg::Ping { n })) => break Msg::Pong { n },
            Ok(Some(Msg::Describe)) => {
                break Msg::Description {
                    fields: describe(held),
                };
            }
            Ok(Some(_)) => {
                break Msg::Refused {
                    reason: reason::ROLE_NOT_PERMITTED,
                    why: "a lookup asks only what the jar is".into(),
                };
            }
            Ok(None) => {}
            Err(proto::ReadError::UnknownCritical(kind)) => {
                if !answer(&Msg::Unsupported { kind }) {
                    return;
                }
            }
            Err(_) => return,
        }
    };
    // A test stops here: the question read, its answer not yet written.
    crate::pause::at("held-lookup-asked");
    answer(&reply);
}

/// What a held jar says of itself: enough to be told apart and to keep its
/// binary's store entry, and why it holds.
fn describe(held: &Held) -> Vec<(String, String)> {
    let id = held
        .socket
        .as_deref()
        .and_then(Path::file_stem)
        .map_or_else(String::new, |s| s.to_string_lossy().into_owned());
    let copies = held
        .socket
        .as_deref()
        .and_then(Path::parent)
        .unwrap_or_else(|| Path::new("/"))
        .join(crate::store::COPIES);
    let image = crate::upgrade::own_image();
    [
        ("id", id),
        ("held", held.why.clone()),
        (
            "jar",
            format!("{} {}", crate::PACKAGE_VERSION, image.display()),
        ),
        ("build", crate::store::build_of(&image, &copies)),
        ("commit", crate::cli::commit().to_string()),
        ("pid", std::process::id().to_string()),
        ("program_pid", held.program_pid.to_string()),
        (
            "record",
            held.socket.as_deref().map_or_else(String::new, |s| {
                crate::record::path(s).display().to_string()
            }),
        ),
        (
            "drained",
            format!("{} bytes", held.drained.load(Ordering::Relaxed)),
        ),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_string(), v))
    .collect()
}

/// Nobody can reach the program again: hang it up as a closed terminal
/// would, kill it if it lingers, and go.
fn end(held: &Held) -> ! {
    use rustix::process::{Signal, kill_process_group};
    if let Some(mut group) = (held.master.as_ref()).and_then(crate::groups::Group::in_front) {
        if group.is_there() {
            let _ = kill_process_group(group.number(), Signal::HUP);
        }
        let gone = *held
            .childless_cv
            .wait_timeout_while(
                held.childless
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner),
                HANGUP_GRACE,
                |c| !*c,
            )
            .unwrap_or_else(PoisonError::into_inner)
            .0;
        // Its leader may have ended at the hangup, and the rest not.
        if !gone && group.look() {
            let _ = kill_process_group(group.number(), Signal::KILL);
        }
    }
    finish(held)
}

/// End the jar, taking its socket with it. Once only: the reaper and the
/// last connection may both get here.
fn finish(held: &Held) -> ! {
    static ENDING: AtomicBool = AtomicBool::new(false);
    if ENDING.swap(true, Ordering::SeqCst) {
        loop {
            thread::park();
        }
    }
    // Through the jar's end, which holds its address: a socket check between
    // the socket's going and the lock file's would leave a socket nothing
    // listens on (SPYC-TRAP `jar-end-holds-its-address`).
    let _address = held.socket.as_deref().map(crate::jar::leave);
    std::process::exit(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    /// A held jar of user `uid`, holding nothing.
    fn held_by(uid: u32) -> Held {
        Held {
            uid,
            why: "a test".into(),
            socket: None,
            master: None,
            program_pid: 0,
            drained: AtomicU64::new(0),
            open: Mutex::new(0),
            childless: Mutex::new(false),
            childless_cv: Condvar::new(),
            lookups: Mutex::new(VecDeque::new()),
            acceptor: Mutex::new(None),
        }
    }

    /// Held mode's own check of who connects: a held jar answers a lookup only
    /// from its own user. Held as another user's, the test's connection is
    /// closed before a byte of it is read; held as its own, the same lookup is
    /// welcomed.
    #[test]
    fn a_held_jar_answers_no_other_user() {
        let me = rustix::process::geteuid().as_raw();
        let ask = |uid: u32| {
            let (mut client, jar) = UnixStream::pair().expect("socketpair");
            let hello = Msg::Hello {
                version: 1,
                role: Role::Lookup,
                token: Vec::new(),
            };
            client.write_all(&proto::encode(&hello)).expect("hello");
            client
                .write_all(&proto::encode(&Msg::Ping { n: 1 }))
                .expect("ping");
            client
                .set_read_timeout(Some(Duration::from_secs(10)))
                .expect("a timeout");
            let answering =
                std::thread::spawn(move || lookup(&held_by(uid), &Lookup::accepted(jar)));
            let answer = proto::read_msg(&mut client);
            // A lookup still reading ends once the test's side is gone.
            drop(client);
            answering.join().expect("answered");
            answer
        };
        let own = ask(me);
        assert!(
            matches!(own, Ok(Some(Msg::Welcome { .. }))),
            "a lookup of the jar's user is welcomed: {own:?}"
        );
        let other = ask(me.wrapping_add(1));
        let closed = matches!(
            &other,
            Err(proto::ReadError::Io(e)) if matches!(
                e.kind(),
                std::io::ErrorKind::UnexpectedEof | std::io::ErrorKind::ConnectionReset
            )
        );
        assert!(
            closed,
            "one the jar's user didn't make is closed unheard: {other:?}"
        );
    }

    /// #2582: on macOS a read that waits as spyc closes its side can miss the
    /// end and wait for good, the program left running once spyc has gone. So
    /// a connection that crossed is looked at before each read. Here its
    /// reads never wait: one made with nothing there fails, and the
    /// connection would be closed on it.
    #[test]
    fn a_connection_that_crossed_waits_in_no_read() {
        let (mut client, jar) = UnixStream::pair().expect("socketpair");
        // The same socket: a copy that stops waiting stops the jar's too.
        let same = jar.try_clone().expect("a copy");
        // One more is open, or this one's end would end the test's process.
        let held = Held {
            open: Mutex::new(2),
            ..held_by(rustix::process::geteuid().as_raw())
        };
        let answering = std::thread::spawn(move || carried(&held, &jar));
        let told = proto::read_msg(&mut client);
        assert!(matches!(told, Ok(Some(Msg::Refused { .. }))), "{told:?}");
        same.set_nonblocking(true).expect("a read never waits");
        let ping = proto::encode(&Msg::Ping { n: 7 });
        // A byte at a time, each once the last was read: a read made straight
        // after one finds nothing.
        for byte in &ping {
            let _ = client.write_all(std::slice::from_ref(byte));
            let mut patience = crate::patience::Patience::new("a byte to be read");
            while rustix::io::ioctl_fionread(&same).expect("what is unread") > 0
                && !answering.is_finished()
            {
                patience.tick(String::new);
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        let answer = proto::read_msg(&mut client);
        drop(client);
        answering.join().expect("the connection's thread");
        assert!(
            matches!(answer, Ok(Some(Msg::Pong { n: 7 }))),
            "a connection still open was given up on: {answer:?}"
        );
    }

    /// A stopped acceptor stops before it takes another connection. One that
    /// took the listener's readiness first, at the jar's descriptor limit,
    /// could take no connection and would try again and again while its stop
    /// went unheard, and the keeper, joining it, would hold off the jar's
    /// socket checks. Stopped with a connection queued, it returns and leaves
    /// that connection queued.
    #[test]
    fn a_stopped_acceptor_takes_no_queued_connection() {
        let path = std::env::temp_dir().join(format!("held-stop-{}.sock", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let listener = UnixListener::bind(&path).expect("a listener");
        let queued = UnixStream::connect(&path).expect("a connection queued");
        let stop = crate::jar::Bell::new().expect("a bell");
        stop.ring();
        let me = rustix::process::geteuid().as_raw();
        accept(&Arc::new(held_by(me)), &listener, Some(&stop));
        let left = crate::jar::ready(&listener, rustix::event::PollFlags::IN, Duration::ZERO);
        drop(queued);
        let _ = std::fs::remove_file(&path);
        assert!(left, "the stopped acceptor took a queued connection");
    }
}
