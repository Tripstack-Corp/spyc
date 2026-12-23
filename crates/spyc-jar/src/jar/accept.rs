//! A new connection: who is at the other end (R26), its `hello`, and the
//! lease an owner takes with it.
//!
//! Until its `hello` shows the token, and for as long as it lasts if it is a
//! lookup, a connection is tokenless. At most [`MAX_TOKENLESS`] are open at
//! once, the oldest closed to admit another, so they can't take the threads
//! and descriptors that the jar's owner, its readers and an upgrade need
//! (review finding 5).

use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Instant;

use super::conn::{LOOKUP_DEADLINE, lookup_deadline, run_conn};
use super::{By, Conn, Outbox, Shared, State};
use crate::proto::{self, Msg, Role, reason};

/// The most tokenless connections open at once.
const MAX_TOKENLESS: usize = 16;

/// Whether a connection of `role` may join the `others` a handover would
/// carry besides the owner's: at most [`crate::handover::MAX_CONNS`] in
/// all, one place kept for an owner, so an upgrade's connections always
/// fit (S7(b), #1723). A lookup isn't carried; an owner always has its place.
const fn room_for(role: Role, others: usize) -> Result<(), (u16, &'static str)> {
    match role {
        Role::Lookup | Role::Owner => Ok(()),
        Role::Reader | Role::Program if others < crate::handover::MAX_CONNS - 1 => Ok(()),
        Role::Reader | Role::Program => Err((
            reason::UNSPECIFIED,
            "the jar has as many connections as an upgrade carries",
        )),
    }
}

/// The connections a handover would carry besides the owner's: every one
/// but lookups.
fn others_carried(shared: &Shared, st: &State) -> usize {
    shared
        .conns()
        .iter()
        .filter(|(id, c)| c.role != Role::Lookup && st.owner != Some(**id))
        .count()
}

pub(super) fn register(shared: &Shared, id: u64, role: Role, sock: Arc<UnixStream>) -> Arc<Conn> {
    no_sigpipe(&sock);
    let conn = Arc::new(Conn {
        role,
        peer_pid: peer_pid(&sock).unwrap_or(0),
        sock,
        outbox: Mutex::new(Outbox::default()),
        cursor: Mutex::new(None),
        replays: AtomicU64::new(0),
        exit_sent: AtomicBool::new(false),
        fg_sent: AtomicU32::new(0),
        closed: AtomicBool::new(false),
        // A lookup has no writer.
        writer_done: AtomicBool::new(role == Role::Lookup),
        released: AtomicBool::new(false),
        // Registered as its welcome goes: its 5 s start here.
        answer_by: Mutex::new((role == Role::Lookup).then(|| Instant::now() + lookup_deadline())),
    });
    shared.conns().insert(id, Arc::clone(&conn));
    if role == Role::Lookup {
        shared.lookup_bell.ring();
    }
    conn
}

/// Close every lookup past its deadline, earliest first: the acceptor's
/// part, the one place a lookup is closed at its deadline, whatever its
/// thread is doing (#1789). Returns the next deadline to come.
pub(super) fn close_lookups_due(shared: &Shared) -> Option<Instant> {
    let now = Instant::now();
    let mut due = Vec::new();
    let mut next: Option<Instant> = None;
    for conn in shared.conns().values() {
        match conn.answer_by() {
            Some(by) if by <= now => {
                if !conn.closed.load(Ordering::SeqCst) {
                    due.push((by, Arc::clone(conn)));
                }
            }
            Some(by) => next = Some(next.map_or(by, |n| n.min(by))),
            None => {}
        }
    }
    due.sort_by_key(|(by, _)| *by);
    for (_, conn) in due {
        conn.close();
    }
    next
}

/// Start every lookup's 5 s over at `at`, as the end of an upgrade's park
/// does (#1788).
pub(super) fn restart_lookups(shared: &Shared, at: Instant) {
    for conn in shared.conns().values() {
        conn.answer_from(at);
    }
}

/// Count a new connection as tokenless, closing the oldest past
/// [`MAX_TOKENLESS`]. Returns its ticket.
pub(super) fn admit(shared: &Shared, sock: &Arc<UnixStream>) -> u64 {
    let ticket = shared.next_ticket.fetch_add(1, Ordering::SeqCst);
    let mut open = shared
        .tokenless
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    open.push_back((ticket, Arc::clone(sock)));
    while open.len() > MAX_TOKENLESS {
        if let Some((_, oldest)) = open.pop_front() {
            let _ = oldest.shutdown(std::net::Shutdown::Both);
        }
    }
    ticket
}

