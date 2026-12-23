//! A connection after its `hello`: its reader, which acts on what the client
//! sends as its role allows, and its writer, which streams it the log from
//! its cursor.

use std::io::Write;
use std::sync::atomic::Ordering;
use std::sync::{Arc, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use super::accept::queue_for_program;
use super::describe::describe;
use super::input::Queued;
use super::life::{Sent, deliver_for};
use super::{By, Conn, Shared, TICK, Who, Woke, wait_for};
use crate::proto::{self, Msg, Role, Snapshot, reason};
use crate::state::{Event, OWNER_LEFT, OwnerLeft, State};

/// The program asked to be detached: end the owner's connection once
/// everything the program printed before asking has gone out on it, so its
/// last words (its terminal restored) reach the client. No clock decides it:
/// the PTY pump says when all of that is in the log (`life::answer_drain`),
/// which waits on an owner a window behind as the pump does, and an owner
/// silent past the jar's deadline is closed by its reader regardless. An owner
/// that leaves or is replaced meanwhile is left alone.
// SPYC-TRAP(detach-after-last-words): the owner is closed on the pump's
// answer and its cursor, never on a clock.
pub(super) fn detach_owner(shared: &Arc<Shared>) -> std::io::Result<()> {
    let shared = Arc::clone(shared);
    crate::threads::start("jar-detach", move || {
        let ask = {
            let mut drain = shared.drain();
            drain.asked += 1;
            drain.asked
        };
        // The pump answers between reads, or once its full window empties.
        shared.pump_bell.ring();
        shared.wake();
        let mut st = shared.lock();
        let Some(owner) = st.owner else {
            return;
        };
        let head = loop {
            if st.owner != Some(owner) {
                return;
            }
            let drain = *shared.drain();
            if drain.answered >= ask {
                break drain.head;
            }
            if shared.pty_done.load(Ordering::SeqCst) {
                break st.log.head;
            }
            st = shared.cv.wait(st).unwrap_or_else(PoisonError::into_inner);
        };
        drop(st);
        let Some(conn) = shared.conns().get(&owner).cloned() else {
            return;
        };
        // An owner that hasn't asked for a replay is sent nothing to wait for.
        let behind = || {
            conn.cursor
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .is_some_and(|(_, from)| from < head)
        };
        while behind() && !conn.closed.load(Ordering::SeqCst) {
            if shared.lock().owner != Some(owner) {
                return;
            }
            // Its writer has stopped, so nothing more goes out: an owner that
            // only takes nothing more is detached now (#2090). One that has
            // closed is its reader's to end, at the end of what it sent
            // (SPYC-TRAP `owner-read-to-its-end`), which ends this wait.
            if conn.writer_done.load(Ordering::SeqCst) {
                if !hung_up(&conn.sock) {
                    break;
                }
                crate::pause::at("detach-waits-on-reader");
            }
            thread::sleep(TICK);
        }
        owner_leaves(&shared, owner, OwnerLeft::Detached);
        release(&shared, owner);
        conn.close_once_read(&shared);
    })
    .map(drop)
}

/// Whether the peer of `sock` has closed it, looked at once: its reader is
/// near the end of what the peer sent. A look that failed says so too, and the
/// caller looks again.
fn hung_up(sock: &std::os::unix::net::UnixStream) -> bool {
    use rustix::event::{PollFd, PollFlags, Timespec, poll};
    // Asked to read too: macOS looks for a hangup only then.
    let mut fds = [PollFd::new(sock, PollFlags::IN)];
    let now = Timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    poll(&mut fds, Some(&now)).is_err() || fds[0].revents().contains(PollFlags::HUP)
}

/// Say why owner `id` leaves (`OWNER_LEFT`), before its connection closes,
/// so a client that sees it close finds the reason when it asks. An owner
/// already gone or replaced is left alone.
fn owner_leaves(shared: &Shared, id: u64, why: OwnerLeft) {
    let mut st = shared.lock();
    if st.owner == Some(id) {
        set_info(&mut st, OWNER_LEFT, why.word());
    }
}

/// Set the pair `key` among the owner's, replacing any it had.
pub(super) fn set_info(st: &mut State, key: &str, value: &str) {
    st.info.retain(|(k, _)| k != key);
    st.info.push((key.to_string(), value.to_string()));
}

/// A connection after its `hello`: a writer thread streaming the log, and
/// this thread reading what the client sends. A lookup has no writer.
pub(super) fn run_conn(shared: &Arc<Shared>, id: u64, conn: &Arc<Conn>) {
    let owner = conn.role == Role::Owner;
    let lookup = conn.role == Role::Lookup;
    let writer = if lookup {
        None
    } else {
        let started = {
            let shared = Arc::clone(shared);
            let conn = Arc::clone(conn);
            crate::threads::start("jar-writer", move || {
                stream_log(&shared, id, &conn);
                conn.writer_done.store(true, Ordering::SeqCst);
                shared.wake_parked();
            })
        };
        // A connection the jar has no writer for (review finding B1) ends
        // here, and an owner's lease with it, as if it had closed.
        let Ok(writer) = started else {
            release(shared, id);
            conn.close();
            return;
        };
        Some(writer)
    };
    let send = |msg: &Msg| conn.send(shared, msg);
    let mut last_heard = Instant::now();
    loop {
        if shared.upgrading() {
            shared.park(Who::ConnRead(id));
            last_heard = Instant::now();
            continue;
        }
        // Until the client sends, a park, or the owner's lease runs out. A
        // lookup's 5 s are the acceptor's to keep (`close_lookups_due`), and
        // a reader has none.
        let until = owner.then(|| last_heard + shared.cfg.deadline);
        match wait_for(
            &*conn.sock,
            rustix::event::PollFlags::IN,
            &[&shared.park_bell],
            until,
        ) {
            Woke::Ready => {}
            Woke::Bell => continue,
            Woke::Deadline => {
                if owner {
                    owner_leaves(shared, id, OwnerLeft::Silent);
                }
                break;
            }
        }
        // Silence between frames is timed by `last_heard`; a frame that
        // has begun arrives whole by its deadline (`frame_reads`).
        let mut frame = frame_reads(shared, conn);
        let read = proto::read_msg(&mut frame);
        // A detach waiting to shut a connection it let go looks again at what
        // is unread (`Conn::close_once_read`).
        if owner && conn.released.load(Ordering::SeqCst) {
            shared.wake();
        }
        // Any whole frame is word from the owner, one of a kind the jar
        // doesn't know included (#1789), and keeps its lease. A lookup's
        // deadline is for its one question, which no frame moves. A read
        // that ends the loop below never counts.
        if owner {
            last_heard = Instant::now();
        }
        let msg = match read {
            Ok(Some(m)) => m,
            Ok(None) => continue,
            Err(proto::ReadError::UnknownCritical(kind)) => {
                send(&Msg::Unsupported { kind });
                continue;
            }
            // A frame begun and left unfinished past the lease's deadline.
            Err(proto::ReadError::Io(e)) if owner && e.kind() == std::io::ErrorKind::TimedOut => {
                owner_leaves(shared, id, OwnerLeft::Silent);
                break;
            }
            Err(_) => break,
        };
        // R4: a job started without printing shows at the owner's next word,
        // a ping at most its interval away, rather than on a timer (#1425).
        if owner {
            super::life::read_foreground(shared, &mut shared.lock());
        }
        let permitted = match conn.role {
            Role::Lookup => matches!(msg, Msg::Describe | Msg::Ping { .. }),
            Role::Program => matches!(msg, Msg::Describe | Msg::Ping { .. } | Msg::Detach),
            Role::Owner | Role::Reader => !matches!(msg, Msg::Detach),
        };
        if !permitted {
            send(&Msg::Refused {
                reason: reason::ROLE_NOT_PERMITTED,
                why: format!("a {:?} connection can't send that", conn.role),
            });
            continue;
        }
        // A test stops here: a lookup's question read, its answer not yet
        // written.
        if lookup {
            crate::pause::at("lookup-asked");
        }
        if matches!(act(shared, id, conn, msg), Next::End) {
            break;
        }
    }
    // An owner's reader has stopped reading: every frame it read is acted on.
    if owner {
        crate::pause::at("owner-read-ended");
    }
    // SPYC-TRAP(jar-owner-gone-before-its-end): an owner's lease goes before its
    // client can see its connection end; a successor or a lookup that comes
    // on the end must find no owner (#1474).
    release(shared, id);
    conn.close();
    // The client has seen its connection end.
    crate::pause::at("owner-closed");
    shared.wake();
    if let Some(writer) = writer {
        let _ = writer.join();
    }
}

/// Reads of a frame `conn` has begun, given up at its deadline. For the
/// owner it is its lease's: one paused mid-frame is waited for as long as a
/// silent one (R21), and holds off an upgrade meanwhile, which is busy. For
/// anyone else it is a frame's own; a lookup's question, however it
/// trickles, ends sooner, when the acceptor closes the lookup at its 5 s.
fn frame_reads<'a>(shared: &Shared, conn: &'a Conn) -> By<'a> {
    if conn.role == Role::Owner {
        By::until(&conn.sock, Instant::now() + shared.cfg.deadline)
    } else {
        By::frame(&conn.sock)
    }
}

