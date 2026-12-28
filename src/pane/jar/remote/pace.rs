//! The waits of a remote tab's start between its tries at a jar whose host is
//! connected. A host that isn't is `remote::away`'s to try.

use std::time::Duration;

use super::ssh;
use crate::pane::jar::Watch;

/// The pauses between tries, each twice the last: they pace the tries and
/// decide nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Pace(Duration);

impl Pace {
    const FIRST: Duration = Duration::from_millis(100);
    pub(super) const MOST: Duration = Duration::from_secs(15);

    pub(super) const fn new() -> Self {
        Self(Self::FIRST)
    }

    /// Wait out this pause, or fail once the tab has closed.
    pub(super) fn wait(&mut self, watch: Option<&Watch>) -> anyhow::Result<()> {
        let pause = self.0;
        self.0 = pause.saturating_mul(2).min(Self::MOST);
        ssh::hosts().pause(pause, || watch.is_none_or(Watch::wanted));
        wanted(watch)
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