/// A tokenless connection's place among them, given up when it is dropped:
/// once its `hello` shows the token, or once it ends.
struct Ticket<'a>(&'a Shared, u64);

impl Drop for Ticket<'_> {
    fn drop(&mut self) {
        let_go(self.0, self.1);
    }
}

/// Give up `ticket`'s place among the tokenless.
pub(super) fn let_go(shared: &Shared, ticket: u64) {
    shared
        .tokenless
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .retain(|(t, _)| *t != ticket);
}

/// The credentials the kernel recorded for the other end of `stream` when
/// it connected, read by nix as plain numbers: rustix makes a `Pid` of
/// their pid, which is 0 for a peer outside the jar's pid namespace.
#[cfg(target_os = "linux")]
fn peer_creds(stream: &UnixStream) -> std::io::Result<nix::sys::socket::UnixCredentials> {
    Ok(nix::sys::socket::getsockopt(
        stream,
        nix::sys::socket::sockopt::PeerCredentials,
    )?)
}

/// R26: the user at the other end of `stream`.
#[cfg(target_os = "linux")]
fn peer_uid(stream: &UnixStream) -> std::io::Result<u32> {
    Ok(peer_creds(stream)?.uid())
}

/// R26: the user at the other end of `stream`.
#[cfg(target_os = "macos")]
fn peer_uid(stream: &UnixStream) -> std::io::Result<u32> {
    Ok(nix::unistd::getpeereid(stream)?.0.as_raw())
}

/// R26: no way to tell who connected, so nobody may.
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn peer_uid(_stream: &UnixStream) -> std::io::Result<u32> {
    Err(std::io::Error::other(
        "no peer credentials on this platform",
    ))
}

/// R26: whether the peer on `stream` is `uid`. One that can't be told is not.
pub fn peer_is(stream: &UnixStream, uid: u32) -> bool {
    peer_uid(stream).is_ok_and(|p| p == uid)
}

/// The process at the other end of `stream`, as the kernel recorded it when
/// it connected.
#[cfg(target_os = "linux")]
pub fn peer_pid(stream: &UnixStream) -> std::io::Result<u32> {
    Ok(pid_of(&peer_creds(stream)?))
}

/// The pid in a peer's credentials; 0, for a peer outside the jar's pid
/// namespace, is a peer whose pid can't be known, as when it can't be read.
#[cfg(target_os = "linux")]
fn pid_of(creds: &nix::sys::socket::UnixCredentials) -> u32 {
    u32::try_from(creds.pid()).unwrap_or(0)
}

