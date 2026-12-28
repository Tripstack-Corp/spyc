//! The picks of files that were moved, by spyc or by another program.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use super::{AppState, Side};
use crate::archive::given::fold;
use crate::fs::entry::FileId;
use crate::fs::{Entry, Listing};

/// Whether the system's disks take two names of different case for one, as a rule. By the
/// list alone it can't be told: on Linux `notes` that went and `Notes` that came are two
/// files.
const TWO_NAMES_ARE_ONE: bool = cfg!(target_os = "macos");

/// Which file each path of a list is, where that can be told.
pub(super) type Files<'a> = HashMap<&'a Path, Option<FileId>>;

pub(super) fn files_of(listing: &Listing) -> Files<'_> {
    (listing.entries.iter())
        .map(|entry| (entry.path.as_path(), entry.id))
        .collect()
}

/// Each of `paths` that `now` hasn't, though it has its name in another case, or with an
/// accent composed another way. The old name still leads to the file there, which no row
/// shows by it. With each the entry's path, if that is the file it was by `before`: a
/// program renamed it. If not, another file came by that name.
///
/// None where `now` or `before` has both names: that disk tells them apart.
pub(super) fn in_another_form<'a>(
    paths: impl Iterator<Item = &'a PathBuf>,
    before: impl FnOnce() -> Files<'a>,
    now: &Listing,
) -> Vec<(PathBuf, Option<PathBuf>)> {
    if !TWO_NAMES_ARE_ONE {
        return Vec::new();
    }
    let listed: HashSet<&Path> = now.entries.iter().map(|e| e.path.as_path()).collect();
    let gone: Vec<&PathBuf> = paths.filter(|at| !listed.contains(at.as_path())).collect();
    if gone.is_empty() {
        return Vec::new();
    }
    let before = before();
    let mut forms: HashMap<String, Vec<&Entry>> = HashMap::new();
    for entry in &now.entries {
        forms.entry(fold(&entry.name)).or_default().push(entry);
    }
    let form_of = |at: &PathBuf| {
        let name = at
            .file_name()
            .filter(|_| at.parent() == Some(now.dir.as_path()))?;
        let [entry] = forms.get(&fold(&name.to_string_lossy()))?[..] else {
            return None;
        };
        let was = before.get(at.as_path()).copied();
        if was.is_some() && before.contains_key(entry.path.as_path()) {
            return None;
        }
        let same = entry.id.is_some() && was.flatten() == entry.id;
        Some((at.clone(), same.then(|| entry.path.clone())))
    };
    gone.into_iter().filter_map(form_of).collect()
}

impl AppState {
    /// `side` lists its folder anew, `before` what it listed: a pick by a name that is now
    /// there in another form goes over to that, or ends ([`in_another_form`]).
    pub(super) fn picks_keep_to_the_list(&mut self, side: Side, before: &Listing) {
        let col = self.col(side);
        let now = &col.listing;
        if col.picks.is_empty() || before.dir != now.dir || self.mounts.resolve(&now.dir).is_some()
        {
            return;
        }
        let changed = in_another_form(col.picks.iter(), || files_of(before), now);
        let picks = &mut self.col_mut(side).picks;
        for (from, to) in changed {
            picks.remove(&from);
            if let Some(to) = to {
                picks.insert(&to);
            }
        }
    }

    /// Have each pick of what was `moved`, from the one path to the other, follow it where
    /// the column shows it by its new name, and end where it doesn't. The columns whose
    /// picks it changed. Their folders may not have been read since: what each lists is
    /// moved with the picks.
    pub(in crate::app) fn picks_follow(&mut self, moved: &[(PathBuf, PathBuf)]) -> Vec<Side> {
        let to: HashMap<&Path, &Path> = (moved.iter())
            .map(|(from, to)| (from.as_path(), to.as_path()))
            .collect();
        let mut changed = Vec::new();
        for side in self.active_sides() {
            let col = self.col_mut(side);
            let picked: Vec<_> = (moved.iter())
                .filter(|(from, _)| col.picks.contains(from))
                .collect();
            if picked.is_empty() {
                continue;
            }
            for (from, _) in &picked {
                col.picks.remove(from);
            }
            // Before the rows are made: `=!` shows what is picked.
            for (_, to) in &picked {
                col.picks.insert(to);
            }
            col.listing.move_entries(&to);
            col.listing.sort(col.sort_order, col.sort_reversed);
            let rows = self.build_dir_rows(side);
            let shown: HashSet<&Path> = (rows.iter().filter(|row| !row.deleted))
                .map(|row| row.path.as_path())
                .collect();
            for (_, to) in &picked {
                if !shown.contains(to.as_path()) {
                    self.col_mut(side).picks.remove(to);
                }
            }
            self.rebuild_rows_keeping_cursor_for(side);
            changed.push(side);
        }
        changed
    }
}
