//! Pure bookkeeping for a session restore: the tabs it could not open, and
//! what a column showed in its directory (its cursor, picks and filter).

use crate::app::View;
use crate::fs::Entry;
use crate::state::Picks;
use crate::state::sessions::{SavedColumn, SavedTab};
use std::hash::{Hash, Hasher};

use super::commander::{Commander, RestoredCursor};
use super::{AppState, Side};

/// What a list the user closed showed (`^s r`).
#[derive(Debug, Clone, Default)]
pub struct ClosedColumn {
    pub column: SavedColumn,
    /// The files it had picked and the one under its cursor, as it listed them.
    /// `None` for a session's, which has only their names.
    pub files: Option<Vec<Entry>>,
}

/// What of a [`ClosedColumn`] isn't there any more.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Missing {
    pub picks: usize,
    /// The file under the cursor.
    pub cursor: bool,
}

impl Commander {
    /// What the column shows in its directory, as a save keeps it: the file
    /// under its cursor and its filter, and beside them its picks, which the
    /// save has yet to sort into it. `None` when there is nothing to keep.
    pub fn draft(&self) -> Option<(SavedColumn, Picks)> {
        // It comes back in a folder here, which has none of that.
        if self.is_far() {
            return None;
        }
        // Not read yet: as the session it came from had it.
        if let Some(saved) = self.to_show.as_ref().filter(|_| self.unread) {
            let mut picks = Picks::new();
            for pick in &saved.picks {
                picks.insert(pick);
            }
            let saved = SavedColumn {
                picks: Vec::new(),
                ..saved.clone()
            };
            return Some((saved, picks));
        }
        self.shows()
    }

    /// [`Self::draft`], of a column on another host too.
    pub(in crate::app) fn shows(&self) -> Option<(SavedColumn, Picks)> {
        let under = if self.view == View::Dir {
            self.rows.get(self.cursor.index).map(|row| &row.path)
        } else {
            let place = self.list_place.as_ref();
            let here = place.filter(|place| place.dir == self.listing.dir);
            here.and_then(|place| place.on.as_ref())
        };
        let cursor = (under.and_then(|path| path.file_name())).map(std::path::PathBuf::from);
        let saved = SavedColumn {
            cursor,
            picks: Vec::new(),
            filter: self.temp_filter.clone(),
        };
        let any = saved != SavedColumn::default() || !self.picks.is_empty();
        any.then(|| (saved, self.picks.clone()))
    }

    /// Whether the cursor is on the file a restore wants it on.
    pub(super) fn is_on_restored(&self) -> bool {
        let under = self.rows.get(self.cursor.index);
        let name = under.and_then(|row| row.path.file_name());
        let restored = self.restored_cursor.as_ref();
        restored.is_some_and(|restored| name == Some(restored.name.as_os_str()))
    }
}

impl AppState {
    /// [`Commander::draft`] for column `side`. `None` when there is no such
    /// column.
    pub fn draft_column(&self, side: Side) -> Option<(SavedColumn, Picks)> {
        self.get_col(side)?.draft()
    }

    /// Have column `side` name `dir`, whose disk hasn't answered, with what it
    /// is `to_show` once a worker has read it.
    pub(in crate::app) fn leave_unread(
        &mut self,
        side: Side,
        dir: &std::path::Path,
        to_show: Option<SavedColumn>,
    ) {
        self.drop_opening(side);
        let unread = Commander::unread_at(dir, &self.active_project().config);
        let col = self.col_mut(side);
        *col = Commander {
            to_show,
            // Nothing drawn of the list it was is taken for this one's.
            list_generation: col.list_generation + 1,
            ..unread
        };
        self.rebuild_rows_for(side);
    }