/// The process at the other end of `stream`, as the kernel recorded it when
/// it connected.
#[cfg(target_os = "macos")]
pub fn peer_pid(stream: &UnixStream) -> std::io::Result<u32> {
    let pid = nix::sys::socket::getsockopt(stream, nix::sys::socket::sockopt::LocalPeerPid)?;
    Ok(pid.unsigned_abs())
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub fn peer_pid(_stream: &UnixStream) -> std::io::Result<u32> {
    Err(std::io::Error::other(
        "no peer credentials on this platform",
    ))
}

/// Writing to a socket whose peer has gone answers `EPIPE` rather than raising
/// `SIGPIPE`, whatever the jar's disposition: a failed `exec` leaves it at
/// the default (review finding A1).
// SPYC-TRAP(jar-no-sigpipe): every socket the jar writes is made so here or
// by std, and every `sendmsg` carries [`NO_SIGNAL`]; one write that isn't
// ends the jar and its program after a failed upgrade.
#[cfg(target_os = "macos")]
pub fn no_sigpipe(stream: &UnixStream) {
    let _ = rustix::net::sockopt::set_socket_nosigpipe(stream, true);
}

/// Linux's std writes to a socket with `MSG_NOSIGNAL` already, and the jar's
/// own `sendmsg` calls carry [`NO_SIGNAL`].
#[cfg(not(target_os = "macos"))]
pub const fn no_sigpipe(_stream: &UnixStream) {}

/// What every `sendmsg` of the jar's carries: on Linux `MSG_NOSIGNAL`, which
/// `rustix` adds only when asked. macOS has no such flag; [`no_sigpipe`] on
/// the socket does it there.
#[cfg(target_os = "linux")]
pub const NO_SIGNAL: rustix::net::SendFlags = rustix::net::SendFlags::NOSIGNAL;

/// What every `sendmsg` of the jar's carries: nothing, [`no_sigpipe`] on the
/// socket does it.
#[cfg(not(target_os = "linux"))]
pub const NO_SIGNAL: rustix::net::SendFlags = rustix::net::SendFlags::empty();

/// A connected pair of sockets that never raise `SIGPIPE`: std makes no
/// socketpair so on macOS, as it does every other socket.
pub fn pair() -> std::io::Result<(UnixStream, UnixStream)> {
    let (a, b) = UnixStream::pair()?;
    no_sigpipe(&a);
    no_sigpipe(&b);
    Ok((a, b))
}

/// Queue for every connection of the program's own (role `program`) that
/// `msg` happened: an owner attached or went. The caller holds the state's
/// lock and wakes the writers once it lets go.
// SPYC-TRAP(jar-program-hears-each-owner-once): who is told is settled under
// the state's lock, as the owner changes; read after it, a program connecting
// beside an owner heard it twice, and an owner's going could follow the next's
// coming.
pub(super) fn queue_for_program(shared: &Shared, msg: &Msg) {
    let programs: Vec<Arc<Conn>> = shared
        .conns()
        .values()
        .filter(|c| c.role == Role::Program)
        .cloned()
        .collect();
    for c in programs {
        c.queue(msg);
    }
}

/// One new connection, holding `ticket` among the tokenless: its `hello`,
/// then [`run_conn`].
pub(super) fn serve(shared: &Arc<Shared>, sock: Arc<UnixStream>, ticket: u64) {
    let ticket = Ticket(shared, ticket);
    // Another user's process is refused before a byte of it is read, whatever
    // token it holds; the jar's directory being `0700` is the first fence.
    if !peer_is(&sock, shared.uid) {
        return;
    }
    let _ = sock.set_write_timeout(Some(LOOKUP_DEADLINE));
    let refuse = |reason: u16, why: String| {
        let mut s = &*sock;
        let _ = proto::write_msg(&mut s, &Msg::Refused { reason, why });
    };
    let Ok(Some(Msg::Hello {
        version,
        role,
        token,
    })) = proto::read_msg_max(&mut By::frame(&sock), proto::MAX_HELLO)
    else {
        refuse(reason::INVALID, "expected a hello".into());
        return;
    };
    // A hello names the highest version its client speaks; the welcome
    // answers with the one this connection speaks.
    if version == 0 {
        refuse(
            reason::VERSION_NOT_SERVED,
            format!("jar speaks version {}", proto::VERSION),
        );
        return;
    }
    let mut st = shared.lock();
    let allowed = match role {
        // The program is known by its pid, which the kernel recorded as it
        // connected; it holds no token, since it runs as whatever the user
        // started in the jar.
        Role::Program => {
            let ours = st.exit.is_none()
                && peer_pid(&sock).is_ok_and(|p| p != 0 && p == shared.child_pid());
            if ours {
                Ok(())
            } else {
                Err((reason::ROLE_NOT_PERMITTED, "not this jar's program"))
            }
        }
        Role::Owner | Role::Reader if !same_token(&st.token, &token) => {
            Err((reason::WRONG_TOKEN, "wrong token"))
        }
        Role::Owner if st.owner.is_some() => {
            Err((reason::OWNER_PRESENT, "the jar already has an owner"))
        }
        Role::Owner | Role::Reader | Role::Lookup => Ok(()),
    };
    // S7(b), #1723: no more connections than a handover carries.
    let allowed = allowed.and_then(|()| room_for(role, others_carried(shared, &st)));
    if let Err((r, why)) = allowed {
        drop(st);
        refuse(r, why.into());
        return;
    }
    let id = st.next_conn;
    st.next_conn += 1;
    // Decision M: the program held for its first owner starts now, before
    // the welcome, which carries its pid.
    if role == Role::Owner {
        match shared.start_program(&st) {
            Ok(Some(pid)) => super::life::watch_start(shared, pid, st.log.head),
            Ok(None) => {}
            Err(e) => {
                drop(st);
                let why = format!("the program didn't start: {e:#}");
                refuse(reason::UNSPECIFIED, why.clone());
                super::end::end(&shared.cfg.socket, 1, &why);
            }
        }
    }
    if role == Role::Owner {
        st.info.retain(|(k, _)| k != crate::state::OWNER_LEFT);
        st.owner = Some(id);
        st.exit_sent_to = None;
        st.had_owner = true;
        st.ownerless_since = None;
        st.acked = st.log.base.max(st.acked.min(st.log.head));
    }
    let welcome = Msg::Welcome {
        version: version.min(proto::VERSION),
        child_pid: shared.child_pid(),
        head: st.log.head,
        base: st.log.base,
        rows: st.rows,
        cols: st.cols,
    };
    let _ = sock.set_write_timeout(None);
    let conn = register(shared, id, role, sock);
    if role == Role::Lookup {
        drop(st);
        for msg in greeting(welcome) {
            conn.send(shared, &msg);
        }
    } else {
        for msg in greeting(welcome) {
            conn.queue(&msg);
        }
        tell_program_if_owned(shared, &st, &conn);
        shared.wake_held(&st);
        drop(st);
        drop(ticket);
    }
    run_conn(shared, id, &conn);
}

/// What a connection hears first: its `welcome`, and in a jar built to
/// differ, a frame version 1 doesn't know.
fn greeting(welcome: Msg) -> Vec<Msg> {
    #[cfg_attr(
        not(feature = "differ"),
        expect(unused_mut, reason = "only the jar built to differ adds")
    )]
    let mut msgs = vec![welcome];
    #[cfg(feature = "differ")]
    msgs.push(Msg::Differ {
        note: b"a jar built to differ".to_vec(),
    });
    msgs
}

