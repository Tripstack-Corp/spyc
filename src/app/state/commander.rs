//! Per-column browser Model and its constructor.

use super::{GitCache, GitState, RowData, View};
use crate::config::Config;
use crate::fs::Listing;
use crate::state::{Cursor, IgnoreMasks, Picks};
use crate::ui::list_view::{GridDims, PageSpan};
use std::path::{Path, PathBuf};

/// One file-commander's worth of pure Model state — the per-browser fields a
/// vertical-split column owns: the directory it shows, the cursor in it, its
/// picks/masks/filter/sort, and its display rows + grid geometry.
///
/// `left` is always present; `right` is `None` until a second column is opened. The
/// pure-Model **update** path (`AppState::apply` / `dispatch_*` / cursor / selection /
/// listing) reaches the **focused** column through [`super::AppState::cur`] /
/// [`super::AppState::cur_mut`] — while `right` is `None` that always resolves to `left`.
/// Render addresses `left` / `right` explicitly (it draws both columns). (`git`/`git_cache`
/// are per-column fields below — moved off `AppState` for dual git, so `b` in a different
/// repo renders its own markers.)
pub struct Commander {
    /// The directory this browser is showing + its entries.
    pub listing: Listing,
    /// Multi-select set (keyed by path) scoped to this browser's listing.
    pub picks: Picks,
    /// File-ignore toggles (`.`/`~`), applied during `rebuild_rows`.
    pub masks: IgnoreMasks,
    /// The `:limit` / `=` filter pattern narrowing this browser's rows.
    pub temp_filter: Option<String>,
    pub sort_order: crate::fs::listing::SortMode,
    /// When true, invert the per-mode natural direction (Name/Ext
    /// ascending → descending, Size/Mtime descending → ascending).
    /// Toggled by `gs` and `:sort reverse`. Dirs-first grouping is
    /// always preserved regardless.
    pub sort_reversed: bool,
    /// Which content this browser shows: `Dir` / `Inventory` / `Graveyard`.
    pub view: View,
    /// Cursor index + viewport scroll (`view_top`) within this browser.
    pub cursor: Cursor,
    /// The rendered display rows (derived from `listing` + filter + sort).
    pub rows: Vec<RowData>,
    /// The geometry slice of this browser's last rendered grid (cols ×
    /// rows-per-col), written by render and read by cursor/page-math.
    pub grid_dims: GridDims,
    /// The cursor's page and its neighbours, as the last frame placed them:
    /// what PageDown / PageUp step to.
    pub page: PageSpan,
    /// Monotonic counter bumped whenever this browser's display row list
    /// changes. Used by App to skip redundant `build_rows()` calls.
    pub list_generation: u64,
    /// Monotonic counter bumped only when the row count, order, or display
    /// widths change (listing / sort / filter / view rebuilds). Metadata-only
    /// updates such as picks or git markers leave this unchanged so cached
    /// page breaks (`Pages`) and column widths (`Grid`) stay valid.
    pub geometry_generation: u64,
    /// Monotonic counter bumped when `picks` changes. Lets the render settle
    /// update `Row::picked` in place without rebuilding all `Row`s or
    /// invalidating page geometry.
    pub picks_generation: u64,
    /// Which rows' pick markers need refreshing in `ViewState::cached_rows`.
    /// Lets `settle_list_grid` update a single toggled row in O(1) without
    /// rebuilding every `Row` or invalidating cached page geometry.
    pub pick_dirty: PickDirty,
    /// Per-column git display pair (branch + per-file markers) for THIS
    /// browser's repo/worktree. Per-column so `b` in a different worktree
    /// shows its own markers, not `a`'s. (Moved off `AppState` for dual git.)
    pub git: GitState,
    /// Per-column git cache + worker plumbing (repo root/gitdir, status cache,
    /// the per-column generation gate, the worker outbox). Per-column so two
    /// columns in different repos can't collide on a single generation.
    pub git_cache: GitCache,
    /// This column's harpoon list — pinned per-**worktree** file pointers
    /// (`None` outside a repo with no `PROJECT_HOME`). Per-column so `b` in a
    /// separate worktree gets its own bookmarks: harpoon stores absolute paths,
    /// so a shared list would jump `b` into `a`'s copy (wrong worktree/branch).
    /// Keyed by [`super::AppState::harpoon_root`]; `App::reconcile_harpoon` swaps it
    /// when that root shifts.
    pub harpoon: Option<crate::state::Harpoon>,
    /// Snapshot of [`Self::harpoon`]'s ancestor-set (slot paths plus every
    /// parent directory of every slot). Refreshed whenever the list mutates so
    /// `apply_temp_filter` (`=h`) stays pure-domain. Empty when `harpoon` is
    /// `None`.
    pub harpoon_filter_set: std::collections::HashSet<PathBuf>,
    /// Bare basenames the user just removed (`R`) that aren't git-untracked,
    /// held as optimistic struck-through ghosts until the authoritative
    /// off-thread `git status` lands. Without this the row vanishes on the sync
    /// post-unlink `refresh_listing` (git markers are async, so no `is_deleted()`
    /// ghost yet) and only reappears as a ghost when the worker result arrives —
    /// a visible list "bounce". `build_dir_rows` unions these into its ghost set;
    /// `apply_git_worker_result` clears them once git is authoritative (a tracked
    /// deletion is then a real ghost, an untracked/ignored one simply gone).
    /// Dir-scoped — cleared on chdir.
    pub pending_ghosts: std::collections::HashSet<String>,
    /// The file a restore put the cursor on, which each rebuild puts it back
    /// on until the column's first git walk lands (`AppState::keep_restored_cursor`).
    pub restored_cursor: Option<RestoredCursor>,
    /// Its folder hasn't been read yet: `listing` only names it.
    pub unread: bool,
    /// Its folder was read before the watcher listened there, and hasn't been
    /// looked at since (`App::settle_unwatched`).
    pub unwatched: bool,
    /// The watcher told of a change in its tree, and no refresh has begun
    /// since (`App::reread_heard`).
    pub heard: bool,
    /// How many listings it has been given.
    pub installs: u64,
    /// The folder this column is on its way to (#60).
    pub(in crate::app) opening: Option<super::folder::Opening>,
}

