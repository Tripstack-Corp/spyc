//! What the columns showed as a script started (#60). It ran on what it read
//! then, so its requests are for that, though the user or an agent has moved
//! the cursor, picked, filtered or opened a folder since.
//!
//! [`AppState::show_again`] puts it back in the columns while the requests run,
//! so that each finds the script's own moves made and no other's. Nothing is
//! drawn in between. [`AppState::settle_lists`] then gives the user their
//! columns back, with what the script moved moved there too. A column that is
//! in another folder by now stays as it is.

use std::collections::HashSet;
use std::path::PathBuf;

use super::{DROPPED, Opening};
use crate::app::RowData;
use crate::app::View;
use crate::app::state::commander::ListPlace;
use crate::app::state::{AppState, Commander, Focus, GitCache, GitState, Side};
use crate::fs::Listing;
use crate::fs::listing::SortMode;
use crate::state::inventory::Inventory;
use crate::state::{Cursor, Harpoon, IgnoreMasks, Picks};
use crate::ui::list_view::{GridDims, PageSpan};

/// The focused column, and what each open one showed.
pub(in crate::app) struct ListsThen {
    focus: Side,
    /// What had the keys: some actions do nothing from the pane.
    keys: Focus,
    columns: Vec<Column>,
    /// What a put takes.
    inventory: Inventory,
}

struct Column {
    side: Side,
    list: List,
    place: Place,
}

/// The rows of a column, and what is picked and under the cursor there.
struct List {
    listing: Listing,
    rows: Vec<RowData>,
    cursor: Cursor,
    left_at: Option<ListPlace>,
    picks: Picks,
    masks: IgnoreMasks,
    temp_filter: Option<String>,
    sort: SortMode,
    reversed: bool,
    view: View,
    grid: GridDims,
    page: PageSpan,
}

/// What hangs on the folder a column is in.
struct Place {
    git: GitState,
    git_cache: GitCache,
    harpoon: Option<Harpoon>,
    pinned: HashSet<PathBuf>,
    ghosts: HashSet<String>,
}

/// The row under a cursor. Several can have one path, but not one id.
type At = Option<(PathBuf, Option<String>)>;

/// [`ListsThen`] while it is in the columns, with what they showed since.
pub(in crate::app) struct ShownAgain {
    then: ListsThen,
    /// As `then.columns`.
    began: Vec<Began>,
    /// Which column had the keyboard, and what the keys.
    focus: Side,
    keys: Focus,
    /// What was tagged in the inventory as the first request ran.
    tagged: HashSet<String>,
    /// The folders the columns were opening. A script's requests are for
    /// neither, and an agent's picks are refused while one opens.
    openings: Vec<(Side, Opening)>,
}

/// A column as the first request finds it.
struct Began {
    dir: PathBuf,
    /// The column has been in another folder since.
    apart: bool,
    at: At,
    picks: Picks,
    temp_filter: Option<String>,
    masks: (bool, bool),
    sort: (SortMode, bool),
    view: View,
    installs: u64,
}

fn at(rows: &[RowData], cursor: Cursor) -> At {
    let row = rows.get(cursor.index)?;
    Some((row.path.clone(), row.entry_id.clone()))
}

const fn on(masks: &IgnoreMasks) -> (bool, bool) {
    (masks.mask1.enabled, masks.mask2.enabled)
}

fn same_picks(a: &Picks, b: &Picks) -> bool {
    a.len() == b.len() && a.iter().all(|pick| b.contains(pick))
}

impl List {
    fn of(col: &Commander) -> Self {
        Self {
            listing: col.listing.clone(),
            rows: col.rows.clone(),
            cursor: col.cursor,
            left_at: col.list_place.clone(),
            picks: col.picks.clone(),
            masks: col.masks.clone(),
            temp_filter: col.temp_filter.clone(),
            sort: col.sort_order,
            reversed: col.sort_reversed,
            view: col.view,
            grid: col.grid_dims,
            page: col.page,
        }
    }

    const fn trade(&mut self, col: &mut Commander) {
        use std::mem::swap;
        swap(&mut self.listing, &mut col.listing);
        swap(&mut self.rows, &mut col.rows);
        swap(&mut self.cursor, &mut col.cursor);
        swap(&mut self.left_at, &mut col.list_place);
        swap(&mut self.picks, &mut col.picks);
        swap(&mut self.masks, &mut col.masks);
        swap(&mut self.temp_filter, &mut col.temp_filter);
        swap(&mut self.sort, &mut col.sort_order);
        swap(&mut self.reversed, &mut col.sort_reversed);
        swap(&mut self.view, &mut col.view);
        swap(&mut self.grid, &mut col.grid_dims);
        swap(&mut self.page, &mut col.page);
    }

