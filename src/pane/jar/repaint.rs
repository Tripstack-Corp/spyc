//! The repaint after a gap (`JAR_PROTOCOL.md` R12c). Bytes a jar dropped can't
//! be replayed, so the program is made to draw its screen again: its PTY is
//! given a size a row off, held there for [`REPAINT_HOLD`], then given its own
//! size again. A `SIGWINCH` at an unchanged size repaints nothing, and two
//! sizes that reach the PTY back to back reach a program as one: a Node
//! program on macOS saw the size a row off in none of 40 trials so, idle or
//! busy, and in all 40 held.
//!
//! The hold starts on the jar's word that the PTY took the size a row off,
//! its `Resized` frame, never on spyc's send: a jar whose owner's frames
//! queued up behind a stall reads both sizes together, however long spyc held
//! between sending them (#1497). Only a word from after the size went out
//! counts, never a replayed one at that size. A jar dropping events can drop
//! that word too, so another gap while it waits starts the hold as well: then
//! the program may get both sizes together again, but it is never left a row
//! off, and later gaps repaint.
//!
//! The hold isn't cut short when output arrives: bytes the program wrote
//! before it handled the signal can reach the jar after the resize, and
//! ending the hold on them sends the second size before the program read
//! the first.
//!
//! A take-back doesn't send the pane's unchanged size as it finishes, though a
//! new tab's start does (`PtySpec::nudge_winch`): on a loaded machine it came
//! after the size a row off and ended the hold at once (#2899).

use std::time::{Duration, Instant};

/// How long a repaint holds the size a row off once the PTY has it.
pub(super) const REPAINT_HOLD: Duration = Duration::from_millis(100);

/// Where a pane's repaint is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stage {
    Idle,
    /// The size a row off went to the jar, with its output handed over up to
    /// `from`; the jar hasn't said its PTY took that size.
    Sent {
        size: (u16, u16),
        from: u64,
    },
    /// The PTY took the size a row off at this moment.
    Held(Instant),
}

/// A pane's repaint: how long it holds, and where it is.
#[derive(Debug)]
pub(super) struct Repaint {
    hold: Duration,
    stage: Stage,
}

impl Repaint {
    /// A repaint that holds a size a row off for `hold`.
    pub(super) const fn new(hold: Duration) -> Self {
        Self {
            hold,
            stage: Stage::Idle,
        }
    }

    /// A gap, with the PTY at `size` and the jar's output handed over up to
    /// `from`: the size to give the PTY, a row off, unless a repaint is under
    /// way or the PTY has no row or column to spare.
    pub(super) const fn start(
        &mut self,
        (rows, cols): (u16, u16),
        from: u64,
    ) -> Option<(u16, u16)> {
        if !matches!(self.stage, Stage::Idle) {
            return None;
        }
        let off = if rows > 1 {
            (rows - 1, cols)
        } else if cols > 1 {
            (rows, cols - 1)
        } else {
            return None;
        };
        self.stage = Stage::Sent { size: off, from };
        Some(off)
    }

    /// The jar says its PTY took `size` at its `offset`, heard at `now`: the
    /// hold starts if that is the size a row off this repaint sent, taken
    /// after it went out.
    pub(super) fn applied(&mut self, size: (u16, u16), offset: u64, now: Instant) {
        if let Stage::Sent { size: sent, from } = self.stage
            && sent == size
            && offset >= from
        {
            self.stage = Stage::Held(now);
        }
    }

    /// Another gap at `now`, which may have dropped the jar's word: a repaint
    /// waiting for it holds from now.
    pub(super) const fn gap(&mut self, now: Instant) {
        if matches!(self.stage, Stage::Sent { .. }) {
            self.stage = Stage::Held(now);
        }
    }

    /// How long the hold has left at `now`, while one is held.
    pub(super) fn left(&self, now: Instant) -> Option<Duration> {
        match self.stage {
            Stage::Held(since) => Some(
                self.hold
                    .saturating_sub(now.saturating_duration_since(since)),
            ),
            Stage::Idle | Stage::Sent { .. } => None,
        }
    }

    /// Whether the hold has run out at `now`; the repaint ends if so.
    pub(super) fn ran_out(&mut self, now: Instant) -> bool {
        let out = self.left(now).is_some_and(|left| left.is_zero());
        if out {
            self.stage = Stage::Idle;
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A moment to hand the repaint, which takes its time as a value: no
    /// test here decides anything from the clock.
    fn moment() -> Instant {
        Instant::now()
    }

    /// A size a row off, held from the jar's word for its time and then given
    /// up, once; one repaint at a time, and a later gap holds again.
    #[test]
    fn a_hold_runs_its_time_once_from_the_jars_word() {
        let now = moment();
        let mut r = Repaint::new(REPAINT_HOLD);
        assert_eq!(r.start((24, 80), 10), Some((23, 80)));
        assert_eq!(r.start((24, 80), 10), None, "one repaint at a time");
        assert!(
            !r.ran_out(now + REPAINT_HOLD),
            "no hold runs before the jar says the PTY took the size"
        );
        assert_eq!(r.left(now), None);
        r.applied((23, 80), 10, now);
        assert!(!r.ran_out(now));
        assert!(r.ran_out(now + REPAINT_HOLD));
        assert!(!r.ran_out(now + REPAINT_HOLD), "once");
        assert_eq!(r.left(now), None);
        assert_eq!(
            r.start((24, 80), 20),
            Some((23, 80)),
            "a later gap holds again"
        );
    }

    /// Only the size a row off, taken after it went out, starts the hold:
    /// another size the jar applied meanwhile, one when no repaint is under
    /// way, or a replayed one from before, starts nothing.
    #[test]
    fn only_the_size_a_row_off_taken_after_it_went_out_starts_the_hold() {
        let now = moment();
        let mut r = Repaint::new(REPAINT_HOLD);
        r.applied((23, 80), 50, now);
        assert_eq!(r.left(now), None, "no repaint under way");
        assert_eq!(r.start((24, 80), 50), Some((23, 80)));
        r.applied((24, 80), 50, now);
        assert_eq!(r.left(now), None, "the pane's own size");
        r.applied((23, 80), 49, now);
        assert_eq!(r.left(now), None, "a replayed word from before it went out");
        r.applied((23, 80), 50, now);
        assert_eq!(r.left(now), Some(REPAINT_HOLD));
    }

    /// Another gap while the jar's word is awaited may have dropped it: the
    /// hold starts then, so the size goes back. A gap with no repaint under
    /// way, or one already holding, changes nothing.
    #[test]
    fn a_gap_while_the_word_is_awaited_starts_the_hold() {
        let now = moment();
        let mut r = Repaint::new(REPAINT_HOLD);
        r.gap(now);
        assert_eq!(r.left(now), None, "no repaint under way");
        assert_eq!(r.start((24, 80), 0), Some((23, 80)));
        r.gap(now);
        assert_eq!(r.left(now), Some(REPAINT_HOLD));
        r.gap(now + REPAINT_HOLD);
        assert!(r.ran_out(now + REPAINT_HOLD), "held from the first gap");
    }

    /// One row: a column off. One cell: nothing to spare, no hold.
    #[test]
    fn a_pane_with_no_row_to_spare_holds_a_column_off_or_nothing() {
        assert_eq!(Repaint::new(REPAINT_HOLD).start((1, 80), 0), Some((1, 79)));
        assert_eq!(Repaint::new(REPAINT_HOLD).start((1, 1), 0), None);
    }
}
