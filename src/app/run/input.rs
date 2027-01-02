//! One input taken off the channel: handled, its effects run, and the frame
//! marked if spyc may have changed something it draws.

use std::time::Instant;

use crossterm::event::MouseEventKind;

use super::{App, DispatchFlow, Effect, Event, Result, RunCtx};
use crate::app::route::{InputKind, InputSink, route_input};
use crate::app::{Mode, PaneInput};

impl App {
    /// Handle `ev`, taken in at `now`, a key's release aside, and give its
    /// effects to `run` (`run_effects`, the sole executor).
    pub(super) fn take_input(
        &mut self,
        ev: Event,
        now: Instant,
        ctx: &mut RunCtx,
        run: &mut dyn FnMut(&mut Self, Vec<Effect>),
    ) -> Result<DispatchFlow> {
        match ev {
            Event::Key(key) => {
                // Opens the typing burst the context write waits out.
                ctx.last_input_at = Some(now);
                // Any key may change what the context file says. Its write is
                // debounced, and skipped when nothing did.
                self.view.project_mut().context_dirty = true;
                if self.arrow_is_throttled(&key, now) {
                    return Ok(DispatchFlow::Continue);
                }
                self.act_on(ev, now, ctx, run)?;
                // An executor's flash lands after the handler, so it is moved here
                // too: the pager covers the status bar (#166).
                if std::mem::take(&mut self.view.input_went_to_pager) {
                    self.relocate_flash_into_pager();
                }
            }
            // A mouse event comes only while `[mouse] capture` is on.
            // A click and the wheel move the cursor, which the context file names:
            // written once they rest, as after keys.
            Event::Paste(_) | Event::Mouse(_) => {
                ctx.last_input_at = Some(now);
                self.view.project_mut().context_dirty = true;
                self.act_on(ev, now, ctx, run)?;
            }
            Event::Resize(cols, rows) => {
                ctx.draw.mark(2);
                self.follow_window(Some((cols, rows)));
            }
            Event::FocusGained | Event::FocusLost => {}
        }
        Ok(DispatchFlow::Proceed)
    }

    /// Every input marks the frame but one a program took, whose echo marks the
    /// frame that shows it, and one that asked for a folder, which most often
    /// lands at once: a slow one is drawn by `settle_folder_notice`.
    fn act_on(
        &mut self,
        ev: Event,
        now: Instant,
        ctx: &mut RunCtx,
        run: &mut dyn FnMut(&mut Self, Vec<Effect>),
    ) -> Result<()> {
        let passes = self.may_pass_through(&ev) && !self.input_may_redraw();
        let focus = self.state.active_project().focus;
        let asked = self.state.folders.asked;
        let effects = self.handle_input(ev)?;
        let sent = passes && only_typed(&effects);
        ctx.typed_on = only_sent_on(&effects);
        if (effects.iter()).any(|effect| matches!(effect, Effect::SendToPane { .. })) {
            ctx.draw.typed(now);
        }
        run(self, effects);
        if self.state.folders.asked != asked && self.folder_may_be_quick() {
            return Ok(());
        }
        if !sent
            || self.input_may_redraw()
            || self.holds_typed()
            || self.state.active_project().focus != focus
        {
            ctx.draw.mark(2);
        }
        Ok(())
    }

    /// Whether the key `ev` may be taken in the pass of one typed before it: a
    /// program takes it, and it is no `Esc` or `^c`.
    pub(super) fn follows_a_key(&self, ev: &Event) -> bool {
        let Event::Key(key) = ev else {
            return false;
        };
        self.may_pass_through(ev) && !PaneInput::Key(*key).ends_a_burst()
    }

    /// Whether `ev` is of the kinds a program takes, where it would take it.
    /// A press isn't: it may move the focus or begin a selection.
    fn may_pass_through(&self, ev: &Event) -> bool {
        let route = self.route_snapshot();
        match ev {
            Event::Key(key) => matches!(
                route_input(route, InputKind::Key(*key)),
                InputSink::BottomPane | InputSink::OverlayPty
            ),
            Event::Mouse(mouse) => {
                route.modal.is_none() && !matches!(mouse.kind, MouseEventKind::Down(_))
            }
            _ => false,
        }
    }

    /// Whether the tab in view holds what was typed, which its label says: no
    /// echo of it draws a frame.
    fn holds_typed(&self) -> bool {
        let tabs = self.runtime.project().pane_tabs.as_ref();
        tabs.is_some_and(|tabs| tabs.active().holds_input())
    }

    /// Whether spyc shows something that the next input may take down or
    /// change: a flash, a selection, a half-typed chord, a prompt, or the
    /// activity overlay, which counts input; or the lines the active tab holds,
    /// whose count grows with what is typed behind them.
    fn input_may_redraw(&self) -> bool {
        self.state.flash.is_some()
            || self.view.list_selection.is_some()
            || self.view.pane_selection.is_some()
            || self.view.chrome_selection.is_some()
            || self.view.chord_hint.is_some()
            || self.view.show_activity
            || self.active_lines_held().is_some()
            || self.state.resolver.is_pending()
            || matches!(self.state.mode, Mode::Prompting(_))
    }
}

/// Whether `effects` only type at a program, and nothing that ends a burst.
pub(super) fn only_sent_on(effects: &[Effect]) -> bool {
    !effects.is_empty()
        && effects.iter().all(|effect| {
            matches!(
                effect,
                Effect::SendToPane {
                    input: input @ (PaneInput::Key(_) | PaneInput::KeyRelease(_)),
                    ..
                } if !input.ends_a_burst()
            )
        })
}

/// Whether `effects` only type at a program, and no key that answers an agent
/// is among them: that one changes its tab's dot as well.
fn only_typed(effects: &[Effect]) -> bool {
    !effects.is_empty()
        && effects.iter().all(|effect| {
            matches!(
                effect,
                Effect::SendToPane {
                    input: input @ (PaneInput::Key(_) | PaneInput::Bytes(_)),
                    ..
                } if !input.settles_prompt()
            )
        })
}

#[cfg(test)]
mod tests;
