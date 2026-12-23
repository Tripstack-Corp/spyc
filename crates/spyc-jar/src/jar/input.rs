//! The program's input: what the owner types and the replies it sends,
//! written to the PTY by a thread of its own.
//!
//! A program that stops reading its terminal fills the PTY's buffer, and a
//! write to it waits. Here only this thread waits, on the PTY and the
//! park's bell, so it can still park for an upgrade, and the owner's
//! connection goes on being heard: its pings, its signals, its going (review
//! finding 4). When an owner goes, the program is handed what it takes at
//! once of what that owner sent, in order: every line the owner sent before
//! its end is acted on. What the program isn't taking goes with the owner, as
//! a terminal's unsent keys go when the terminal closes, the chunk this
//! thread holds included.

use std::collections::VecDeque;
use std::fs::File;
use std::io::Write;
use std::sync::{MutexGuard, PoisonError};

use super::{Shared, Who, Woke, wait_for};
// The most the inbox holds when more input arrives: past it the program
// isn't reading, and the owner hears so.
use crate::limits::INBOX_CAP;
use crate::state::State;

/// Bytes on their way to the PTY, and the connection that sent them.
#[derive(Default)]
pub struct Inbox {
    bytes: VecDeque<u8>,
    from: u64,
    /// Counts the times the inbox was emptied unwritten, so a write that
    /// raced it doesn't take bytes queued since.
    dropped: u64,
}

/// The most written to the PTY at once.
const CHUNK: usize = 4096;

impl Shared {
    /// Queue `bytes` from owner `id` for the program, while `id` holds the
    /// lease: looked at under the state's lock, which is held while the bytes
    /// are queued, so an owner let go meanwhile by another thread queues
    /// nothing, and one let go after has what the program isn't taking
    /// dropped with it (`conn::release`). The state's lock, then the
    /// inbox's, as `release` takes them; nothing takes them the other way.
    pub(crate) fn queue_input(&self, id: u64, bytes: &[u8]) -> Queued {
        // An owner's input, not yet in the inbox.
        crate::pause::at("input-queues");
        let st = self.lock();
        if st.owner != Some(id) {
            return Queued::NotOwner;
        }
        let mut inbox = self.inbox.lock().unwrap_or_else(PoisonError::into_inner);
        if inbox.bytes.len() > INBOX_CAP {
            return Queued::Full;
        }
        inbox.from = id;
        inbox.bytes.extend(bytes);
        drop(inbox);
        drop(st);
        self.wake_inbox();
        Queued::Yes
    }

    /// Connection `id` has gone: write what the program takes at once of
    /// what it sent, then forget the rest. A chunk the input's writer holds
    /// is written here or dropped, never by that writer. The caller holds
    /// the state's lock (`_held`) from the lease's going, so no other owner's
    /// input is queued behind these bytes first (#2458).
    pub(crate) fn drop_input(&self, _held: &MutexGuard<'_, State>, id: u64) {
        let mut inbox = self.inbox.lock().unwrap_or_else(PoisonError::into_inner);
        if inbox.from == id && !inbox.bytes.is_empty() {
            self.write_what_is_taken(&mut inbox);
            inbox.bytes.clear();
            inbox.dropped += 1;
        }
    }

    /// With every thread parked for an upgrade, write what the program
    /// takes at once of the inbox, and say whether any is still on its way:
    /// an upgrade can't carry it. Input that reached the jar as it parked,
    /// after the input's writer had, is the program's to read, not a reason
    /// to refuse an upgrade while the program reads.
    pub(crate) fn input_left_after_writing(&self) -> bool {
        let mut inbox = self.inbox.lock().unwrap_or_else(PoisonError::into_inner);
        self.write_what_is_taken(&mut inbox);
        !inbox.bytes.is_empty()
    }

    /// Write to the PTY what the program takes at once of `inbox`, held
    /// under its lock.
    fn write_what_is_taken(&self, inbox: &mut Inbox) {
        while !inbox.bytes.is_empty() {
            let chunk: Vec<u8> = inbox.bytes.iter().take(CHUNK).copied().collect();
            // The PTY doesn't block: full, it takes nothing.
            match rustix::io::write(&self.master, &chunk) {
                Ok(n) if n > 0 => {
                    let n = n.min(inbox.bytes.len());
                    inbox.bytes.drain(..n);
                }
                Err(rustix::io::Errno::INTR) => {}
                _ => break,
            }
        }
    }
}

/// What became of input an owner sent ([`Shared::queue_input`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Queued {
    Yes,
    /// The program has left more than [`INBOX_CAP`] unread.
    Full,
    /// Its connection no longer holds the lease.
    NotOwner,
}

/// Write the inbox to the PTY as the program makes room, parking for an
/// upgrade between writes.
pub(super) fn feed_pty(shared: &Shared, mut pty: File) {
    loop {
        if shared.upgrading() {
            shared.park(Who::Input);
            continue;
        }
        let (chunk, dropped): (Vec<u8>, u64) = {
            let inbox = shared.inbox.lock().unwrap_or_else(PoisonError::into_inner);
            if inbox.bytes.is_empty() {
                // Looked at under the lock the upgrade's wake takes, so a
                // park begun since the loop's look isn't missed.
                if !shared.upgrading() {
                    drop(
                        shared
                            .inbox_cv
                            .wait(inbox)
                            .unwrap_or_else(PoisonError::into_inner),
                    );
                }
                continue;
            }
            (
                inbox.bytes.iter().take(CHUNK).copied().collect(),
                inbox.dropped,
            )
        };
        crate::threads::panic_if_asked("jar-input");
        // Holding a chunk, not yet written.
        crate::pause::at("input-chunk");
        // Until the program has room for it, or a park.
        if wait_for(
            &pty,
            rustix::event::PollFlags::OUT,
            &[&shared.park_bell],
            None,
        ) != Woke::Ready
        {
            continue;
        }
        // The chunk is written under the inbox's lock, and only while its
        // owner is the inbox's: one that went while this thread waited took
        // its input with it, the chunk too (the PTY's write doesn't block).
        let mut inbox = shared.inbox.lock().unwrap_or_else(PoisonError::into_inner);
        if inbox.dropped != dropped {
            continue;
        }
        let taken = match pty.write(&chunk) {
            Ok(n) => n,
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted
                ) =>
            {
                continue;
            }
            // The program's side has closed: nothing will read it now.
            Err(_) => usize::MAX,
        };
        let taken = taken.min(inbox.bytes.len());
        inbox.bytes.drain(..taken);
    }
}
