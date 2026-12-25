//! One input taken off the channel: handled, its effects run, the frame marked.

use std::time::Instant;

use super::{App, DispatchFlow, Effect, Event, KeyEventKind, Result, RunCtx};

impl App {
    /// Handle `ev`, taken in at `now`, a key's release aside, and give its effects to `run`
    /// (`run_effects`, the sole executor).
    pub(super) fn take_input(
        &mut self,
        ev: Event,
        now: Instant,
        ctx: &mut RunCtx,
        run: &mut dyn FnMut(&mut Self, Vec<Effect>),
    ) -> Result<DispatchFlow> {
        ctx.draw.mark(2);
        match ev {
            Event::Key(key) if key.kind != KeyEventKind::Release => {
                // Opens the typing burst the context write waits out.
                ctx.last_input_at = Some(now);
                // Any key may change what the context file says. Its write is
                // debounced, and skipped when nothing did.
                self.view.project_mut().context_dirty = true;
                if self.arrow_is_throttled(&key, now) {
                    return Ok(DispatchFlow::Continue);
                }
                let effects = self.handle_input(ev)?;
                run(self, effects);
                // An executor's flash lands after the handler, so it is moved
                // here too: the pager covers the status bar (#166).
                if std::mem::take(&mut self.view.input_went_to_pager) {
                    self.relocate_flash_into_pager();
                }
            }
            Event::Resize(cols, rows) => self.follow_window(Some((cols, rows))),
            // A mouse event comes only while `[mouse] capture` is on.
            Event::Paste(_) | Event::Mouse(_) => {
                let effects = self.handle_input(ev)?;
                run(self, effects);
            }
            _ => {}
        }
        Ok(DispatchFlow::Proceed)
    }
}

#[cfg(test)]
mod tests;
