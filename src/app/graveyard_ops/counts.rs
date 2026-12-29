//! How many counts for `R`'s question may wait on disks that don't answer. A
//! count that has begun can't be stopped, so each question answered before its
//! count is in leaves a thread until the disk answers. As with a folder's
//! reads, a few are let out for the same files, since a share that was mounted
//! again answers a new count and never the old ones. A further question then
//! starts none: it is told what the newest of them finds. Past [`MOST`] in all,
//! a question about other files says that they aren't counted. `y` removes them
//! either way.

use std::path::PathBuf;
use std::sync::Arc;

/// The counts let out for the same files.
const FOR_THE_SAME: usize = 4;

/// The counts let out in all.
const MOST: usize = 32;

/// The counts that workers have, oldest first.
#[derive(Default)]
pub(in crate::app) struct Counts(Vec<CountOut>);

struct CountOut {
    /// The question it was begun for, which it lands with.
    begun_for: u64,
    /// The question that is told what it finds.
    serves: u64,
    paths: Arc<Vec<PathBuf>>,
}

/// What a question that wants its files counted gets.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Begun {
    /// A count of its own.
    Counts,
    /// What an earlier count of the same files finds.
    Shares,
    /// None.
    Refused,
}

impl Counts {
    /// The `ask`th question wants `paths` counted. One question is up at a
    /// time, so every count out is an earlier one's.
    pub(super) fn begin(&mut self, ask: u64, paths: &Arc<Vec<PathBuf>>) -> Begun {
        let same = |count: &CountOut| same_paths(&count.paths, paths);
        let of_the_same = self.0.iter().filter(|count| same(count)).count();
        let full = self.0.len() >= MOST;
        if (full || of_the_same >= FOR_THE_SAME)
            && let Some(newest) = self.0.iter_mut().rfind(|count| same(count))
        {
            newest.serves = ask;
            return Begun::Shares;
        }
        if full {
            return Begun::Refused;
        }
        self.0.push(CountOut {
            begun_for: ask,
            serves: ask,
            paths: Arc::clone(paths),
        });
        Begun::Counts
    }

    /// How many are out.
    pub(super) const fn out(&self) -> usize {
        self.0.len()
    }

    /// The count begun for the `ask`th question has landed: the question
    /// that is told what it found.
    pub(super) fn landed(&mut self, ask: u64) -> u64 {
        let at = self.0.iter().position(|count| count.begun_for == ask);
        at.map_or(ask, |at| self.0.remove(at).serves)
    }
}

/// Whether `a` and `b` are the same, byte for byte: comparing paths part by
/// part takes too long for 100,000 picks.
fn same_paths(a: &[PathBuf], b: &[PathBuf]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(a, b)| a.as_os_str() == b.as_os_str())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths(name: &str) -> Arc<Vec<PathBuf>> {
        Arc::new(vec![PathBuf::from("/share").join(name)])
    }

    #[test]
    fn a_further_question_about_the_same_files_is_told_what_the_newest_count_finds() {
        let mut counts = Counts::default();
        for ask in 1..=4 {
            assert_eq!(counts.begin(ask, &paths("a")), Begun::Counts);
        }
        assert_eq!(counts.begin(5, &paths("a")), Begun::Shares);
        assert_eq!(counts.begin(6, &paths("a")), Begun::Shares);
        assert_eq!(counts.begin(7, &paths("b")), Begun::Counts, "other files");
        assert_eq!([3, 4, 7].map(|ask| counts.landed(ask)), [3, 6, 7]);
        assert_eq!(counts.begin(8, &paths("a")), Begun::Counts, "two landed");
    }

    #[test]
    fn counts_are_bounded_over_all_files() {
        let mut counts = Counts::default();
        for ask in 0..MOST as u64 {
            let paths = paths(&ask.to_string());
            assert_eq!(counts.begin(ask, &paths), Begun::Counts);
        }
        assert_eq!(counts.begin(100, &paths("new")), Begun::Refused);
        assert_eq!(counts.begin(101, &paths("3")), Begun::Shares);
        assert_eq!(counts.landed(3), 101);
        assert_eq!(
            counts.begin(102, &paths("new")),
            Begun::Counts,
            "one landed"
        );
    }
}