    /// Whether `col` still shows it.
    fn is_in(&self, col: &Commander) -> bool {
        self.listing.dir == col.listing.dir
            && self.view == col.view
            && self.temp_filter == col.temp_filter
            && (self.sort, self.reversed) == (col.sort_order, col.sort_reversed)
            && on(&self.masks) == on(&col.masks)
            && at(&self.rows, self.cursor) == at(&col.rows, col.cursor)
            && same_picks(&self.picks, &col.picks)
            && self.rows.len() == col.rows.len()
            && (self.rows.iter().zip(&col.rows))
                .all(|(a, b)| (&a.path, a.deleted) == (&b.path, b.deleted))
    }

    fn began(&self, col: &Commander) -> Began {
        Began {
            dir: self.listing.dir.clone(),
            apart: self.listing.dir != col.listing.dir,
            at: at(&self.rows, self.cursor),
            picks: self.picks.clone(),
            temp_filter: self.temp_filter.clone(),
            masks: on(&self.masks),
            sort: (self.sort, self.reversed),
            view: self.view,
            installs: col.installs,
        }
    }
}

impl Place {
    fn of(col: &Commander) -> Self {
        let cache = &col.git_cache;
        Self {
            git: col.git.clone(),
            git_cache: GitCache {
                current_repo_root: cache.current_repo_root.clone(),
                current_gitdir: cache.current_gitdir.clone(),
                current_config_path: cache.current_config_path.clone(),
                branch: cache.branch.clone(),
                ..GitCache::default()
            },
            harpoon: col.harpoon.clone(),
            pinned: col.harpoon_filter_set.clone(),
            ghosts: col.pending_ghosts.clone(),
        }
    }

    const fn trade(&mut self, col: &mut Commander) {
        use std::mem::swap;
        swap(&mut self.git, &mut col.git);
        swap(&mut self.git_cache, &mut col.git_cache);
        swap(&mut self.harpoon, &mut col.harpoon);
        swap(&mut self.pinned, &mut col.harpoon_filter_set);
        swap(&mut self.ghosts, &mut col.pending_ghosts);
    }
}

impl AppState {
    /// What the columns show now.
    pub(in crate::app) fn lists_now(&self) -> ListsThen {
        let column = |side| {
            let col = self.col(side);
            Column {
                side,
                list: List::of(col),
                place: Place::of(col),
            }
        };
        ListsThen {
            focus: self.focused_side(),
            keys: self.active_project().focus,
            columns: self.active_sides().map(column).collect(),
            inventory: self.inventory.clone(),
        }
    }

    /// Whether the columns still show `then`, with the keyboard where it was and
    /// no folder opening.
    pub(in crate::app) fn still_shows(&self, then: &ListsThen) -> bool {
        let ids = |inventory: &Inventory| -> Vec<_> { inventory.paths().cloned().collect() };
        (then.focus, then.keys) == (self.focused_side(), self.active_project().focus)
            && self.has_the_columns_of(then)
            && (self.active_sides()).all(|side| self.col(side).opening.is_none())
            && then.inventory.picks == self.inventory.picks
            && ids(&then.inventory) == ids(&self.inventory)
            && (then.columns.iter())
                .all(|then| (self.get_col(then.side)).is_some_and(|col| then.list.is_in(col)))
    }

    /// Whether the same columns are open as in `then`.
    pub(in crate::app) fn has_the_columns_of(&self, then: &ListsThen) -> bool {
        let sides = then.columns.iter().map(|column| column.side);
        sides.eq(self.active_sides())
    }

    /// Whether the user has gone to another column than had the keyboard in
    /// `then`.
    pub(in crate::app) fn user_has_left(&self, then: &ListsThen) -> bool {
        then.focus != self.focused_side()
    }

    /// Whether the column that had the keyboard in `then` is open.
    pub(in crate::app) fn can_show(&self, then: &ListsThen) -> bool {
        self.get_col(then.focus).is_some()
    }

    /// Put `then` in the columns.
    pub(in crate::app) fn show_again(&mut self, mut then: ListsThen) -> ShownAgain {
        then.columns.retain(|c| self.get_col(c.side).is_some());
        let began = |c: &Column| c.list.began(self.col(c.side));
        let mut shown = ShownAgain {
            began: then.columns.iter().map(began).collect(),
            focus: then.focus,
            keys: self.active_project().focus,
            tagged: then.inventory.picks.clone(),
            openings: self.hide_openings(),
            then,
        };
        if matches!(shown.then.keys, Focus::FileList | Focus::Pane) {
            self.active_project_mut().focus = shown.then.keys;
        }
        std::mem::swap(&mut self.inventory, &mut shown.then.inventory);
        for n in 0..shown.began.len() {
            self.trade_column(&mut shown, n);
        }
        self.trade_focus(&mut shown);
        shown
    }

    /// Take out the folders the columns are opening.
    pub(in crate::app) fn hide_openings(&mut self) -> Vec<(Side, Opening)> {
        let mut openings = Vec::new();
        for side in self.active_sides() {
            let opening = self.col_mut(side).opening.take();
            openings.extend(opening.map(|opening| (side, opening)));
        }
        openings
    }

