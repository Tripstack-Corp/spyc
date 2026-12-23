//! What a connection's writer sends ahead of the log: replies, notices and
//! refusals.
//!
//! Only a connection's writer writes to its socket, so no other thread waits
//! on a client that has stopped reading, and no frame is ever written into
//! the middle of another. A lookup has no writer: its one thread asks one
//! thing and writes the answer itself, with no time of its own, since the
//! acceptor closes the lookup at its deadline whatever a write is doing. An
//! upgrade's flush writes too, its writers parked.

use std::collections::VecDeque;
use std::sync::PoisonError;
use std::sync::atomic::Ordering;
use std::time::Instant;

use super::{Conn, Shared};
use crate::proto::{self, Msg, Role};

/// Encoded frames waiting for a connection's writer.
#[derive(Default)]
pub struct Outbox {
    frames: VecDeque<Vec<u8>>,
    bytes: usize,
}

/// The most a connection's outbox holds when a frame is added: past it the
/// jar stops writing to the client, which has left this much unread. Room
/// for the largest answer to one question, every snapshot a jar keeps, and a
/// frame's worth beside it (#1838).
const OUTBOX_CAP: usize = crate::state::MAX_SNAPSHOT_BYTES + proto::MAX_FRAME;

impl Conn {
    /// Send `msg` on this connection. A client that has let its outbox fill
    /// is written no more (`Conn::close`), and a lookup that won't take its
    /// answer is closed.
    pub(crate) fn send(&self, shared: &Shared, msg: &Msg) {
        // SPYC-TRAP(jar-one-writer): only the writer writes a connection's
        // socket; a thread that writes it under a lock wedges the jar.
        if self.role == Role::Lookup {
            // No write timeout: one that won't take its answers is closed at
            // its deadline by the acceptor, which ends the write (#1789).
            if proto::write_msg(&mut &*self.sock, msg).is_err() {
                self.close();
            }
            return;
        }
        if self.queue(msg) {
            // The writer looks at its outbox under the state's lock, then
            // waits on the jar's condition: `wake` takes that lock, so the
            // wake can't fall between the two.
            shared.wake();
        }
    }

    /// A lookup's deadline (`Conn::answer_by`); `None` for any other role.
    pub(crate) fn answer_by(&self) -> Option<Instant> {
        *self
            .answer_by
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Start a lookup's deadline over at `at`, as the end of an upgrade's
    /// park does (#1788). Any other role has none to start.
    pub(crate) fn answer_from(&self, at: Instant) {
        let mut by = self
            .answer_by
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if by.is_some() {
            *by = Some(at + super::conn::lookup_deadline());
        }
    }

    /// Add `msg` to this connection's outbox without waking its writer, for
    /// a caller that holds the state's lock and wakes the writers
    /// (`Shared::wake_held`). Never a lookup's, which has no
    /// writer. False when nothing was queued: the outbox was full and the
    /// connection is closed, or its writer has stopped.
    pub(crate) fn queue(&self, msg: &Msg) -> bool {
        debug_assert_ne!(self.role, Role::Lookup, "a lookup has no outbox");
        // A client its writer found gone takes nothing more: what would go
        // to it is dropped, and its connection is left for its reader to end
        // at the end of what the client sent, never closed ahead of that.
        if self.writer_done.load(Ordering::SeqCst) {
            return false;
        }
        let frame = proto::encode(msg);
        let mut out = self.outbox.lock().unwrap_or_else(PoisonError::into_inner);
        if out.bytes > OUTBOX_CAP {
            drop(out);
            self.close();
            return false;
        }
        out.bytes += frame.len();
        out.frames.push_back(frame);
        true
    }

    /// Put back, ahead of everything, what a flush couldn't write: the rest
    /// of a frame already begun, then the frames after it. The writer sends
    /// it first, so the frames run on unbroken.
    pub(crate) fn put_back(&self, bytes: Vec<u8>) {
        let mut out = self.outbox.lock().unwrap_or_else(PoisonError::into_inner);
        out.bytes += bytes.len();
        out.frames.push_front(bytes);
    }

    /// Everything waiting in the outbox, in order, as one write.
    pub(crate) fn take_outbox(&self) -> Vec<u8> {
        let mut out = self.outbox.lock().unwrap_or_else(PoisonError::into_inner);
        out.bytes = 0;
        out.frames.drain(..).flatten().collect()
    }

    /// End the jar's writing to the connection: its writer stops, any write
    /// blocked on it returns, what waits in its outbox is dropped, and the
    /// client sees the end of what the jar sends. A connection holding the
    /// lease is read on: only its reader ends it, at the end of what the
    /// owner sent (R21). Any other is shut both ways, so its reader ends too.
    /// An owner let go that writes on is told by its read, not its write: on
    /// macOS a write to a connection shut both ways succeeds, its bytes
    /// dropped, until the jar's threads have let the descriptor go (#2205).
    pub(crate) fn close(&self) {
        self.stop_writing();
        // SPYC-TRAP(owner-read-to-its-end): the jar never shuts the reading
        // half of an owner's connection; on macOS that discards what the
        // owner sent and the jar hasn't read.
        let how = if self.role == Role::Owner && !self.released.load(Ordering::SeqCst) {
            std::net::Shutdown::Write
        } else {
            std::net::Shutdown::Both
        };
        let _ = self.sock.shutdown(how);
    }

    /// [`Conn::close`] for an owner's connection a detach has let go
    /// (`conn::release`): shut both ways, but only once its reader has read
    /// what the owner sent before, so an ack of the exit waiting there is
    /// still taken (#2082). With nothing unread it is shut both ways at once.
    /// Otherwise its writing half goes first, so the owner sees the end, and
    /// the reading half once the reader has read what waits, or at the jar's
    /// deadline, which bounds an owner that goes on sending.
    pub(crate) fn close_once_read(&self, shared: &Shared) {
        // SPYC-TRAP(owner-read-to-its-end): on macOS a shutdown of the
        // reading half discards what the jar hasn't read.
        if unread(&self.sock) {
            self.stop_writing();
            let _ = self.sock.shutdown(std::net::Shutdown::Write);
            let until = Instant::now() + shared.cfg.deadline;
            // Looked at under the state's lock, which the reader takes to
            // wake this wait after each frame it reads from a connection let
            // go, so no read falls between the look and the wait.
            let mut st = shared.lock();
            while unread(&self.sock) {
                let left = until.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    break;
                }
                st = shared
                    .cv
                    .wait_timeout(st, left)
                    .unwrap_or_else(PoisonError::into_inner)
                    .0;
            }
            drop(st);
        }
        self.close();
    }

