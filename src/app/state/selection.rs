//! `AppState` selection: picks, marks, inventory take/drop, and the
//! inventory/graveyard view toggles. Split from `state` verbatim.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use crate::fs::entry::{AsSeen, Seen};
use crate::keymap::{Action, ResolverOutcome};
use crate::state::{Cursor, Mark};

use crate::app::View;

use super::{AppState, Side};

impl AppState {
    /// The files a command acts on: the picks, else the entry under the
    /// cursor, or while a prompt is answered the ones it was opened on.
    pub fn selection_paths(&self) -> Vec<&Path> {
        if let Some(asked) = self.asked_selection() {
            asked.iter().map(|p| p.path.as_path()).collect()
        } else {
            self.selection_now()
        }
    }

    /// The picks, else the entry under the cursor, prompt or no prompt.
    pub(super) fn selection_now(&self) -> Vec<&Path> {
        if self.cur().view == View::Dir && !self.cur().picks.is_empty() {
            self.cur().picks.iter().map(PathBuf::as_path).collect()
        } else if let Some(row) = self.cur().rows.get(self.cur().cursor.index) {
            vec![row.path.as_path()]
        } else {
            Vec::new()
        }
    }

    /// What `R` removes, or `dd`, or `Ndd` with `count`: the selection, or with
    /// a count the entry under the cursor and those below, picks or no picks.
    pub(super) fn removal_of(&self, count: Option<usize>) -> Vec<PathBuf> {
        let Some(n) = count else {
            let selection = self.selection_paths().into_iter();
            return selection.map(Path::to_path_buf).collect();
        };
        let rows = self.cur().rows.iter().skip(self.cur().cursor.index);
        rows.take(n).map(|row| row.path.clone()).collect()
    }

    /// End the picks of `paths` in `side`: an operation works on them now.
    pub(in crate::app) fn unpick(&mut self, side: Side, paths: &[PathBuf]) {
        let col = self.col_mut(side);
        for path in paths {
            col.picks.remove(path);
        }
        col.list_generation = col.list_generation.wrapping_add(1);
    }

    /// What the `d` just typed would remove with a second one, if one was.
    pub(in crate::app) fn removal_begun(&self) -> Option<Vec<PathBuf>> {
        let count = self.resolver.removal_begun()?;
        Some(self.removal_of(count))
    }

    /// [`Self::removal_begun`], with what the list shows at each path.
    fn removal_seen(&self) -> Option<(Vec<PathBuf>, Seen)> {
        let paths = self.removal_begun()?;
        let seen = self.seen_at(paths.iter().map(PathBuf::as_path));
        Some((paths, seen))
    }

