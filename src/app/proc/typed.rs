//! What was typed before the input reader parks: dropped before a foreground
//! child takes the terminal, and passed on as a terminal that attached is set
//! up, since it was typed at spyc (#2617). What the reader had sent the loop
//! by then waits behind the key that started the child: the loop drops that
//! as it comes to it (`ViewState::typed_before_program`).

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use crossterm::event::{self, Event};

use crate::app::Message;
use crate::terminal::{reply_strings::ReplyStrings, stranded};

/// The input reader, parked now, is to pass on what it has read. A process has
/// one input reader, on its one terminal.
static KEPT: AtomicBool = AtomicBool::new(false);

/// While this lives, a reader that parks passes on what it has read.
pub(super) struct Kept(());

impl Kept {
    pub(super) fn new() -> Self {
        KEPT.store(true, Ordering::Release);
        Self(())
    }
}

impl Drop for Kept {
    fn drop(&mut self) {
        KEPT.store(false, Ordering::Release);
    }
}

impl super::Reader {
    /// Drain crossterm's buffered events to empty, what is held with them, so
    /// none is stranded across what takes the terminal: to the loop while a
    /// [`Kept`] lives, else dropped, with what crossterm left unread in the
    /// terminal ([`stranded`]), which an attach's probe reads instead.
    pub(super) fn drain_to_park(&self, strings: &mut ReplyStrings) {
        let kept = KEPT.load(Ordering::Acquire);
        let come = || matches!(event::poll(Duration::ZERO), Ok(true));
        let mut more = come();
        while more {
            let Ok(ev) = event::read() else { break };
            more = come();
            if kept {
                for ev in strings.sift(ev, more) {
                    self.forward(ev);
                }
            }
        }
        // Held with no clock to let it go, it is part of a reply the last
        // terminal owes, and no key.
        if kept && strings.hold_for().is_some() {
            for ev in strings.quiet() {
                self.forward(ev);
            }
        }
        strings.forget_held();
        if !kept {
            stranded::drop_unread();
        }
    }
}

impl crate::app::App {
    /// What was typed at a terminal as it was set up, to the loop: after what
    /// the input reader read before it parked, and before what it reads next.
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
