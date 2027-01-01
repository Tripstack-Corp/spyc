//! What the reader read, taken by the loop: a part at a time, so that a program
//! that prints without end holds nothing else up.

use std::sync::atomic::Ordering;

use super::{DrainResult, PtyEvent, PtyHost};

impl PtyHost {
    /// [`Self::drain_part`], taking all there is.
    #[cfg(test)]
    pub fn drain<F: FnMut(&[u8])>(&mut self, on_bytes: F) -> DrainResult {
        self.drain_part(usize::MAX, on_bytes)
    }

    /// Drain pending events, dispatching byte chunks to `on_bytes` and
    /// updating `closed` / `exit_status` when the reader thread observes
    /// EOF. Once `most` bytes were taken the rest is left, with that end, and
    /// the wake is fired for it: the reader fires for what it reads, not for
    /// what is still there.
    pub fn drain_part<F: FnMut(&[u8])>(&mut self, most: usize, mut on_bytes: F) -> DrainResult {
        // Read before the channel, which has all the reader read by then. A
        // tab's parser may have taken the close, its host a task's since.
        let read_out = self.closed_atomic.load(Ordering::Acquire);
        let mut closes = false;
        let Some(rx) = self.event_rx.as_ref() else {
            return DrainResult {
                newly_closed: false,
            };
        };
        let mut taken = 0;
        while taken < most
            && let Ok(event) = rx.try_recv()
        {
            if self.debug_dump
                && let PtyEvent::Bytes(ref bytes) = event
            {
                super::super::append_pty_debug(bytes);
            }
            match event {
                // The bell of a pane this host was.
                PtyEvent::Bytes(bytes) if bytes.is_empty() => {}
                PtyEvent::Bytes(bytes) => {
                    if let Some(jar) = &self.snapshots {
                        jar.count_read(bytes.len());
                    }
                    taken += bytes.len();
                    on_bytes(&bytes);
                }
                PtyEvent::Closed => closes = true,
            }
        }
        let in_part = taken >= most;
        if in_part {
            self.fire_wake_now();
        }
        let newly_closed = !self.closed && (closes || read_out && !in_part);
        if closes || newly_closed {
            self.closed = true;
            // Non-blocking harvest — never call wait() here,
            // it blocks the render loop. mark_exited (a
            // helper on the consumer) can retry on
            // subsequent ticks.
            if let Ok(Some(status)) = self.child.try_wait() {
                self.exit_status = Some(status);
            }
        }
        DrainResult { newly_closed }
    }
}