    /// What the user sees at each of `paths` in the column they work in, or saw there as the
    /// prompt being answered was opened. The inventory and the graveyard show files that
    /// were, so nothing is seen there. A pick stays when its file has gone from the list.
    pub(in crate::app) fn seen_at<'a>(&self, paths: impl Iterator<Item = &'a Path>) -> Seen {
        if let Some(on) = &self.folders.answering {
            return paths
                .filter_map(|path| on.seen().get_key_value(path))
                .map(|(path, seen)| (path.clone(), *seen))
                .collect();
        }
        if self.cur().view != View::Dir {
            return Seen::new();
        }
        let mut paths: HashSet<&Path> = paths.collect();
        let listing = &self.cur().listing;
        let mut seen: Seen = (listing.entries.iter())
            .filter(|entry| paths.remove(entry.path.as_path()))
            .map(|entry| (entry.path.clone(), entry.into()))
            .collect();
        // A list that isn't read yet or was cut short, and that of an archive's members, don't
        // say what isn't there. A struck-through row does.
        let col = self.cur();
        let whole = !col.unread && !listing.truncated;
        let whole = whole && self.mounts.resolve(&listing.dir).is_none();
        let gone = paths.into_iter().filter(|path| {
            let is_deleted = || col.rows.iter().any(|row| row.deleted && row.path == **path);
            path.parent() == Some(&listing.dir) && (whole || is_deleted())
        });
        seen.extend(gone.map(|path| (path.to_path_buf(), AsSeen::NOTHING)));
        seen
    }

    /// Have a `dd` remove what was there at its first `d`, as `outcome` of the
    /// second, or nothing: a refresh between the two may have put the cursor on
    /// another file, and `[delete] confirm = false` asks nothing.
    pub(super) fn hold_to_first_d(
        &mut self,
        begun: bool,
        outcome: ResolverOutcome,
    ) -> ResolverOutcome {
        let first = self.folders.removing.take().filter(|_| begun);
        match outcome {
            ResolverOutcome::Action(action) if !self.may_remove(first.as_ref(), &action) => {
                ResolverOutcome::Ignored
            }
            outcome => {
                self.folders.removing = self.removal_seen();
                outcome
            }
        }
    }

    /// Whether `action` is no removal of anything but `first`, with a word to
    /// the user where it isn't.
    fn may_remove(&mut self, first: Option<&(Vec<PathBuf>, Seen)>, action: &Action) -> bool {
        let (Some((first, seen)), Action::RemovePrompt(count)) = (first, action) else {
            return true;
        };
        let now = self.removal_of(*count);
        let same = now == *first && self.seen_at(now.iter().map(PathBuf::as_path)) == *seen;
        if !same {
            self.flash_info("the list changed after the first d: nothing removed");
        }
        same
    }

    /// Whether a click on the menu row for `action` may do it, as
    /// [`Self::hold_to_first_d`] says of a key. Asked with the chord still
    /// half typed.
    pub(in crate::app) fn may_click(&mut self, action: &Action) -> bool {
        let first = self.folders.removing.take();
        let count = self.resolver.removal_begun();
        match (action, count) {
            (Action::RemovePrompt(_), Some(count)) => {
                self.may_remove(first.as_ref(), &Action::RemovePrompt(count))
            }
            _ => true,
        }
    }

    /// [`Self::selection_paths`], each marked with whether the column lists it
    /// as a directory. Kinds come from `lstat`, so a symlink to a directory is
    /// not one. A filter can hide a pick from `rows` but not from the listing,
    /// so both are consulted.
    pub fn selection_pane_paths(&self) -> Vec<crate::shell::PanePath> {
        use crate::fs::EntryKind;
        if let Some(asked) = self.asked_selection() {
            return asked.to_vec();
        }
        let col = self.cur();
        let dirs: HashSet<&Path> = col
            .rows
            .iter()
            .map(|r| (r.path.as_path(), r.kind))
            .chain(
                col.listing
                    .entries
                    .iter()
                    .map(|e| (e.path.as_path(), e.kind)),
            )
            .filter(|&(_, kind)| kind == EntryKind::Dir)
            .map(|(p, _)| p)
            .collect();
        self.selection_paths()
            .into_iter()
            .map(|p| crate::shell::PanePath {
                path: p.to_path_buf(),
                is_dir: dirs.contains(p),
            })
            .collect()
    }

    /// Expand `%` in a shell command against the selection, each path relative
    /// to the column's directory, which is where the command runs. Inside an
    /// archive mount the command runs outside it, so the paths stay absolute:
    /// relative, they would name files beside the archive.
    pub fn expand_selection_percent(
        &self,
        template: &str,
    ) -> Result<String, crate::shell::expand::NonUtf8Path> {
        self.expand_selection_percent_in(template, self.asked_dir())
    }

    /// [`Self::expand_selection_percent`] for a command that runs in `run_dir`,
    /// such as a `^a c` tab's: each path named from `run_dir`.
    pub fn expand_selection_percent_in(
        &self,
        template: &str,
        run_dir: &std::path::Path,
    ) -> Result<String, crate::shell::expand::NonUtf8Path> {
        let in_mount = self.mounts.resolve(self.asked_dir()).is_some();
        let cwd = (!in_mount).then_some(run_dir);
        crate::shell::expand_percent(template, &self.selection_paths(), cwd)
    }

    /// `template`, a command for the host the column is on, `%` the selection as
    /// that host names it, by whole paths: the tab may start in another folder than
    /// it was to, and a relative name would be another file there. One with no `%` is
    /// left as it is.
    pub fn expand_percent_there(
        &self,
        template: &str,
    ) -> Result<String, crate::shell::expand::NonUtf8Path> {
        if !template.contains('%') {
            return Ok(template.to_string());
        }
        let split = |path: &&Path| crate::remote::far_path::split(path).map(|(_, there)| there);
        let there: Vec<PathBuf> = self.selection_paths().iter().filter_map(split).collect();
        let there: Vec<&Path> = there.iter().map(PathBuf::as_path).collect();
        crate::shell::expand_percent(template, &there, None)
    }

    /// `m<letter>`: mark the folder and the entry under the cursor. The marks'
    /// file holds text alone, and one path that isn't would keep every mark
    /// from being saved.
    pub fn set_mark(&mut self, letter: char) {
        let dir = self.cur().listing.dir.clone();
        if dir.to_str().is_none() {
            self.flash_error("can't mark this folder: its path isn't valid UTF-8");
            return;
        }
        let row = self.cur().rows.get(self.cur().cursor.index);
        let focus = row
            .map(|r| r.path.clone())
            .filter(|path| path.to_str().is_some());
        self.marks.set(letter, Mark { dir, focus });
        match self.marks.save() {
            Ok(()) => self.flash_info(format!("mark '{letter}' set")),
            Err(e) => self.flash_error(format!(
                "the mark is lost when you quit; couldn't save \
                 it: {e:#}"
            )),
        }
    }

    pub fn toggle_pick_cursor(&mut self) {
        if self.cur().view != View::Dir {
            return;
        }
        let idx = self.cur().cursor.index;
        // Lift the path out before the `cur_mut()` toggle so the `rows` read
        // borrow ends first.
        if let Some(path) = self.cur().rows.get(idx).map(|r| r.path.clone()) {
            self.cur_mut().picks.toggle(&path);
            self.cur_mut().list_generation = self.cur().list_generation.wrapping_add(1);
        }
    }

    pub fn toggle_all_picks(&mut self) {
        if self.cur().view != View::Dir {
            return;
        }
        let any_unpicked = self
            .cur()
            .rows
            .iter()
            .any(|r| !self.cur().picks.contains(&r.path));
        if any_unpicked {
            let paths: Vec<std::path::PathBuf> =
                self.cur().rows.iter().map(|r| r.path.clone()).collect();
            for path in &paths {
                self.cur_mut().picks.insert(path);
            }
        } else {
            self.cur_mut().picks.clear();
        }
        self.cur_mut().list_generation = self.cur().list_generation.wrapping_add(1);
    }

    /// Yank files into the inventory cache. Takes picks if any, else
    /// cursor item. Only regular files are accepted.
    pub fn take(&self) -> Vec<crate::app::Effect> {
        if self.cur().view != View::Dir {
            return Vec::new();
        }
        let to_take: Vec<PathBuf> = if !self.cur().picks.is_empty() {
            self.cur().picks.iter().cloned().collect()
        } else if let Some(row) = self.cur().rows.get(self.cur().cursor.index) {
            vec![row.path.clone()]
        } else {
            vec![]
        };
        if to_take.is_empty() {
            return Vec::new();
        }
        vec![crate::app::Effect::Inventory(
            crate::app::inventory_ops::InventoryOp::Yank {
                sources: to_take
                    .into_iter()
                    .map(crate::app::inventory_ops::YankSource::plain)
                    .collect(),
            },
        )]
    }

    /// Where in the inventory the item under the focused column's cursor is,
    /// by the row's id: it may have changed since, from another project, so a
    /// row number may name another item.
    pub fn inventory_cursor_index(&self) -> Option<usize> {
        let col = self.cur();
        let id = col.rows.get(col.cursor.index)?.entry_id.as_ref()?;
        self.inventory.items().position(|i| &i.id == id)
    }

    /// Remove the cursor item from inventory (move to graveyard).
    pub fn drop_cursor(&self) -> Vec<crate::app::Effect> {
        if let Some(id) = self
            .inventory_cursor_index()
            .and_then(|at| self.inventory.items().nth(at))
            .map(|i| i.id.clone())
        {
            vec![crate::app::Effect::Inventory(
                crate::app::inventory_ops::InventoryOp::Remove {
                    id,
                    show_flash: false,
                },
            )]
        } else {
            Vec::new()
        }
    }

    pub fn toggle_inventory_view(&mut self) {
        self.show_view(match self.cur().view {
            View::Dir | View::Graveyard => View::Inventory,
            View::Inventory => View::Dir,
        });
    }

    /// Show `view` in the focused column: the directory's list where it was
    /// left, any other from its top.
    pub(super) fn show_view(&mut self, view: View) {
        let col = self.cur_mut();
        if col.view == View::Dir {
            col.keep_list_place();
        }
        col.view = view;
        col.cursor = Cursor::new();
        self.drop_unshown_graveyard();
        self.rebuild_rows();
        if view == View::Dir {
            self.cur_mut().take_list_place();
        }
    }

    /// Drop the graveyard's entries once no column shows them, so a stale set
    /// can't bleed into a later open. The columns share one set.
    fn drop_unshown_graveyard(&mut self) {
        let shown = |side| self.col(side).view == View::Graveyard;
        if !self.active_sides().any(shown) {
            self.graveyard.clear();
        }
    }

    /// Open the graveyard view: load a fresh snapshot from disk
    /// and switch the visible list. Toggle on second call.
    pub fn open_graveyard_view(&mut self) {
        if matches!(self.cur().view, View::Graveyard) {
            self.show_view(View::Dir);
        } else {
            self.graveyard = crate::state::graveyard::Graveyard::load().entries;
            self.show_view(View::Graveyard);
        }
    }
}