/// What the reader does after a message.
enum Next {
    Read,
    End,
}

/// Act on one message a connection sent, as its role allows.
fn act(shared: &Arc<Shared>, id: u64, conn: &Arc<Conn>, msg: Msg) -> Next {
    let send = |msg: &Msg| conn.send(shared, msg);
    // An owner's connection whose lease has gone (another thread let it go
    // just before ending it) acts on nothing, but for an ack of the exit it
    // was sent.
    if matches!(msg, Msg::AckExit) && conn.role == Role::Owner {
        // Read, its connection's lease not yet looked at.
        crate::pause::at("exit-ack-heard");
        // About to decide on the ack by the lease.
        crate::pause::at("ack-decides");
        // One look under the state's lock (#1602): the owner acks, and so
        // does the connection the exit was sent to once its lease has gone;
        // never once another owner has taken the lease. One sent before
        // there is an exit acknowledges nothing (#2090): the exit is still
        // sent when it comes. An owner needn't have been sent it: one that
        // read it in a description may ack it.
        let mut st = shared.lock();
        let taken = st.owner == Some(id) || (st.owner.is_none() && st.exit_sent_to == Some(id));
        if taken && st.exit.is_some() {
            st.exit_acked = true;
        }
        drop(st);
        // The ack decided on, nothing yet woken by it: a taken ack ends the
        // jar once its reaper wakes.
        crate::pause::at("ack-decided");
        if taken {
            shared.wake();
        } else {
            send(&not_the_owner());
        }
        return Next::Read;
    }
    let owner = conn.role == Role::Owner && shared.lock().owner == Some(id);
    let lookup = conn.role == Role::Lookup;
    let program = conn.role == Role::Program;
    match msg {
        Msg::Replay { from: asked } => {
            let st = shared.lock();
            let gap_to = (asked < st.log.base).then_some(st.log.base);
            let from = asked.max(st.log.base).min(st.log.head);
            let seq = st.log.seq_for(from);
            drop(st);
            if let Some(to) = gap_to {
                send(&Msg::Gap { from: asked, to });
            }
            let mut cursor = conn.cursor.lock().unwrap_or_else(PoisonError::into_inner);
            *cursor = Some((seq, from));
            conn.replays.fetch_add(1, Ordering::SeqCst);
            drop(cursor);
            // The writer looks at its cursor under the state's lock (review
            // finding B9).
            shared.wake();
        }
        Msg::Ping { n } => {
            send(&Msg::Pong { n });
            if lookup {
                return Next::End;
            }
        }
        Msg::Detach => {
            if let Err(e) = detach_owner(shared) {
                send(&Msg::Refused {
                    reason: reason::UNSPECIFIED,
                    why: format!("the owner wasn't detached: no thread for it: {e}"),
                });
            }
        }
        // Every snapshot held, then `Snapshot(None)` to end the list.
        Msg::FetchSnapshot => {
            let snaps = shared.lock().snapshots.clone();
            for s in snaps {
                send(&Msg::Snapshot(Some(s)));
            }
            send(&Msg::Snapshot(None));
        }
        Msg::Upgrade { binary } => crate::upgrade::begin(shared, conn, binary),
        Msg::Describe => {
            send(&Msg::Description {
                fields: describe(shared),
            });
            if lookup {
                return Next::End;
            }
        }
        _ if !owner || program => {
            send(&Msg::Refused {
                reason: reason::ROLE_NOT_PERMITTED,
                why: "a reader can only watch".into(),
            });
        }
        other => act_as_owner(shared, id, conn, other),
    }
    Next::Read
}