/// Tracks whether `ViewState::cached_rows` needs its `picked` flags synced.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum PickDirty {
    #[default]
    Clean,
    One(usize),
    All,
}

impl PickDirty {
    /// Record a single-row pick toggle at `idx`.
    pub const fn mark_one(&mut self, idx: usize) {
        *self = match *self {
            Self::Clean => Self::One(idx),
            Self::One(prev) if prev == idx => Self::One(idx),
            Self::One(_) | Self::All => Self::All,
        };
    }
}

/// A restored cursor's file: its name in `dir`, and the row the cursor was
/// left on, so a cursor the user has moved since is theirs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RestoredCursor {
    pub dir: PathBuf,
    pub name: std::ffi::OsString,
    pub at: usize,
}

impl Commander {
    /// The file-ignore toggles a column starts with under `config`.
    pub fn masks_for(config: &Config) -> IgnoreMasks {
        let mut masks = IgnoreMasks::default();
        masks.apply_config(&config.ignore_masks);
        masks
    }

    /// A column in `dir`, which a worker is still to read.
    pub fn unread_at(dir: &Path, config: &Config) -> Self {
        Self {
            unread: true,
            ..Self::showing(Listing::empty(dir.to_path_buf()), config)
        }
    }

    /// Whether a list with no rows is a folder's that holds nothing: one still
    /// to be read, or that can't be, isn't known to.
    pub fn lists_a_read_folder(&self) -> bool {
        self.view == View::Dir && !self.unread
    }

    /// A column that shows `listing`, with nothing else about it known.
    pub fn showing(listing: Listing, config: &Config) -> Self {
        let sort_order = crate::fs::listing::SortMode::Name;
        let masks = Self::masks_for(config);
        Self {
            listing,
            picks: Picks::new(),
            masks,
            temp_filter: None,
            sort_order,
            sort_reversed: false,
            view: View::Dir,
            cursor: Cursor::new(),
            rows: Vec::new(),
            grid_dims: GridDims::new(1, 1),
            page: PageSpan::default(),
            list_generation: 0,
            geometry_generation: 0,
            picks_generation: 0,
            pick_dirty: PickDirty::Clean,
            git: GitState::default(),
            git_cache: GitCache::default(),
            // Populated by `App::reconcile_harpoon` once this column's repo
            // root / PROJECT_HOME is known (a fresh commander has no root yet).
            harpoon: None,
            harpoon_filter_set: std::collections::HashSet::new(),
            pending_ghosts: std::collections::HashSet::new(),
            restored_cursor: None,
            unread: false,
            unwatched: false,
            heard: false,
            installs: 0,
            opening: None,
        }
    }
}
