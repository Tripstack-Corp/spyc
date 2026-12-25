//! Opening a folder off the loop (#60).

use std::time::Instant;

use crate::Tui;
use crate::app::{App, ForegroundExec, RunCtx};

impl App {
    /// Give the list the keys typed while its folder opened.
    pub(in crate::app) fn settle_typed_ahead(
        &mut self,
        _ctx: &mut RunCtx,
        _terminal: &mut Tui,
        _fg: &ForegroundExec,
    ) {
    }

    /// Show that a folder is still opening. Whether the frame changed.
    pub(in crate::app) fn settle_folder_notice(
        &mut self,
        _now: Instant,
        _ctx: &mut RunCtx,
    ) -> bool {
        false
    }
}