/// The refusal for a message an owner sent once its lease had gone.
fn not_the_owner() -> Msg {
    Msg::Refused {
        reason: reason::ROLE_NOT_PERMITTED,
        why: "this connection no longer holds the jar".into(),
    }
}

/// The jar's state while connection `id` holds the lease, for a message only
/// the owner may send: looked at under the lock the message then acts under,
/// so one whose lease went after it was taken changes nothing the next owner
/// has (#2085). `None` once the lease has gone, the refusal sent.
fn held_by<'a>(shared: &'a Shared, id: u64, conn: &Conn) -> Option<MutexGuard<'a, State>> {
    let st = shared.lock();
    if st.owner == Some(id) {
        return Some(st);
    }
    drop(st);
    conn.send(shared, &not_the_owner());
    None
}

/// The messages only the owner may send: they reach the program, or the
/// records the jar keeps for its owners.
fn act_as_owner(shared: &Shared, id: u64, conn: &Conn, msg: Msg) {
    // Taken for the owner's, about to act.
    crate::pause::at("owner-acts");
    let send = |msg: &Msg| conn.send(shared, msg);
    match msg {
        Msg::Input { bytes } | Msg::Reply { bytes } => match shared.queue_input(id, &bytes) {
            Queued::Yes => {}
            Queued::Full => send(&Msg::Refused {
                reason: reason::INVALID,
                why: "the program isn't reading its input".into(),
            }),
            Queued::NotOwner => send(&not_the_owner()),
        },
        Msg::Resize {
            rows,
            cols,
            px_w,
            px_h,
        } => {
            let size = rustix::termios::Winsize {
                ws_row: rows,
                ws_col: cols,
                ws_xpixel: px_w,
                ws_ypixel: px_h,
            };
            // Under the state's lock, and only while this connection holds
            // the lease, as input and signals go.
            let Some(mut st) = held_by(shared, id, conn) else {
                return;
            };
            if rustix::termios::tcsetwinsize(&shared.master, size).is_ok() {
                st.rows = rows;
                st.cols = cols;
                let at = st.log.head;
                st.log.push(Event::Resized(at, rows, cols));
                drop(st);
                shared.wake();
            }
        }
        Msg::SetInfo { key, value } => {
            // A pair its owner sent read, and not yet kept: nor is any after it.
            crate::pause::at_once_ready("owner-pair-read");
            let Some(mut st) = held_by(shared, id, conn) else {
                return;
            };
            // S5 (#1723): a pair past what a jar keeps is refused.
            match crate::state::pair_fits(&st.info, &key, &value) {
                Ok(()) => set_info(&mut st, &key, &value),
                Err(why) => {
                    drop(st);
                    send(&Msg::Refused {
                        reason: reason::INVALID,
                        why: why.into(),
                    });
                }
            }
        }
        Msg::Ack { offset } => {
            let Some(mut st) = held_by(shared, id, conn) else {
                return;
            };
            st.acked = st.acked.max(offset.min(st.log.head));
            drop(st);
            shared.wake();
        }
        Msg::Signal { signal } => match deliver_for(shared, id, signal) {
            Sent::Yes => {}
            Sent::NoneLeft => send(&Msg::Refused {
                reason: reason::PROGRAM_EXITED,
                why: "the program has ended".into(),
            }),
            Sent::NotOwner => send(&not_the_owner()),
        },
        Msg::StoreSnapshot(snap) => store_snapshot(shared, id, conn, snap),
        other => {
            send(&Msg::Refused {
                reason: reason::INVALID,
                why: format!("not a client message: {other:?}"),
            });
        }
    }
}

