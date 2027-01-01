//! The waits of a remote tab's start between its tries at a jar whose host is
//! connected. A host that isn't is `remote::away`'s to try.

use std::time::{Duration, Instant};

use spyc_jar::limits::OWNER_DEADLINE;

use super::ssh;
use crate::pane::jar::Watch;

/// The pauses between tries, each twice the last: they pace the tries and
/// decide nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Pace {
    pause: Duration,
    /// When the jar first said that a connection from before still holds it.
    held: Option<Instant>,
}

impl Pace {
    const FIRST: Duration = Duration::from_millis(100);
    pub(super) const MOST: Duration = Duration::from_secs(15);
    /// The longest pause at a jar that is held, for as long as its own deadline
    /// says that it soon isn't ([`HELD_FOR`]).
    const HELD: Duration = Duration::from_millis(500);

    pub(super) const fn new() -> Self {
        Self {
            pause: Self::FIRST,
            held: None,
        }
    }

    /// Once the jar is taken: a connection that holds it later is another.
    pub(super) const fn past_the_hold(self) -> Self {
        Self { held: None, ..self }
    }

    /// The pause now, the next being twice it, `most` at most.
    fn takes(&mut self, most: Duration) -> Duration {
        let pause = self.pause.min(most);
        self.pause = pause.saturating_mul(2).min(most);
        pause
    }

    /// The pause at a jar that has been held for `held`.
    fn takes_held(&mut self, held: Duration) -> Duration {
        self.takes(if held < HELD_FOR {
            Self::HELD
        } else {
            Self::MOST
        })
    }

    /// Wait out this pause, or fail once the tab has closed.
    pub(super) fn wait(&mut self, watch: Option<&Watch>) -> anyhow::Result<()> {
        let pause = self.takes(Self::MOST);
        waits(pause, watch)
    }

    /// [`Self::wait`], at a jar that a connection of this spyc's from before still
    /// holds.
    pub(super) fn wait_held(&mut self, watch: Option<&Watch>) -> anyhow::Result<()> {
        let since = *self.held.get_or_insert_with(Instant::now);
        let pause = self.takes_held(since.elapsed());
        waits(pause, watch)
    }
}

/// How long a held jar is asked at short pauses: past the time in which it lets
/// a connection go that has said nothing, with room for a slow link.
const HELD_FOR: Duration = OWNER_DEADLINE.saturating_add(Duration::from_secs(5));

fn waits(pause: Duration, watch: Option<&Watch>) -> anyhow::Result<()> {
    if let Some(watch) = watch {
        watch.steps().tries_again(Instant::now() + pause);
    }
    ssh::hosts().pause(pause, || watch.is_none_or(Watch::wanted));
    wanted(watch)
}

/// Fail once the tab has closed.
pub(super) fn wanted(watch: Option<&Watch>) -> anyhow::Result<()> {
    anyhow::ensure!(
        watch.is_none_or(Watch::wanted),
        "its tab closed before its host had answered"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// When a jar held from the start is asked, up to `until`.
    fn asked(until: Duration) -> Vec<Duration> {
        let (mut pace, mut at) = (Pace::new(), Duration::ZERO);
        let mut asked = vec![at];
        while at < until {
            at += pace.takes_held(at);
            asked.push(at);
        }
        asked
    }

    /// #2874: a jar lets a silent connection go after its deadline, and the tab is
    /// back soon after that: not at the next of pauses that have doubled to
    /// several seconds by then.
    #[test]
    fn a_held_jar_is_asked_soon_after_it_lets_go() {
        let asked = asked(HELD_FOR);
        for free in (0..OWNER_DEADLINE.as_millis() as u64).step_by(100) {
            let free = Duration::from_millis(free) + Duration::from_millis(50);
            let next = asked.iter().find(|at| **at >= free).unwrap();
            assert!(
                *next <= free + Pace::HELD,
                "free at {free:?}, it is asked at {next:?}"
            );
        }
    }

    /// A link that drops again just after the tab was taken back leaves the jar
    /// held anew, for as long as the first time.
    #[test]
    fn a_jar_held_again_after_a_take_back_is_asked_as_soon() {
        let tab = super::super::FarTab::new("t", "shop", None);
        let mut pace = Pace::new();
        pace.held = Some(crate::app::RunCtx::some_time());
        tab.taken_back(pace);
        let (_, mut next) = tab.jar().taken.expect("taken back");
        assert_eq!(next.held, None, "the time of the last hold is counted");
        let pauses: Vec<_> = (0..8).map(|_| next.takes_held(Duration::ZERO)).collect();
        assert!(pauses.iter().all(|p| *p <= Pace::HELD), "{pauses:?}");
    }

    /// One held past that is asked no more often than any other.
    #[test]
    fn one_held_for_longer_is_asked_ever_less_often() {
        let asked = asked(Duration::from_mins(2));
        let gaps: Vec<Duration> = asked.windows(2).map(|at| at[1].abs_diff(at[0])).collect();
        assert_eq!(gaps.last(), Some(&Pace::MOST), "{gaps:?}");
    }
}
