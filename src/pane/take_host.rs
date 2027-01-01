//! A pane given up for its host: its worker stopped, its `PtyHost` handed on
//! with every byte not yet read, as a tab becomes a background task.

use std::sync::Arc;

use super::{LeftScreen, Pane, PtyHost};

impl Pane {
    /// Stop the parser worker and return the underlying `PtyHost`
    /// with the byte-event receiver restored. Used by the
    /// pane → background-task demotion path: after this call, a
    /// `BackgroundTask` can take the host and drain raw bytes from
    /// the receiver as before.
    pub fn take_host(mut self) -> PtyHost {
        if let Some(rx) = self.worker.stop_and_reclaim_rx() {
            self.host.event_rx = Some(rx);
        }
        self.host
    }

    /// [`Self::take_host`], with its screen as the program left it, and the
    /// owner of the kitty flags on it.
    pub fn take_host_and_screen(mut self) -> (PtyHost, Option<LeftScreen>, Option<u32>) {
        // Stopped first, so that the screen has every byte it read, and that
        // the engine is this pane's alone.
        let rx = self.worker.stop_and_reclaim_rx();
        let taken = self.lock_parser().encode_snapshot();
        let screen = taken.map(LeftScreen::Taken).or_else(|| {
            let engine = Arc::into_inner(self.parser)?;
            let engine = engine.into_inner();
            let engine = engine.unwrap_or_else(std::sync::PoisonError::into_inner);
            Some(LeftScreen::Live(Box::new(engine)))
        });
        if let Some(rx) = rx {
            self.host.event_rx = Some(rx);
        }
        (self.host, screen, self.kitty_owner)
    }
}
