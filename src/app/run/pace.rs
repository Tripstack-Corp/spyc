//! When a frame is drawn: at once, but for one that only shows a program's
//! output, which waits until [`PACE`] after the last.
//!
//! What spyc can't tell from output is the echo of what was just typed, so
//! output within [`ECHO`] of an input a program took is drawn at once too.
//! The wait is a deadline like any other ([`Deadline::PaneFrame`]), and the
//! frame stays owed until it is drawn: the last output before a quiet moment
//! always shows, and then nothing is armed.

use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

use super::RunCtx;
use crate::app::{Deadline, Message, Wake};

/// The least time between a frame and the next that only output asks for:
/// 125 a second, a fast screen's own rate.
const PACE: Duration = Duration::from_millis(8);

/// How long after an input a program's output may be the answer to it. An
/// answer later than this waits [`PACE`] at most, and only behind output that
/// was drawn just before it.
const ECHO: Duration = Duration::from_millis(250);

/// The `reason` of the frame that draws a pressed label as held once it has
/// been held long enough, or puts it back when its drag is dropped (#2871).
/// The activity overlay counts it with the others.
pub(in crate::app) const HELD_LABEL: u8 = 4;

/// The frame owed, if any, and what paces it.
///
/// `reason` codes: 0 = none, 1 = pane output, 2 = input/git, 3 = other
/// (refresh / config / repaint / activity), [`HELD_LABEL`]. Last writer wins;
/// the activity overlay counts frames by it.
#[derive(Default)]
pub(in crate::app) struct Draw {
    dirty: bool,
    pub(super) reason: u8,
    /// Something but a program's output asked for the frame.
    urgent: bool,
    /// The pass found the frame's time come.
    ready: bool,
    drawn: Option<Instant>,
    /// When a program was last given an input.
    typed: Option<Instant>,
}

impl Draw {
    /// The loop's first frame, owed from the start.
    pub(super) fn first() -> Self {
        let mut draw = Self::default();
        draw.mark(3);
        draw
    }

    /// Ask for a frame, for `reason`: for output alone, a paced one.
    pub(in crate::app) const fn mark(&mut self, reason: u8) {
        self.dirty = true;
        self.reason = reason;
        self.urgent |= reason != 1;
    }

    /// Ask for a frame WITHOUT touching `reason` — for the activity-only
    /// rollover redraw, which must not bump a real one (the render-stats
    /// block reads `reason` and skips counting activity-only frames).
    pub(super) const fn set_dirty(&mut self) {
        self.dirty = true;
        self.urgent = true;
    }

    pub(in crate::app) const fn is_dirty(&self) -> bool {
        self.dirty
    }

    /// Whether a frame is owed that isn't for output alone.
    pub(super) const fn is_urgent(&self) -> bool {
        self.dirty && self.urgent
    }

    /// A program was given an input at `now`: its answer isn't to wait.
    pub(super) const fn typed(&mut self, now: Instant) {
        self.typed = Some(now);
    }

    /// When the frame owed may be drawn, `now` at the soonest.
    fn due(&self, now: Instant) -> Instant {
        let answers = (self.typed).is_some_and(|at| now.saturating_duration_since(at) < ECHO);
        match self.drawn {
            Some(drawn) if !self.urgent && !answers => (drawn + PACE).max(now),
            _ => now,
        }
    }

    /// Whether to draw at `now`: the frame owed, if its time has come, which
    /// is then no longer owed.
    pub(super) const fn take(&mut self, now: Instant) -> bool {
        if !self.dirty || !(self.urgent || self.ready) {
            return false;
        }
        self.dirty = false;
        self.urgent = false;
        self.ready = false;
        self.drawn = Some(now);
        true
    }
}

impl RunCtx {
    /// How long the loop may wait for a message: not at all with a frame to
    /// draw, else until the soonest deadline, a held frame's among them.
    ///
    /// `ready` is settled here and not as the frame is drawn, so that a held
    /// frame whose time comes goes by the loop's top first, whose drain takes
    /// what the panes printed meanwhile.
    pub(super) fn wait(&mut self, now: Instant) -> Option<Duration> {
        self.scheduler.disarm(Deadline::PaneFrame);
        if self.draw.dirty {
            let due = self.draw.due(now);
            self.draw.ready = due <= now;
            if self.draw.ready {
                return Some(Duration::ZERO);
            }
            self.scheduler.arm(Deadline::PaneFrame, due);
        }
        self.scheduler.next().map(|when| {
            when.saturating_duration_since(now)
                .max(Duration::from_millis(1))
        })
    }

    /// Wait up to `wait` for a message, without end for `None`: at once with
    /// the input kept or that ended the last burst.
    ///
    /// With a frame held, a pane's wake is let by: the pass that draws the
    /// frame drains every pane first. Its edge stays set until then, so a
    /// program at full speed wakes the loop once a frame and not once a chunk.
    pub(in crate::app) fn receive(
        &mut self,
        rx: &Receiver<Message>,
        wait: Option<Duration>,
    ) -> Result<Message, RecvTimeoutError> {
        if let Some(ev) = (self.kept_input.pop_front()).or_else(|| self.next_input.take()) {
            return Ok(Message::Input(ev));
        }
        let Some(wait) = wait else {
            // A dead reader can't strand the loop: it sends `ReaderExited` on
            // death, and the loop-top `reader_done` check is the exit.
            return rx.recv().map_err(Into::into);
        };
        if !self.draw.dirty || self.draw.ready {
            return rx.recv_timeout(wait);
        }
        let until = Instant::now() + wait;
        loop {
            let left = until.saturating_duration_since(Instant::now());
            match rx.recv_timeout(left) {
                Ok(Message::Wake(Wake::Pane { .. })) => {}
                other => return other,
            }
        }
    }
}

#[cfg(test)]
mod tests;
