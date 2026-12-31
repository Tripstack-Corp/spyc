//! The program's input: what the owner types and the replies it sends,
//! written to the PTY by a thread of its own.
//!
//! A program that stops reading its terminal fills the PTY's buffer, and a
//! write to it waits. Here only this thread waits, on the PTY and the
//! park's bell, so it can still park for an upgrade, and the owner's
//! connection goes on being heard: its pings, its signals, its going. When an
//! owner goes, the program is handed what it takes at once of what that owner
//! sent, in order: every line the owner sent before its end is acted on. What
//! the program isn't taking goes with the owner, as a terminal's unsent keys go
//! when the terminal closes, the chunk this thread holds included. A bracketed
//! paste whose start the program was given and whose end went with its owner,
//! or was never sent, is closed: the jar writes what is missing of its end
//! before any later input (#1843), or the next owner's keys would go into it.
//! The jar follows the pastes it writes ([`Paste`]), so it types an end for no
//! other; an upgrade carries nothing of it, and a paste an owner had begun
//! before one is left open.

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
    /// The bracketed paste the program is in, as what it was given says.
    paste: Paste,
    /// Counts the times the inbox was emptied unwritten, so a write that
    /// raced it doesn't take bytes queued since.
    dropped: u64,
}

impl Inbox {
    /// The program was given the first `n` bytes.
    fn given(&mut self, n: usize) {
        for byte in self.bytes.drain(..n) {
            self.paste.given(byte);
        }
    }
}

/// A bracketed paste's start and end.
const PASTE_START: &[u8] = b"\x1b[200~";
const PASTE_END: &[u8] = b"\x1b[201~";

/// Whether the program is inside a bracketed paste, followed a byte at a time
/// through what it is given.
#[derive(Default)]
struct Paste {
    open: bool,
    /// How much of the marker looked for next (the end in a paste, else the
    /// start) the last bytes given spell.
    spelt: usize,
}

impl Paste {
    fn given(&mut self, byte: u8) {
        let marker = if self.open { PASTE_END } else { PASTE_START };
        // Only a marker's first byte is an escape, so a byte that doesn't go
        // on with one can only begin another.
        self.spelt = if byte == marker[self.spelt] {
            self.spelt + 1
        } else {
            usize::from(byte == marker[0])
        };
        if self.spelt == marker.len() {
            self.open = !self.open;
            self.spelt = 0;
        }
    }

    /// What closes the paste the program is in, less what it has of it;
    /// nothing outside one.
    fn owed(&self) -> &'static [u8] {
        if self.open {
            &PASTE_END[self.spelt..]
        } else {
            &[]
        }
    }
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

    /// Owner `id` typed to the program, so the user goes on with it: what
    /// asked it to end before is over (`Shared::asked`).
    pub(crate) fn typed(&self, id: u64) {
        let st = self.lock();
        if st.owner == Some(id) && st.exit.is_none() {
            *self.asked.lock().unwrap_or_else(PoisonError::into_inner) = None;
        }
    }

    /// Connection `id` has gone: write what the program takes at once of
    /// what it sent, then forget the rest. A chunk the input's writer holds
    /// is written here or dropped, never by that writer. The caller holds
    /// the state's lock (`_held`) from the lease's going, so no other owner's
    /// input is queued behind these bytes first (#2458). The end of a paste
    /// this leaves the program in stays queued, no connection's now, until
    /// the program has it (#1843).
    pub(crate) fn drop_input(&self, _held: &MutexGuard<'_, State>, id: u64) {
        let mut inbox = self.inbox.lock().unwrap_or_else(PoisonError::into_inner);
        if inbox.from != id {
            return;
        }
        self.write_what_is_taken(&mut inbox);
        inbox.bytes.clear();
        inbox.dropped += 1;
        inbox.from = 0;
        let owed = inbox.paste.owed();
        inbox.bytes.extend(owed);
        self.write_what_is_taken(&mut inbox);
        drop(inbox);
        self.wake_inbox();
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
                    inbox.given(n);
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
        match pty.write(&chunk) {
            Ok(n) => {
                let n = n.min(inbox.bytes.len());
                inbox.given(n);
            }
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted
                ) => {}
            // The program's side has closed: nothing will read it now.
            Err(_) => inbox.bytes.clear(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn after(given: &[u8]) -> Paste {
        let mut paste = Paste::default();
        for byte in given {
            paste.given(*byte);
        }
        paste
    }

    /// #1843: wherever a paste is cut, what is owed closes it exactly: the
    /// end's missing bytes when the cut falls inside it, all of it when the
    /// cut falls before, and nothing until the start is whole or once the end
    /// is.
    #[test]
    fn a_paste_cut_anywhere_is_owed_what_its_end_lacks() {
        let text: &[u8] = b"a\x1b[20\x1b[200~\x1b\x1b[A";
        let whole = [PASTE_START, text, PASTE_END].concat();
        for cut in 0..=whole.len() {
            let closed = [&whole[..cut], after(&whole[..cut]).owed()].concat();
            let want = if cut < PASTE_START.len() {
                whole[..cut].to_vec()
            } else if cut <= whole.len() - PASTE_END.len() {
                // Text that spells the marker's beginning is part of the end
                // the program reads.
                let spelt = (1..PASTE_END.len())
                    .rev()
                    .find(|n| whole[..cut].ends_with(&PASTE_END[..*n]))
                    .unwrap_or(0);
                [&whole[..cut], &PASTE_END[spelt..]].concat()
            } else {
                whole.clone()
            };
            assert_eq!(closed, want, "cut at {cut}");
            assert!(after(&closed).owed().is_empty(), "cut at {cut}: not closed");
        }
    }

    /// An end with no start before it, and a second paste begun after a
    /// whole one.
    #[test]
    fn only_an_open_paste_is_owed_an_end() {
        assert_eq!(after(PASTE_END).owed(), b"");
        let twice = [PASTE_START, b"a", PASTE_END, b"keys", PASTE_START, b"b"].concat();
        assert_eq!(after(&twice).owed(), PASTE_END);
    }
}
