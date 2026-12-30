//! The picks a copy, a move or a removal works on. They go as it starts, so that what the
//! user picks meanwhile is for what they do next, and come back if it fails.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use super::moved::in_another_form;
use super::{AppState, ProjectId, Side};
use crate::fs::entry::{FileId, Seen};

#[derive(Debug, Clone)]
pub struct WorkedOn {
    project: ProjectId,
    side: Side,
    /// The folder the column was in.
    dir: PathBuf,
    /// What it works on, and once `since` is set those of it that were picked.
    paths: Vec<PathBuf>,
    /// The column's [`crate::state::Picks::changes`] once these had gone.
    since: Option<u64>,
    /// Which files these were then, where that can be told.
    files: HashMap<PathBuf, Option<FileId>>,
}

impl WorkedOn {
    /// Leave out what isn't there any more: a move that failed half-way had
    /// moved it. A path inside an archive is another error, and stays.
    pub fn still_there(mut self) -> Self {
        self.paths.retain(|path| {
            !std::fs::symlink_metadata(path)
                .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
        });
        self
    }

    /// Leave out `arrived`: a copy that failed had done with them.
    pub fn without(mut self, arrived: &[PathBuf]) -> Self {
        self.paths.retain(|path| !arrived.contains(path));
        self
    }

    /// Those a removal `left`, if any is there; `None` for none.
    pub fn left_by_removal(mut self, left: &[PathBuf]) -> Option<Self> {
        let left: HashSet<&PathBuf> = left.iter().collect();
        self.paths.retain(|path| left.contains(path));
        let left = self.still_there();
        (!left.paths.is_empty()).then_some(left)
    }

    /// The same, for one that begins after all.
    pub const fn begun_anew(mut self) -> Self {
        self.since = None;
        self
    }

    pub const fn side(&self) -> Side {
        self.side
    }
}

/// The copies, moves and removals asked for and not yet begun, each by the files it
/// reads or removes: those out of an archive read other copies than were picked.
#[derive(Debug, Default)]
pub struct Work {
    begins: Vec<(Vec<PathBuf>, WorkedOn)>,
    /// What the user was asked about at each path that a move or a removal takes.
    seen: Seen,
}

impl Work {
    pub fn expect(&mut self, reads: &[&Path], on: WorkedOn) {
        let reads = reads.iter().map(|path| path.to_path_buf()).collect();
        self.begins.push((reads, on));
    }

    /// What the one that reads `reads` works on.
    pub fn take(&mut self, reads: &[&Path]) -> Option<WorkedOn> {
        let is_it = |(of, _): &(Vec<PathBuf>, WorkedOn)| of == reads;
        let n = self.begins.iter().position(is_it)?;
        Some(self.begins.remove(n).1)
    }

    /// The move or removal of `paths` is of what was `seen` there. Those asked for before it
    /// may not have begun: a Lua script can ask for several at once.
    pub fn was_seen<'a>(&mut self, paths: impl IntoIterator<Item = &'a Path>, seen: Seen) {
        self.take_seen(paths);
        self.seen.extend(seen);
    }

    /// What was seen at `paths`, for the move or the removal that takes them.
    pub fn take_seen<'a>(&mut self, paths: impl IntoIterator<Item = &'a Path>) -> Seen {
        (paths.into_iter())
            .filter_map(|path| self.seen.remove_entry(path))
            .collect()
    }
}

impl AppState {
    /// The copy or move asked for next is of `paths`, in the column asked in.
    pub(in crate::app) fn will_work_on(&mut self, paths: &[&Path]) {
        let on = WorkedOn {
            project: self.active,
            side: self.asked_side(),
            dir: self.asked_dir().to_path_buf(),
            paths: paths.iter().map(|path| path.to_path_buf()).collect(),
            since: None,
            files: HashMap::new(),
        };
        // One left over from a copy that never ran is not this one's.
        self.folders.work.take(paths);
        self.folders.work.expect(paths, on);
    }

    /// The removal asked for next is of `paths`, in `side`. Their picks go now, as the
    /// user has said yes to it.
    pub(in crate::app) fn will_remove(&mut self, side: Side, paths: &[PathBuf]) {
        let on = WorkedOn {
            project: self.active,
            side,
            dir: self.col(side).listing.dir.clone(),
            paths: paths.to_vec(),
            since: None,
            files: HashMap::new(),
        };
        let on = self.unpick_worked_on(on);
        let removes: Vec<&Path> = paths.iter().map(PathBuf::as_path).collect();
        self.folders.work.take(&removes);
        if let Some(on) = on {
            self.folders.work.expect(&removes, on);
        }
    }

    /// End the picks the copy or move that starts works on: what to give
    /// [`Self::pick_again`] if it fails.
    pub(in crate::app) fn unpick_worked_on(&mut self, mut on: WorkedOn) -> Option<WorkedOn> {
        if on.since.is_some() {
            return Some(on);
        }
        if on.project != self.active {
            return None;
        }
        let picks = &self.get_col(on.side)?.picks;
        on.paths.retain(|path| picks.contains(path));
        self.unpick(on.side, &on.paths);
        on.since = Some(self.col(on.side).picks.changes());
        let gone: HashSet<&Path> = on.paths.iter().map(PathBuf::as_path).collect();
        on.files = (self.col(on.side).listing.entries.iter())
            .filter(|entry| gone.contains(entry.path.as_path()))
            .map(|entry| (entry.path.clone(), entry.id))
            .collect();
        (!on.paths.is_empty()).then_some(on)
    }

    /// Pick again what a copy, a move or a removal that failed worked on. Not once the user
    /// has picked or unpicked others, which are for what they do next, or has
    /// left the folder, though they came back. One whose name changed case meanwhile is
    /// picked by the name it is listed by. Whether it did.
    pub(in crate::app) fn pick_again(&mut self, on: &WorkedOn) -> bool {
        if on.project != self.active {
            return false;
        }
        let as_it_was = |col: &super::Commander| {
            Some(col.picks.changes()) == on.since && col.listing.dir == on.dir
        };
        if !self.get_col(on.side).is_some_and(as_it_was) {
            return false;
        }
        let col = self.col_mut(on.side);
        let files = || {
            (on.files.iter())
                .map(|(at, id)| (at.as_path(), *id))
                .collect()
        };
        let changed = in_another_form(on.paths.iter(), files, &col.listing);
        let changed: HashMap<_, _> = changed.into_iter().collect();
        for path in &on.paths {
            match changed.get(path) {
                Some(None) => {}
                Some(Some(to)) => col.picks.insert(to),
                None => col.picks.insert(path),
            }
        }
        col.list_generation = col.list_generation.wrapping_add(1);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fs::entry::AsSeen;

    /// A Lua script's removals are all asked for before the first begins.
    #[test]
    fn each_of_two_removals_asked_for_at_once_keeps_what_was_seen() {
        let (a, b) = (Path::new("a"), Path::new("b"));
        let of = |path: &Path| Seen::from([(path.to_path_buf(), AsSeen::NOTHING)]);
        let mut work = Work::default();
        work.was_seen([a], of(a));
        work.was_seen([b], of(b));
        assert_eq!(work.take_seen([a]), of(a));
        // Asked for again where the list doesn't say: what it said before counts no more.
        work.was_seen([b], Seen::new());
        assert_eq!(work.take_seen([b]), Seen::new());
    }
}
