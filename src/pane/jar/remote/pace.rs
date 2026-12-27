//! The waits of a remote tab's start between its tries at a host.

use std::time::{Duration, Instant};

use crate::pane::jar::Watch;
use crate::pane::jar::take;

/// The pauses between tries at a host, each twice the last: they pace the
/// tries and decide nothing.
pub(super) struct Pace(Duration);

impl Pace {
    const FIRST: Duration = Duration::from_millis(100);
    const MOST: Duration = Duration::from_secs(15);

    pub(super) const fn new() -> Self {
        Self(Self::FIRST)
    }

    /// Wait out this pause, or fail once the tab has closed.
    pub(super) fn wait(&mut self, watch: Option<&Watch>) -> anyhow::Result<()> {
        self.wait_while(watch, || true)
    }

    /// [`Self::wait`], over at once when `lives` no longer holds.
    pub(super) fn wait_while(
        &mut self,
        watch: Option<&Watch>,
        lives: impl Fn() -> bool,
    ) -> anyhow::Result<()> {
        let until = Instant::now() + self.0;
        self.0 = self.0.saturating_mul(2).min(Self::MOST);
        loop {
            wanted(watch)?;
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() || !lives() {
                return Ok(());
            }
            std::thread::sleep(left.min(take::LET_GO_POLL));
        }
    }
}

/// Fail once the tab has closed.
pub(super) fn wanted(watch: Option<&Watch>) -> anyhow::Result<()> {
    anyhow::ensure!(
        watch.is_none_or(Watch::wanted),
        "its tab closed before its host had answered"
    );
    Ok(())
}