/// Keep the owner's snapshot in place of the one of its format, or refuse it.
fn store_snapshot(shared: &Shared, id: u64, conn: &Conn, snap: Snapshot) {
    let refuse = |why: &str| {
        conn.send(
            shared,
            &Msg::Refused {
                reason: reason::INVALID,
                why: why.into(),
            },
        );
    };
    // Handed back, a snapshot takes one byte more than it was stored in: one
    // that would come back over the limit is refused now, rather than end
    // the connection that fetches it.
    if proto::encode(&Msg::Snapshot(Some(snap.clone()))).len() - 4 > proto::MAX_FRAME {
        refuse("a snapshot too big to hand back");
        return;
    }
    let Some(mut st) = held_by(shared, id, conn) else {
        return;
    };
    // S5 (#1723): snapshots past what a jar keeps are refused.
    let fits = if snap.offset > st.log.head {
        Err("a snapshot past what the program printed")
    } else {
        crate::state::snapshot_fits(&st.snapshots, &snap)
    };
    if let Err(why) = fits {
        drop(st);
        refuse(why);
        return;
    }
    st.snapshots.retain(|s| s.format != snap.format);
    st.snapshots.push(snap);
    // Keep the bytes after the oldest snapshot: either may be used.
    let keep = st.snapshots.iter().map(|s| s.offset).min().unwrap_or(0);
    let keep = keep.min(st.log.head);
    st.log.trim(keep);
}

