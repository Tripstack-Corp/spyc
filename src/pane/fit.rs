//! The size a pane's program is told, and a smaller one held back for a moment.
//!
//! Made smaller, the engine drops the cells outside the new size, and doesn't bring them
//! back as the pane grows again (`engine_ghostty`'s `smaller_and_back` tests). A program
//! draws them again only if it finds another size than it had. One whose pane shrank and
//! grew back before it looked finds none, and its rows stay empty (#2644). So a smaller
//! size waits until the pane has kept it for [`RESTS`], and one undone by then is told to
//! nobody. A larger size loses nothing, and is told at once.

use std::sync::PoisonError;
use std::time::{Duration, Instant};

use super::Pane;
use super::engine::Engine as _;

/// How long a pane keeps a smaller size before its program is told.
const RESTS: Duration = Duration::from_millis(40);

/// The most one that goes on changing waits: a window held smaller and smaller shows its
/// programs cut off meanwhile.
const AT_MOST: Duration = Duration::from_millis(120);

/// A smaller size the program isn't told yet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Held {
    size: (u16, u16),
    since: Instant,
    due: Instant,
}

/// The size to hold for a pane that is to be `size` at `now`, its program told `told` and
/// `held` held back. `None` where nothing is to be held.
fn hold(told: (u16, u16), held: Option<Held>, size: (u16, u16), now: Instant) -> Option<Held> {
    if size.0 >= told.0 && size.1 >= told.1 {
        return None;
    }
    match held {
        Some(held) if held.size == size => Some(held),
        Some(Held { since, .. }) => Some(Held {
            size,
            since,
            due: (now + RESTS).min(since + AT_MOST),
        }),
        None => Some(Held {
            size,
            since: now,
            due: now + RESTS,
        }),
    }
}

impl Pane {
    /// The program's pane is `rows` by `cols`: tell it, or with `now`, the caller's clock,
    /// hold a smaller size, which [`Self::tell_rested_size`] then tells.
    pub fn fit(&mut self, rows: u16, cols: u16, now: Option<Instant>) -> anyhow::Result<()> {
        let size = (rows.max(1), cols.max(1));
        // A stand-in's size is the one its program starts at.
        if let Some(now) = now.filter(|_| !self.starting) {
            self.held_size = hold(self.host.last_size, self.held_size, size, now);
            if self.held_size.is_some() {
                return Ok(());
            }
        }
        self.resize(size.0, size.1)
    }

    /// Tell the program the size held back, once the pane has kept it by `now`. Returns
    /// whether it was told, and when one still held is due.
    pub fn tell_rested_size(&mut self, now: Instant) -> (bool, Option<Instant>) {
        match self.held_size {
            Some(held) if now < held.due => (false, Some(held.due)),
            Some(Held { size, .. }) => (self.resize(size.0, size.1).is_ok(), None),
            None => (false, None),
        }
    }

    /// Tell the program the size held back now: a mouse event is at a cell of that size.
    pub fn tell_held_size(&mut self) {
        let (rows, cols) = self.size_to_have();
        let _ = self.resize(rows, cols);
    }

    /// The size of the program's pane: the one held back, else the one it was told.
    pub fn size_to_have(&self) -> (u16, u16) {
        self.held_size.map_or(self.host.last_size, |held| held.size)
    }

    /// Tell the pty about a new size. We also resize the emulator so the
    /// cell grid matches — without this, the child keeps drawing at the
    /// old dimensions.
    pub fn resize(&mut self, rows: u16, cols: u16) -> anyhow::Result<()> {
        // A tiny terminal can produce a 0-row pane rect, and a terminal
        // has at least one row and column, so never hand the engine or
        // the child a zero dimension.
        let rows = rows.max(1);
        let cols = cols.max(1);
        self.held_size = None;
        if (rows, cols) == self.host.last_size {
            return Ok(());
        }
        // Held from before the program is told until the screen has the size:
        // what it draws for the size at once is never read onto the old one,
        // where it would stay wrong until the program drew it all again.
        let mut parser = self.parser.lock().unwrap_or_else(PoisonError::into_inner);
        self.host.resize(rows, cols)?;
        // `set_size` is the engine's own resize; the seam does not expose it
        // because only the pane calls it.
        parser.screen_mut().set_size(rows, cols);
        drop(parser);
        // A far tab's snapshot can be due for its new size alone, and the
        // worker of a quiet tab waits for output alone (#2834).
        self.worker.bell.ring();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TOLD: (u16, u16) = (30, 100);
    const SMALLER: (u16, u16) = (20, 100);

    /// The size held after `asked`, a size at so many milliseconds, and when it is due.
    fn held(asked: &[((u16, u16), u64)]) -> Option<((u16, u16), u64)> {
        let start = crate::app::RunCtx::some_time();
        let ms = Duration::from_millis;
        let held = asked.iter().fold(None, |held, &(size, at)| {
            hold(TOLD, held, size, start + ms(at))
        })?;
        let due = held.due.duration_since(start).as_millis();
        Some((held.size, u64::try_from(due).unwrap()))
    }

    #[test]
    fn a_smaller_size_is_due_once_the_pane_has_kept_it() {
        assert_eq!(held(&[(SMALLER, 0)]), Some((SMALLER, 40)));
        assert_eq!(held(&[(SMALLER, 0), (SMALLER, 30)]), Some((SMALLER, 40)));
        assert_eq!(held(&[((40, 99), 0)]), Some(((40, 99), 40)));
    }

    #[test]
    fn a_larger_size_and_the_one_it_had_arent_held() {
        assert_eq!(held(&[((30, 101), 0)]), None);
        assert_eq!(held(&[(SMALLER, 0), (TOLD, 10)]), None);
        assert_eq!(held(&[(SMALLER, 0), ((31, 100), 10)]), None);
    }

    /// Smaller every 30 ms, so that it never rests.
    #[test]
    fn a_size_that_goes_on_changing_is_due_in_the_end() {
        let asked = [29, 28, 27, 26, 25].map(|rows| (rows, 100));
        let asked: Vec<_> = asked.into_iter().zip([0, 30, 60, 90, 119]).collect();
        assert_eq!(held(&asked[..3]), Some(((27, 100), 100)));
        assert_eq!(held(&asked), Some(((25, 100), 120)));
    }

    /// A window dragged smaller for three seconds, a size every 10 ms: the program is told
    /// as it goes, at most 120 ms and one change apart, and the last size is left to tell.
    #[test]
    fn a_long_drag_tells_its_program_as_it_goes() {
        let start = crate::app::RunCtx::some_time();
        let (mut told, mut last, mut waiting) = ((400, 100), 0, None);
        for step in 0..300_u16 {
            let at = u64::from(step) * 10;
            let now = start + Duration::from_millis(at);
            if let Some(due) = waiting.filter(|held: &Held| now >= held.due) {
                assert!(at - last <= 130, "{last} to {at}");
                (told, last, waiting) = (due.size, at, None);
            }
            waiting = hold(told, waiting, (400 - step, 100), now);
        }
        assert_eq!(waiting.map(|held| held.size), Some((101, 100)));
        assert!(told.0 < 120, "told as it went: {told:?}");
    }
}