    /// The writer stops and what waits in the outbox is dropped.
    fn stop_writing(&self) {
        self.closed.store(true, Ordering::SeqCst);
        let mut out = self.outbox.lock().unwrap_or_else(PoisonError::into_inner);
        out.frames.clear();
        out.bytes = 0;
    }
}

/// Whether bytes the peer sent wait unread in `sock`.
fn unread(sock: &std::os::unix::net::UnixStream) -> bool {
    rustix::io::ioctl_fionread(sock).is_ok_and(|n| n > 0)
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::os::unix::net::UnixStream;

    use crate::proto::{self, Msg};

    /// The jar's reader reads every whole frame a client sent before it
    /// closed with the jar's bytes unread on its side. Linux ends such a read
    /// with a reset after the frames rather than an end of file; either ends
    /// what the client sent, after its frames.
    #[test]
    fn a_client_that_closes_with_bytes_unread_is_read_to_its_last_frame() {
        let (mut jar, mut client) = UnixStream::pair().expect("a pair");
        proto::write_msg(&mut client, &Msg::Ping { n: 7 }).expect("a frame");
        jar.write_all(b"unread")
            .expect("bytes the client leaves unread");
        drop(client);
        let first = proto::read_msg(&mut jar);
        assert!(
            matches!(first, Ok(Some(Msg::Ping { n: 7 }))),
            "the client's frame, read: {first:?}"
        );
        let end = proto::read_msg(&mut jar);
        assert!(
            matches!(
                &end,
                Err(proto::ReadError::Io(e)) if matches!(
                    e.kind(),
                    std::io::ErrorKind::UnexpectedEof | std::io::ErrorKind::ConnectionReset
                )
            ),
            "what the client sent ends after its frame: {end:?}"
        );
    }

    /// A probe of the platform, for `Conn::close`: whether a socket shut
    /// both ways (`shutdown(Both)`) still reads what its peer sent before.
    /// Linux keeps it; a BSD's shutdown of the reading side flushes it, which
    /// would drop frames a client sent ahead of a close.
    #[test]
    #[ignore = "a probe of the platform: run it with --ignored --nocapture"]
    fn a_socket_shut_both_ways_still_reads_what_came_before() {
        let (mut jar, mut client) = UnixStream::pair().expect("a pair");
        client.write_all(b"sent first").expect("write");
        jar.shutdown(std::net::Shutdown::Both).expect("shutdown");
        let mut got = Vec::new();
        let read = jar.read_to_end(&mut got);
        println!(
            "after shutdown(Both): {read:?}, {:?}",
            String::from_utf8_lossy(&got)
        );
        assert_eq!(
            got, b"sent first",
            "shutdown(Both) dropped unread bytes: {read:?}"
        );
    }
}