/// A connection ended: it leaves the registry, and if it owned the jar, the
/// jar has no owner now.
///
/// The connection leaves the registry under the state's lock, in one step
/// with the owner's going (issue #1398): a `describe`, which reads both
/// under that lock, sees the owner with its pid or no owner, never one
/// connected with none. What it sent and the program isn't taking goes in the
/// same step (#2458): once the lock is let go another owner may have the
/// lease, and its input joins what is still queued.
pub(super) fn release(shared: &Shared, id: u64) {
    if shared.lock().owner == Some(id) {
        // Its owner's connection has closed, and the jar hasn't yet said so.
        crate::pause::at_once_ready("owner-leaving");
    }
    let mut st = shared.lock();
    let gone = shared.conns().remove(&id);
    if let Some(conn) = gone {
        conn.released.store(true, Ordering::SeqCst);
    }
    let was_owner = st.owner == Some(id);
    if was_owner {
        st.owner = None;
        st.ownerless_since = Some(Instant::now());
        // The owner's own: its MCP socket (R30a) and which spyc it is (#2182).
        st.info
            .retain(|(k, _)| k != "owner_mcp" && k != "owner_spyc");
        // Unless it was told why as it went, it closed its connection.
        if !st.info.iter().any(|(k, _)| k == OWNER_LEFT) {
            set_info(&mut st, OWNER_LEFT, OwnerLeft::Closed.word());
        }
        queue_for_program(shared, &Msg::Detached);
        shared.drop_input(&st, id);
    }
    shared.wake_held(&st);
    drop(st);
    if was_owner {
        crate::pause::at("owner-released");
    }
    shared.wake_parked();
}

/// How long a lookup has from its welcome to ask its one question and take
/// every answer: each write to it gets only what is left (`Conn::send`).
pub(super) const LOOKUP_DEADLINE: Duration = Duration::from_secs(5);

/// [`LOOKUP_DEADLINE`], or what a debug build is told to stretch it to.
pub(super) fn lookup_deadline() -> Duration {
    crate::limits::stretched(crate::limits::Stretch::Lookup, LOOKUP_DEADLINE)
}

