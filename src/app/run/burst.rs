//! Input that queued up faster than it was taken, handled in one pass and so
//! with one frame: the ticks of a wheel, the steps of a drag, the sizes of a
//! window on its way to its last, the keys of a paste no terminal marked.
//!
//! Each is handled, in order, and none is merged into another: a wheel's ticks
//! add up, a drag past an edge scrolls at each step, and a program that takes
//! the mouse is sent them all. Input of another kind ends the burst and is
//! the next pass's, so a click falls behind one frame at most.
//!
//! A key follows another only where both are typed at a program (#2652). One
//! spyc may take, a chord's or a prompt's, has a pass of its own, and so has
//! `Esc` or `^c`, whose guard and whose interrupt go by what the tab last
//! said. What goes at once to the program is then its writer's to put together
//! (`pty_host::input_writer`).

use std::mem::{Discriminant, discriminant};
use std::sync::mpsc::{Receiver, RecvTimeoutError};

use anyhow::Result;
use crossterm::event::{Event, MouseEventKind};

use super::{App, DispatchFlow, RunCtx};
use crate::app::Message;
use crate::app::sources::coalesce_pending;

/// The most taken in one pass, for a frame to show that they are.
const MOST: usize = 256;

/// What a wait for a message ended with.
type Received = std::result::Result<Message, RecvTimeoutError>;

/// The kind of input whose like is taken in the same pass: a drag with one
/// button isn't one with another. `None` for input that ends a burst.
const fn kind(ev: &Event) -> Option<(Discriminant<Event>, Option<MouseEventKind>)> {
    let mouse = match ev {
        Event::Resize(..) | Event::Key(_) => None,
        Event::Mouse(m) => match m.kind {
            MouseEventKind::Drag(_) => Some(m.kind),
            // Up and down are one wheel's.
            MouseEventKind::ScrollUp | MouseEventKind::ScrollDown => Some(MouseEventKind::ScrollUp),
            _ => return None,
        },
        _ => return None,
    };
    Some((discriminant(ev), mouse))
}

impl RunCtx {
    /// Give `first` to `take`, then each input queued behind it that is of
    /// its kind, told that it follows another.
    ///
    /// With a frame owed before `first` for more than output, `first` goes
    /// alone: what the others apply to may be placed by that frame, as a
    /// history just opened is put at its end by its first.
    pub(super) fn take_burst(
        &mut self,
        first: Received,
        rx: &Receiver<Message>,
        mut take: impl FnMut(&mut Self, Received, bool) -> Result<DispatchFlow>,
    ) -> Result<DispatchFlow> {
        let of = match &first {
            Ok(Message::Input(ev)) => kind(ev),
            _ => None,
        };
        let keys = matches!(first, Ok(Message::Input(Event::Key(_))));
        let owed = self.draw.is_urgent();
        self.typed_on = false;
        let mut flow = take(self, first, false)?;
        if of.is_none() || owed || !self.kept_input.is_empty() || self.next_input.is_some() {
            return Ok(flow);
        }
        let mut taken = 1;
        while taken < MOST
            && matches!(flow, DispatchFlow::Proceed)
            && (!keys || std::mem::take(&mut self.typed_on))
        {
            let next = coalesce_pending(
                rx,
                &mut self.fs_pending,
                &mut self.git_pending,
                &mut self.mcp_pending,
            );
            match next {
                Some(ev) if kind(&ev) == of => {
                    flow = take(self, Ok(Message::Input(ev)), true)?;
                    taken += 1;
                }
                other => {
                    self.next_input = other;
                    break;
                }
            }
        }
        Ok(flow)
    }
}

/// What handles one message: the loop's `dispatch_effective`.
pub(in crate::app) type Take<'a> =
    &'a mut dyn FnMut(&mut App, &mut RunCtx, Received) -> Result<DispatchFlow>;

impl App {
    /// Give `take` what one pass of the loop handles: `first`, then what goes
    /// with it ([`RunCtx::take_burst`]).
    pub(in crate::app) fn take_pass(
        &mut self,
        ctx: &mut RunCtx,
        first: Received,
        rx: &Receiver<Message>,
        take: Take<'_>,
    ) -> Result<DispatchFlow> {
        ctx.take_burst(first, rx, |ctx, message, follows| {
            if follows {
                self.snapshot_pane_routing();
                // `typed_on` is off, so it is the burst's end.
                if let Ok(Message::Input(ev @ Event::Key(_))) = &message
                    && !self.follows_a_key(ev)
                {
                    ctx.next_input = Some(ev.clone());
                    return Ok(DispatchFlow::Proceed);
                }
            }
            take(self, ctx, message)
        })
    }
}

#[cfg(test)]
mod tests;
