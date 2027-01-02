//! A project's or a tab's label drawn as held while it is pressed (#2871).
//!
//! A press holds the label at once, as [`super::project_drag`] and
//! [`super::tab_drag`] say, but it is drawn as held only once it has been held
//! for [`super::HELD_LABEL_DELAY`], or as soon as the drag starts: a click is
//! over sooner, and shows nothing. Whether it is drawn lives on the drag
//! itself, so it goes whenever the drag goes, whatever ends it.
//!
//! One deadline ([`Deadline::HeldLabel`]) wakes the loop for the delay and for
//! [`super::HELD_DRAG_LIMIT`], after which a drag that heard no mouse event is
//! dropped, as a pane drag is: a release lost to a focus change never
//! arrives. It is armed only while a label is held.

use std::time::Instant;

use super::{Held, Lapse, MouseDragTarget};
use crate::app::scheduler::Deadline;
use crate::project_id::ProjectId;

impl super::super::App {
    /// The held label's [`Held`], whichever bar it is on.
    fn held_label(&mut self) -> Option<&mut Held> {
        match self.view.mouse_selection {
            Some(MouseDragTarget::Project) => self.view.project_drag.as_mut().map(|d| &mut d.held),
            Some(MouseDragTarget::Tab) => self.view.tab_drag.as_mut().map(|d| &mut d.held),
            _ => None,
        }
    }

    /// At `now`: whether the held label changed how it is drawn, by coming to
    /// be drawn as held or by its drag being dropped, and else when to look
    /// again.
    pub(in crate::app) fn lapse_held_label(&mut self, now: Instant) -> (bool, Option<Instant>) {
        let Some(held) = self.held_label() else {
            return (false, None);
        };
        match held.lapse(now) {
            Lapse::Wait(due) => (false, Some(due)),
            Lapse::Shown(due) => (true, Some(due)),
            Lapse::Dropped => {
                self.abandon_drag();
                (true, None)
            }
        }
    }

    /// [`Self::lapse_held_label`] on the loop's clock, arming its wake and
    /// asking for the frame it changes, by a reason of its own.
    pub(in crate::app) fn settle_held_label(
        &mut self,
        now: Instant,
        ctx: &mut crate::app::run::RunCtx,
    ) {
        let (changed, due) = self.lapse_held_label(now);
        match due {
            Some(due) => ctx.scheduler.arm(Deadline::HeldLabel, due),
            None => ctx.scheduler.disarm(Deadline::HeldLabel),
        }
        if changed {
            ctx.draw.mark(crate::app::run::HELD_LABEL);
        }
    }

    /// The project whose label is drawn as held, if any.
    pub(in crate::app) fn held_project(&self) -> Option<ProjectId> {
        let drag = self.view.project_drag.as_ref()?;
        let live = self.view.mouse_selection == Some(MouseDragTarget::Project);
        (live && drag.held.shown()).then_some(drag.id)
    }

    /// The id of the tab whose label is drawn as held, if any.
    pub(in crate::app) fn held_tab(&self) -> Option<&str> {
        let drag = self.view.tab_drag.as_ref()?;
        let live = self.view.mouse_selection == Some(MouseDragTarget::Tab);
        (live && drag.held.shown()).then_some(drag.id.as_str())
    }
}