/// Stream the log to one connection from its cursor, after whatever waits in
/// its outbox, then the exit once everything before it has gone out.
///
/// The cursor moves only after its bytes have gone, so a parked writer's
/// cursor is exactly what was sent. A replay asked for meanwhile has set it
/// anew, and stands, earlier or later (#2090).
fn stream_log(shared: &Shared, id: u64, conn: &Conn) {
    // Short, so a stalled write sees its connection close.
    let _ = conn.sock.set_write_timeout(Some(TICK));
    loop {
        let Some(Batch {
            queued,
            log,
            replays,
        }) = next_batch(shared, id, conn)
        else {
            return;
        };
        let mut bytes = queued;
        if let Some((frames, _)) = &log {
            if frames.iter().any(|f| matches!(f, Msg::Exited { .. })) {
                // Taken and recorded as sent (`next_batch`), not yet written.
                crate::pause::at("exit-taken");
            }
            for f in frames {
                bytes.extend(proto::encode(f));
            }
        }
        let wrote = send_all(shared, conn, &bytes);
        if wrote == Wrote::All
            && let Some((frames, next)) = log
        {
            if frames.iter().any(|f| matches!(f, Msg::Exited { .. })) {
                // Written, recorded as sent before it was (`next_batch`).
                crate::pause::at("exit-written");
            }
            let mut c = conn.cursor.lock().unwrap_or_else(PoisonError::into_inner);
            if conn.replays.load(Ordering::SeqCst) == replays {
                *c = Some(next);
            }
        }
        match wrote {
            Wrote::All => {}
            // SPYC-TRAP(owner-read-to-its-end): a client that takes nothing
            // more stops its writer, and only that: every whole frame it sent
            // before its end is still its own, for its reader to act on, which
            // ends the connection, and an owner's lease, at the end of them.
            Wrote::Gone => {
                // The writer has stopped.
                crate::pause::at("writer-stops");
                return;
            }
            Wrote::Stalled => {
                release(shared, id);
                conn.close();
                return;
            }
        }
    }
}

/// What became of a write.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Wrote {
    /// Every byte went.
    All,
    /// The client takes nothing more: it has closed or shut its reading side,
    /// or the connection was ended here.
    Gone,
    /// A client other than the owner took nothing for the jar's deadline.
    Stalled,
}

/// Write `bytes` whole, or say why not. A client other than the owner that
/// takes nothing for the jar's deadline has stalled. The owner is only ever
/// waited for: its lease ends at the end of what it sent or when it falls
/// silent past the deadline (R21), which its reader enforces, never because
/// it is slow to read, and the window bounds what waits for it meanwhile.
fn send_all(shared: &Shared, conn: &Conn, bytes: &[u8]) -> Wrote {
    let mut sent = 0;
    let mut progress = Instant::now();
    while sent < bytes.len() {
        if conn.closed.load(Ordering::SeqCst) {
            return Wrote::Gone;
        }
        match (&*conn.sock).write(&bytes[sent..]) {
            Ok(0) => return Wrote::Gone,
            Ok(n) => {
                sent += n;
                progress = Instant::now();
            }
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock
                        | std::io::ErrorKind::TimedOut
                        | std::io::ErrorKind::Interrupted
                ) =>
            {
                if conn.role != Role::Owner && progress.elapsed() >= shared.cfg.deadline {
                    return Wrote::Stalled;
                }
            }
            Err(_) => return Wrote::Gone,
        }
    }
    Wrote::All
}

/// A connection's next write.
struct Batch {
    /// What waited in its outbox.
    queued: Vec<u8>,
    /// Then the log from its cursor, and where the cursor stands after it.
    log: Option<(Vec<Msg>, (u64, u64))>,
    /// `Conn::replays` as the cursor was read.
    replays: u64,
}