    /// Put back what column `side` showed in its directory, once it is there
    /// again: the picks still listed, the filter, and the cursor on its file
    /// while that file is still listed.
    pub fn restore_column(&mut self, side: Side, saved: &SavedColumn) {
        let col = self.col_mut(side);
        let listed: std::collections::HashSet<&std::path::Path> = col
            .listing
            .entries
            .iter()
            .map(|e| e.path.as_path())
            .collect();
        for pick in &saved.picks {
            if listed.contains(pick.as_path()) {
                col.picks.insert(pick);
            }
        }
        col.temp_filter.clone_from(&saved.filter);
        let col = self.col_mut(side);
        col.restored_cursor = saved.cursor.clone().map(|name| RestoredCursor {
            dir: col.listing.dir.clone(),
            name: name.into_os_string(),
            at: col.cursor.index,
        });
        self.rebuild_rows_for(side);
    }

    /// [`Self::restore_column`] for a list the user closed. A pick is of a file,
    /// not of a name: one that has gone, or whose name is another file's by now,
    /// is left out, as the next `dd` would act on it.
    pub fn reopen_column(&mut self, side: Side, was: &ClosedColumn) -> Missing {
        use std::collections::HashMap;
        let by_path = |entries: &[Entry]| -> HashMap<std::path::PathBuf, Entry> {
            let entries = entries.iter().cloned();
            entries.map(|entry| (entry.path.clone(), entry)).collect()
        };
        let listing = &self.col(side).listing;
        let listed = by_path(&listing.entries);
        let known = was.files.as_deref().map(by_path);
        let is_there = |path: &std::path::Path| {
            listed.get(path).is_some_and(|now| {
                known
                    .as_ref()
                    .is_none_or(|known| known.get(path).is_some_and(|then| now.is_still(then)))
            })
        };
        let mut column = was.column.clone();
        column.picks.retain(|pick| is_there(pick));
        let cursor = column.cursor.as_ref();
        let missing = Missing {
            picks: was.column.picks.len() - column.picks.len(),
            cursor: cursor.is_some_and(|name| !is_there(&listing.dir.join(name))),
        };
        self.restore_column(side, &column);
        missing
    }

    /// After a rebuild of column `side`: the cursor back on the file a restore
    /// put it on, while that file is listed (#1436). A rebuild keeps the
    /// cursor's row number, so rows listed above it, or a column that lists
    /// nothing until its git walk lands (`=git`), would leave it on another
    /// file, and the next `dd` act on that one. It lets go once the user moves
    /// the cursor or the column its directory or its view, and once the
    /// column's first git walk has landed (`App::apply_git_worker_result`).
    pub(super) fn keep_restored_cursor(&mut self, side: Side, was_at: usize) {
        let col = self.col_mut(side);
        if col.view != View::Dir {
            col.restored_cursor = None;
        }
        let Some(restored) = col.restored_cursor.as_mut() else {
            return;
        };
        if restored.at != was_at || restored.dir != col.listing.dir {
            col.restored_cursor = None;
            return;
        }
        if let Some(index) = col.rows.iter().position(|row| {
            row.path
                .file_name()
                .is_some_and(|n| n == restored.name.as_os_str())
        }) {
            col.cursor.index = index;
        }
        restored.at = col.cursor.index;
    }

    /// What of column `side` a save keeps that the autosave watches for: its
    /// picks and filter. Not its cursor, which moves with every key.
    pub fn hash_column(&self, side: Side, hasher: &mut impl Hasher) {
        if let Some(col) = self.get_col(side).filter(|col| !col.is_far()) {
            col.picks.fingerprint().hash(hasher);
            col.temp_filter.hash(hasher);
        }
    }
}

#[derive(Debug, Clone)]
pub struct DeferredTab {
    pub saved_index: usize,
    pub tab: SavedTab,
    pub reason: String,
}

/// Restore the selected saved tab, or the next successful tab (then previous).
/// The indices are in spawn order, which is the saved order with gaps.
pub fn restored_active_index(restored: &[usize], saved_active: usize) -> usize {
    restored
        .iter()
        .position(|index| *index >= saved_active)
        .unwrap_or_else(|| restored.len().saturating_sub(1))
}