/// Queue the program's `attached` for `conn`, just registered under `st`:
/// when it is an owner, or the program connecting while an owner is there.
fn tell_program_if_owned(shared: &Shared, st: &State, conn: &Conn) {
    match conn.role {
        Role::Owner => queue_for_program(shared, &Msg::Attached),
        Role::Program if st.owner.is_some() => {
            conn.queue(&Msg::Attached);
        }
        _ => {}
    }
}

/// Compare tokens in time that doesn't depend on where they first differ.
pub(super) fn same_token(want: &[u8], got: &[u8]) -> bool {
    want.len() == got.len() && want.iter().zip(got).fold(0u8, |d, (a, b)| d | (a ^ b)) == 0
}

/// A descriptor kept in reserve, so the jar calls `accept` only with room
/// for what it takes (issue #1338). At its descriptors' limit, macOS's
/// `accept` takes the queued connection and closes it, turning a client
/// away with end-of-file; Linux leaves it queued. With no room, the jar
/// takes nothing, and the connection waits in the queue, on both, until a
/// descriptor frees.
// SPYC-TRAP(jar-accepts-with-room): every accept gives up the reserve first;
// one made at the limit loses the connection it would have taken, on macOS.
pub struct Room(Option<std::fs::File>);

impl Room {
    pub fn new() -> Self {
        Self(spare())
    }

    /// Accept from `listener` with a descriptor free for it, or `None` when
    /// none is: the connection stays queued.
    pub fn accept(
        &mut self,
        listener: &std::os::unix::net::UnixListener,
    ) -> Option<std::io::Result<(UnixStream, std::os::unix::net::SocketAddr)>> {
        drop(self.0.take().or_else(spare)?);
        let accepted = listener.accept();
        self.0 = spare();
        Some(accepted)
    }
}

/// A descriptor to hold in reserve: `/dev/null`, close-on-exec as std
/// opens everything.
fn spare() -> Option<std::fs::File> {
    std::fs::File::open("/dev/null").ok()
}

#[cfg(test)]
mod tests {
    /// S7(b): readers and the program fill all but one of a handover's
    /// places, which an owner always has; lookups aren't carried.
    #[test]
    fn a_handover_has_room_for_its_owner_whoever_came_first() {
        use super::room_for;
        use crate::handover::MAX_CONNS;
        use crate::proto::Role;
        for role in [Role::Reader, Role::Program] {
            assert!(room_for(role, MAX_CONNS - 2).is_ok(), "{role:?}");
            assert!(room_for(role, MAX_CONNS - 1).is_err(), "{role:?}");
        }
        assert!(room_for(Role::Owner, MAX_CONNS - 1).is_ok());
        assert!(room_for(Role::Lookup, MAX_CONNS * 2).is_ok());
    }