/// The connection's next write. Waits until there is something, parking for
/// an upgrade; `None` once the connection has closed.
fn next_batch(shared: &Shared, id: u64, conn: &Conn) -> Option<Batch> {
    let mut st = shared.lock();
    loop {
        if conn.closed.load(Ordering::SeqCst) {
            return None;
        }
        if shared.upgrading() {
            drop(st);
            shared.park(Who::ConnWrite(id));
            st = shared.lock();
            continue;
        }
        if super::writers_held() {
            st = shared.cv.wait(st).unwrap_or_else(PoisonError::into_inner);
            continue;
        }
        let queued = conn.take_outbox();
        let (pos, replays) = {
            let cursor = conn.cursor.lock().unwrap_or_else(PoisonError::into_inner);
            (*cursor, conn.replays.load(Ordering::SeqCst))
        };
        let mut log = None;
        if let Some((seq, from)) = pos {
            // A reader that fell behind the ring is told what it missed (R12a),
            // as a replay from before the ring is, and goes on from the oldest
            // byte still held.
            let missed = (from < st.log.base).then_some(Msg::Gap {
                from,
                to: st.log.base,
            });
            let (seq, from) = if missed.is_some() {
                (st.log.seq_for(st.log.base), st.log.base)
            } else {
                (seq, from)
            };
            let pending = seq < st.log.next_seq;
            // An owner's connection whose lease has gone is sent no exit: it
            // couldn't acknowledge it (#1939). The next owner is.
            let exit_due = !conn.exit_sent.load(Ordering::SeqCst)
                && st.exit.is_some()
                && st.pty_eof
                && !pending
                && !(conn.role == Role::Owner && conn.released.load(Ordering::SeqCst));
            let fg_due = st.fg != conn.fg_sent.load(Ordering::SeqCst);
            if pending || exit_due || fg_due || missed.is_some() {
                let (mut frames, next) =
                    collect(&st, seq, from, exit_due.then(|| st.exit).flatten());
                if fg_due {
                    frames.insert(0, Msg::Foreground { pgid: st.fg });
                    conn.fg_sent.store(st.fg, Ordering::SeqCst);
                }
                frames.splice(0..0, missed);
                if exit_due {
                    // Recorded before a byte of it is written, under the lock
                    // its reader decides an ack under, so the owner it goes to
                    // has its ack taken whatever a detach does after (#1939).
                    conn.exit_sent.store(true, Ordering::SeqCst);
                    if conn.role == Role::Owner && st.owner == Some(id) {
                        st.exit_sent_to = Some(id);
                    }
                }
                log = Some((frames, next));
            }
        }
        if !queued.is_empty() || log.is_some() {
            return Some(Batch {
                queued,
                log,
                replays,
            });
        }
        st = shared.cv.wait(st).unwrap_or_else(PoisonError::into_inner);
    }
}

/// The frames from `seq` (at byte offset `from`) to the end of the log, and
/// where the cursor stands after them.
fn collect(st: &State, seq: u64, from: u64, exit: Option<(i32, bool)>) -> (Vec<Msg>, (u64, u64)) {
    let mut frames = Vec::new();
    let mut at = from;
    for (s, e) in &st.log.events {
        if *s < seq {
            continue;
        }
        match e {
            Event::Out(o, b) => {
                let end = o + b.len() as u64;
                if end <= at {
                    continue;
                }
                let skip = usize::try_from(at.saturating_sub(*o)).unwrap_or(0);
                // Adjacent output goes out as one frame: a PTY hands over
                // small chunks, and a frame each costs the reader syscalls.
                if let Some(Msg::Output { offset, bytes }) = frames.last_mut()
                    && *offset + bytes.len() as u64 == at.max(*o)
                    && bytes.len() < 1 << 20
                {
                    bytes.extend_from_slice(&b[skip..]);
                } else {
                    frames.push(Msg::Output {
                        offset: at.max(*o),
                        bytes: b[skip..].to_vec(),
                    });
                }
                at = end;
            }
            Event::Resized(o, rows, cols) => {
                frames.push(Msg::Resized {
                    offset: *o,
                    rows: *rows,
                    cols: *cols,
                });
                at = at.max(e.offset());
            }
        }
    }
    if let Some((code, signaled)) = exit {
        frames.push(Msg::Exited { code, signaled });
    }
    (frames, (st.log.next_seq, at))
}