    fn trade_column(&mut self, shown: &mut ShownAgain, n: usize) {
        let Column { side, list, place } = &mut shown.then.columns[n];
        if self.get_col(*side).is_none() {
            return;
        }
        let col = self.col_mut(*side);
        list.trade(col);
        if shown.began[n].apart {
            place.trade(col);
        }
        col.list_generation = col.list_generation.wrapping_add(1);
    }

    fn trade_focus(&mut self, shown: &mut ShownAgain) {
        let now = self.focused_side();
        if now != shown.focus
            && let Some(split) = self.active_project_mut().vsplit.as_mut()
        {
            split.focus = std::mem::replace(&mut shown.focus, now);
        }
    }

    /// Give the user back their columns, once the last request has run, with
    /// what the script moved moved in them too. Returns what the script left,
    /// which is what one started with it goes on from.
    pub(in crate::app) fn settle_lists(&mut self, mut shown: ShownAgain) -> ListsThen {
        let focus = self.focused_side();
        self.settle_keys(&mut shown);
        self.settle_inventory(&mut shown);
        self.settle_openings(&mut shown);
        let mut left = false;
        for n in 0..shown.began.len() {
            let side = shown.then.columns[n].side;
            // The script itself took the column elsewhere, or closed it.
            if (self.get_col(side)).is_none_or(|col| col.listing.dir != shown.began[n].dir) {
                left = true;
                continue;
            }
            self.trade_column(&mut shown, n);
            if !shown.began[n].apart {
                self.move_as(side, &shown.then.columns[n].list, &shown.began[n]);
            }
        }
        // A script that went to the other column takes the user there.
        if focus == shown.then.focus {
            self.trade_focus(&mut shown);
        }
        if left {
            return self.lists_now();
        }
        shown.then.focus = focus;
        shown.then
    }

    /// The keys go where the user has them, unless the script moved them.
    fn settle_keys(&mut self, shown: &mut ShownAgain) {
        let ended = self.active_project().focus;
        if ended == shown.then.keys {
            self.active_project_mut().focus = shown.keys;
        }
        shown.then.keys = ended;
    }

    fn settle_inventory(&mut self, shown: &mut ShownAgain) {
        std::mem::swap(&mut self.inventory, &mut shown.then.inventory);
        let ended = &shown.then.inventory.picks;
        let tags = &mut self.inventory.picks;
        tags.retain(|id| ended.contains(id) || !shown.tagged.contains(id));
        tags.extend(ended.difference(&shown.tagged).cloned());
    }

    /// The folders the columns were opening go on opening, but where the script
    /// took the column to another.
    fn settle_openings(&mut self, shown: &mut ShownAgain) {
        for (side, opening) in std::mem::take(&mut shown.openings) {
            let sides = shown.then.columns.iter().map(|column| column.side);
            let began = sides.zip(&shown.began).find(|(of, _)| *of == side);
            let stays = |col: &Commander| {
                col.opening.is_none() && began.is_none_or(|(_, began)| began.dir == col.listing.dir)
            };
            if self.get_col(side).is_some_and(stays) {
                self.col_mut(side).opening = Some(opening);
            } else if opening.has_waiting() {
                self.flash_info(DROPPED);
            }
        }
    }

    /// Move in `side` what a script moved between `began` and `end`.
    fn move_as(&mut self, side: Side, end: &List, began: &Began) {
        let sort = (end.sort, end.reversed);
        let col = self.col_mut(side);
        let read = col.installs != began.installs;
        if sort != began.sort {
            (col.sort_order, col.sort_reversed) = sort;
        }
        if on(&end.masks) != began.masks {
            col.masks = end.masks.clone();
        }
        if end.temp_filter != began.temp_filter {
            col.temp_filter.clone_from(&end.temp_filter);
        }
        for pick in began.picks.iter().filter(|p| !end.picks.contains(p)) {
            col.picks.remove(pick);
        }
        let ended_at = at(&end.rows, end.cursor);
        let to = if end.view != began.view {
            col.view = end.view;
            col.cursor = end.cursor;
            col.list_place.clone_from(&end.left_at);
            ended_at
        } else if ended_at != began.at {
            ended_at
        } else {
            at(&col.rows, col.cursor)
        };
        if read {
            // It had the folder read again, so that is the newer listing.
            self.install_listing(side, end.listing.clone());
        } else if sort != began.sort {
            self.col_mut(side).listing.sort(sort.0, sort.1);
        }
        let col = self.col_mut(side);
        let picked: HashSet<_> = (end.picks.iter())
            .filter(|p| !began.picks.contains(p))
            .collect();
        // One may have gone since.
        for entry in &col.listing.entries {
            if picked.contains(&entry.path) {
                col.picks.insert(&entry.path);
            }
        }
        self.rebuild_rows_for(side);
        let col = self.col_mut(side);
        let is_there = |row: &RowData| {
            (to.as_ref()).is_some_and(|(path, id)| row.path == *path && row.entry_id == *id)
        };
        if let Some(index) = col.rows.iter().position(is_there) {
            col.cursor.index = index;
        }
    }
}
