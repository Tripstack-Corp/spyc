//! The reader thread of a [`PtyHost`](super::PtyHost): what its program
//! writes, from the PTY's master side into the host's channel, and the wake
//! that brings the loop to drain it.

use std::io::Read;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Weak, mpsc};

use super::{PtyEvent, Wake};

/// Ends the wait of the reader's consumer, for one that waits with no timeout
/// to look at what else it was told. The reader alone holds the channel open:
/// once it has gone the channel ends, bells or not.
#[derive(Clone, Default)]
pub struct Bell(Weak<mpsc::SyncSender<PtyEvent>>);

impl Bell {
    pub(super) fn of(tx: &Arc<mpsc::SyncSender<PtyEvent>>) -> Self {
        Self(Arc::downgrade(tx))
    }

    /// Ring it. A full channel needs no bell: its consumer isn't waiting.
    pub fn ring(&self) {
        if let Some(tx) = self.0.upgrade() {
            let _ = tx.try_send(PtyEvent::Bytes(Vec::new()));
        }
    }
}

/// Reader thread: pump bytes from the pty master into the channel
/// until EOF or the channel is dropped. A channel dropped while `untaken`
/// is set is that of a host being ended, whose program may have to be read
/// before it can exit: the rest is read and thrown away.
pub(super) fn reader_loop(
    mut reader: Box<dyn Read + Send>,
    tx: &mpsc::SyncSender<PtyEvent>,
    closed: &AtomicBool,
    untaken: &AtomicBool,
    wake: &Arc<Mutex<Option<Wake>>>,
) {
    // Clone the installed Wake out of the slot (dropping the guard) so the
    // CAS + fire() never run while holding the per-host lock — clippy
    // nursery discipline + never hold a lock across the wake's msg_tx.send.
    let load_wake = || {
        wake.lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    };
    let mut buf = [0u8; 8192];
    loop {
        match reader.read(&mut buf) {
            // Ok(0) is EOF; Err is any I/O failure. Both mean the
            // child is gone.
            Ok(0) | Err(_) => {
                // Release (MVU Phase 3b, was Relaxed): publishes the close
                // so `Pane::drain_output`'s Acquire load of `closed_atomic`
                // observes it. The old 100 ms poll floor masked the missing
                // edge by re-polling; once PR2 deletes the floor the close
                // is observed ONLY when the worker's final wake drives a
                // `drain_output`, so the happens-before must be real.
                closed.store(true, Ordering::Release);
                let _ = tx.send(PtyEvent::Closed);
                // MVU Phase 3c: one final close-wake (AFTER the Release store
                // + the Closed send) so the woken main-loop drain observes
                // `newly_closed` within one wakeup. Fires through `None`
                // (no-op) on a deliberate teardown that cleared the slot.
                if let Some(w) = load_wake() {
                    (w.fire)();
                }
                return;
            }
            Ok(n) => {
                if tx.send(PtyEvent::Bytes(buf[..n].to_vec())).is_err() {
                    if untaken.load(Ordering::Acquire) {
                        continue;
                    }
                    return; // Parent dropped the host.
                }
                // MVU Phase 3c: wake on the 0→1 edge only (collapse a byte
                // storm to one channel message); the main loop clears
                // `pending` before its drain (clear-before-read).
                if let Some(w) = load_wake()
                    && w.pending
                        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Relaxed)
                        .is_ok()
                {
                    (w.fire)();
                }
            }
        }
    }
}
