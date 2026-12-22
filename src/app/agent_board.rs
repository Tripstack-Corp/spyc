//! The agent board (`Space b`, #2424): every agent in every open project, under
//! what it needs from you.

use std::time::Instant;

use super::App;
use super::run::RunCtx;

impl App {
    /// Bring a board in view up to date with its agents. There is none to open
    /// yet, so nothing changes.
    pub(super) const fn settle_agent_board(&self, _now: Instant, _ctx: &mut RunCtx) -> bool {
        false
    }
}