/// Put unopened records back at their saved positions where possible. Closing
/// live tabs can shorten the list; those records then append, never disappear.
/// Map the selected live tab through each insertion so it stays selected.
pub fn merge_saved_tabs(
    mut live: Vec<SavedTab>,
    live_active: usize,
    deferred: &[DeferredTab],
) -> (Vec<SavedTab>, usize) {
    let has_live = !live.is_empty();
    let mut active = live_active.min(live.len().saturating_sub(1));
    let mut deferred: Vec<_> = deferred.iter().collect();
    deferred.sort_by_key(|tab| tab.saved_index);
    for tab in deferred {
        let index = tab.saved_index.min(live.len());
        if has_live && index <= active {
            active += 1;
        }
        live.insert(
            index,
            SavedTab {
                unopened: true,
                ..tab.tab.clone()
            },
        );
    }
    (live, active)
}

/// Hash the metadata that the snapshot persists without resolving conversations
/// or allocating serialized copies during the event loop's autosave check.
pub fn hash_deferred_tabs(deferred: &[DeferredTab], hasher: &mut impl Hasher) {
    deferred.len().hash(hasher);
    for deferred in deferred {
        deferred.saved_index.hash(hasher);
        let tab = &deferred.tab;
        tab.command.hash(hasher);
        tab.label.hash(hasher);
        tab.cwd.hash(hasher);
        std::mem::discriminant(&tab.agent_kind).hash(hasher);
        tab.agent_session_id.hash(hasher);
        tab.agent_session_name.hash(hasher);
        tab.claim_owner.hash(hasher);
        tab.pane_id.hash(hasher);
        tab.agent_hint
            .as_ref()
            .map(std::mem::discriminant)
            .hash(hasher);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tab(label: &str) -> SavedTab {
        serde_json::from_value(serde_json::json!({"command": label, "label": label, "cwd": "/tmp"}))
            .expect("fixture")
    }

    /// A record put back is marked unopened: no agent runs it, so it holds no
    /// conversation against another spyc's restore.
    #[test]
    fn records_put_back_are_marked_unopened() {
        let deferred = vec![DeferredTab {
            saved_index: 0,
            tab: tab("kept"),
            reason: "refused".into(),
        }];
        let (tabs, _) = merge_saved_tabs(vec![tab("live")], 0, &deferred);
        let marked: Vec<(&str, bool)> = tabs
            .iter()
            .map(|tab| (tab.label.as_str(), tab.unopened))
            .collect();
        assert_eq!(marked, [("kept", true), ("live", false)]);
    }

    #[test]
    fn active_tab_maps_past_refusals_and_falls_forward_then_back() {
        assert_eq!(restored_active_index(&[1, 3, 4], 1), 0);
        assert_eq!(restored_active_index(&[1, 3, 4], 2), 1);
        assert_eq!(restored_active_index(&[1, 3, 4], 9), 2);
        assert_eq!(restored_active_index(&[], 0), 0);
    }

    #[test]
    fn saved_tabs_keep_gaps_and_active_identity_without_live_index_drift() {
        let deferred = vec![
            DeferredTab {
                saved_index: 3,
                tab: tab("d"),
                reason: "refused".into(),
            },
            DeferredTab {
                saved_index: 0,
                tab: tab("a"),
                reason: "refused".into(),
            },
        ];
        let (tabs, active) = merge_saved_tabs(vec![tab("b"), tab("c"), tab("e")], 1, &deferred);
        assert_eq!(
            tabs.iter().map(|t| t.label.as_str()).collect::<Vec<_>>(),
            ["a", "b", "c", "d", "e"]
        );
        assert_eq!(active, 2);
        let (tabs, active) = merge_saved_tabs(vec![], 0, &deferred);
        assert_eq!(
            tabs.iter().map(|t| t.label.as_str()).collect::<Vec<_>>(),
            ["a", "d"]
        );
        assert_eq!(active, 0);
        let (tabs, active) = merge_saved_tabs(vec![tab("new")], 0, &deferred);
        assert_eq!(
            tabs.iter().map(|t| t.label.as_str()).collect::<Vec<_>>(),
            ["a", "new", "d"]
        );
        assert_eq!(active, 1);
    }
}
