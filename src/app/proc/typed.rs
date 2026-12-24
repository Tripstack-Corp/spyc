//! What was typed at a terminal as spyc set it up, read with its answers
//! (#2617).

use std::sync::atomic::Ordering;

use crossterm::event::Event;

use crate::app::Message;

impl crate::app::App {
    /// What was typed at a terminal as it was set up, to the loop: before what
    /// the input reader, parked meanwhile, reads next.
    pub(super) fn take_typed(&self, typed: Vec<Event>) {
        let Some(tx) = &self.runtime.pane_wake_tx else {
            return;
        };
        for ev in typed {
            // Counted before it's sent, as the reader does.
            self.runtime.inputs_read.fetch_add(1, Ordering::Release);
            let _ = tx.send(Message::Input(ev));
        }
    }
}