    use super::*;
    use std::io::Write;
    use std::os::unix::net::UnixListener;
    use std::path::PathBuf;
    use std::time::Duration;

    #[test]
    fn a_peer_is_known_by_its_user() {
        let (a, _b) = UnixStream::pair().expect("socketpair");
        let me = rustix::process::geteuid().as_raw();
        assert!(peer_is(&a, me), "this process's own socket is this user's");
        assert!(!peer_is(&a, me.wrapping_add(1)), "and no other user's");
    }

    #[test]
    fn a_peer_is_known_by_its_pid() {
        let (a, _b) = UnixStream::pair().expect("socketpair");
        assert_eq!(peer_pid(&a).expect("a peer's pid"), std::process::id());
    }

    /// Linux records pid 0 for a peer outside the jar's pid namespace: it
    /// reads as a pid that can't be known, and the user beside it as given.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_peer_outside_the_pid_namespace_has_no_known_pid() {
        let creds = nix::sys::socket::UnixCredentials::from(nix::libc::ucred {
            pid: 0,
            uid: 1000,
            gid: 1000,
        });
        assert_eq!(pid_of(&creds), 0);
        assert_eq!(creds.uid(), 1000);
    }

    /// A directory under `/tmp` (a socket's path is short), removed when
    /// it is dropped.
    struct Dir(PathBuf);

    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// A jar of user `uid` set up, nothing started: no thread, no program.
    fn a_jar(dir: &Dir, uid: u32) -> Arc<Shared> {
        let cfg = crate::state::Config {
            socket: dir.0.join("j.sock"),
            argv: vec!["/bin/sh".into()],
            cwd: None,
            rows: 24,
            cols: 80,
            ring_cap: 1 << 16,
            window: 1 << 12,
            deadline: Duration::from_secs(10),
            linger_after_exit: Duration::from_secs(1),
            linger: None,
            instance: 1,
            created: 0,
            start_on_owner: Some(Duration::from_secs(60)),
            env: Vec::new(),
        };
        let (master, slave) = crate::pty::open(&cfg).expect("a PTY");
        let listener = UnixListener::bind(&cfg.socket).expect("bind");
        let state = State {
            log: crate::state::Log {
                events: std::collections::VecDeque::new(),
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
            ownerless_since: None,
            fg: 0,
            had_owner: false,
            token: b"0123456789abcdef".to_vec(),
            info: Vec::new(),
        };
        let mut ready =
            super::super::prepare(cfg, state, (0, Some(slave)), master, listener, Vec::new())
                .expect("a jar");
        Arc::get_mut(&mut ready.shared)
            .expect("a jar not yet shared")
            .uid = uid;
        ready.shared
    }

    /// Review finding F6 (R26): a connection is served only when its peer is
    /// the jar's user, as `serve` reads it from the jar (`Shared::uid`, set
    /// once as the jar is set up). A jar set up as another user's must close
    /// the test's own connection before a byte of it is read; one set up as
    /// the test's user welcomes the same connection. Without the check, or
    /// with `serve` asking anything but the jar's user, both are welcomed.
    #[test]
    fn a_connection_from_another_user_is_closed_unheard() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("after the epoch")
            .as_nanos();
        let me = rustix::process::geteuid().as_raw();
        let ask = |uid: u32, name: &str| {
            let dir = Dir(PathBuf::from(format!(
                "/tmp/jar-peer-{}-{nanos}-{name}",
                std::process::id()
            )));
            std::fs::create_dir(&dir.0).expect("a directory");
            let shared = a_jar(&dir, uid);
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
            let serving = std::thread::spawn(move || serve(&shared, Arc::new(jar), 0));
            let answer = proto::read_msg(&mut client);
            // A `serve` still reading ends once the test's side is gone.
            drop(client);
            serving.join().expect("served");
            answer
        };
        let own = ask(me, "own");
        assert!(
            matches!(own, Ok(Some(Msg::Welcome { .. }))),
            "a connection of the jar's user is welcomed: {own:?}"
        );
        let other = ask(me.wrapping_add(1), "other");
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
}
