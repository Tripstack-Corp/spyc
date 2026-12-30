//! The counts for `R`'s question, one worker each. A count stops when its
//! question closes, whichever way (#2704), but one that waits on a disk that
//! doesn't answer stops only once that disk does. So no other is begun on that
//! disk before it has landed: a dead mount holds one thread, however often it
//! is asked about. The question meanwhile says that its files are being
//! counted, and `y` removes them either way. A question about files on another
//! disk is counted at once.
//!
//! Which disk a file is on is what the listing said, as asking the disk would
//! wait on it. A folder that has another disk mounted inside it is counted as
//! on its own.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// The disks some files are on, by number: `None` for files of which the
/// listing doesn't say.
pub(super) type Disks = Vec<Option<u64>>;

/// The counts that workers have, and the question that has yet to get one.
#[derive(Default)]
pub(in crate::app) struct Counts {
    out: Vec<CountOut>,
    wanted: Option<Wanted>,
}

struct CountOut {
    ask: u64,
    disks: Disks,
    stop: Arc<AtomicBool>,
}

/// The `ask`th question, which wants `paths` counted.
struct Wanted {
    ask: u64,
    paths: Arc<Vec<PathBuf>>,
    disks: Disks,
}

/// A count for a worker to make, until `stop` is set.
pub(super) struct Begun {
    pub(super) ask: u64,
    pub(super) paths: Arc<Vec<PathBuf>>,
    pub(super) stop: Arc<AtomicBool>,
}

impl Counts {
    /// The `ask`th question wants `paths` counted, which are on `disks`. One
    /// question is up at a time, so every count out is a closed one's.
    pub(super) fn want(&mut self, ask: u64, paths: Arc<Vec<PathBuf>>, disks: Disks) {
        self.only_for(None);
        self.wanted = Some(Wanted { ask, paths, disks });
    }

    /// Stop each count but the one for the question that is `up`.
    pub(super) fn only_for(&mut self, up: Option<u64>) {
        for count in self.out.iter().filter(|count| Some(count.ask) != up) {
            count.stop.store(true, Ordering::Relaxed);
        }
        self.wanted.take_if(|wanted| Some(wanted.ask) != up);
    }

    /// The count that is wanted, unless one is still out on a disk of its.
    pub(super) fn begin(&mut self) -> Option<Begun> {
        let out = &self.out;
        let held = |disk: &Option<u64>| out.iter().any(|count| count.disks.contains(disk));
        let Wanted { ask, paths, disks } =
            (self.wanted).take_if(|wanted| !wanted.disks.iter().any(held))?;
        let stop = Arc::<AtomicBool>::default();
        self.out.push(CountOut {
            ask,
            disks,
            stop: Arc::clone(&stop),
        });
        Some(Begun { ask, paths, stop })
    }

    /// How many are out.
    pub(super) const fn out(&self) -> usize {
        self.out.len()
    }

    /// The `ask`th question's count has landed.
    pub(super) fn landed(&mut self, ask: u64) {
        self.out.retain(|count| count.ask != ask);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The `ask`th question, about a file on each of `disks`: whether it is
    /// counted at once.
    fn asks(counts: &mut Counts, ask: u64, disks: &[Option<u64>]) -> Option<Begun> {
        counts.want(ask, Arc::default(), disks.to_vec());
        counts.begin()
    }

    #[test]
    fn a_disk_has_one_count_at_a_time_and_the_newest_question_the_next() {
        let mut counts = Counts::default();
        let first = asks(&mut counts, 1, &[Some(7)]).expect("nothing else is out");
        assert!(!first.stop.load(Ordering::Relaxed), "its question is up");
        assert!(asks(&mut counts, 2, &[Some(7)]).is_none());
        assert!(first.stop.load(Ordering::Relaxed), "its question closed");
        assert!(asks(&mut counts, 3, &[Some(1), Some(7)]).is_none());
        counts.landed(1);
        assert_eq!(counts.begin().map(|begun| begun.ask), Some(3));
        assert!(counts.begin().is_none(), "it is counted once");
    }

    #[test]
    fn another_disk_is_counted_while_one_does_not_answer() {
        let mut counts = Counts::default();
        assert!(asks(&mut counts, 1, &[Some(7)]).is_some());
        assert!(asks(&mut counts, 2, &[Some(8)]).is_some());
        assert!(asks(&mut counts, 3, &[None]).is_some());
        assert!(asks(&mut counts, 4, &[None]).is_none(), "maybe the same");
    }

    #[test]
    fn a_question_that_closed_is_not_counted_later() {
        let mut counts = Counts::default();
        let first = asks(&mut counts, 1, &[Some(7)]).unwrap();
        counts.only_for(Some(1));
        assert!(!first.stop.load(Ordering::Relaxed), "it is still up");
        assert!(asks(&mut counts, 2, &[Some(7)]).is_none());
        counts.only_for(None);
        counts.landed(1);
        assert!(counts.begin().is_none());
    }
}
