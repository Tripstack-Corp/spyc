//! The worktree picker (`W l`): every worktree of the focused column's repo,
//! the main one first and then the one updated last, each with when that was
//! ([`crate::git::last_updated`]).
//!
//! The list opens on what the repository itself holds: each worktree's
//! branch, commit and path. No worktree's folder is looked at for it. Dating a
//! tree walks it, so [`Dating`] does that on a few threads and each time lands
//! in its row.
//!
//! Once drawn no row, number or column moves but by [`SORT_KEY`], so a number
//! read off the list opens the tree it was read for. So the list is held back
//! for [`WAIT`] at most ([`Coming`]): with every time in it is drawn in the true
//! order, else in the order of what is known, a tree with no time yet placed by
//! its git records and by the time the last list found. What the user types at
//! the files meanwhile is for the list ([`App::held_for_worktrees`]).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use crossterm::event::{Event, KeyCode};

use crate::git::dating::{Dating, Said, Tree, Wanted};
use crate::git::worktree::Worktree;
use crate::ui::pager::column_names::ColumnNames;
use crate::ui::pager::list_help::WORKTREE_NAMES;
use crate::ui::pager::list_keys::ListKeys;
use crate::ui::pager::{self, PagerView, PickerKind};
use crate::ui::{display_pad_right, display_truncate, display_width};

use super::landing::{Landing, spawn_worker};
use super::route::InputSink;
use super::scheduler::Deadline;
use super::state::folder::TypedAhead;
use super::state::{ProjectId, Side};
use super::view_state::ProjectView;
use super::{App, RunCtx, Wake};

const TITLE: &str = "git worktrees";

/// [`TITLE`] of a list whose rows aren't in the order of their times.
const TITLE_UNSORTED: &str = "git worktrees, not by time";

/// The key that puts the rows in the order of their times.
pub(super) const SORT_KEY: char = 's';

/// How long after `W l` its list may wait for its times.
const WAIT: Duration = Duration::from_millis(150);

/// The longest branch name a row shows whole; a longer one is cut to it with `…`.
const BRANCH_MAX: usize = 40;

/// How wide [`updated_label`] is, kept from the start so that a time that
/// lands moves no column.
const UPDATED_WIDTH: usize = "2026-11-14 17:50  12m ago".len();

/// What one read of the worktrees found for a `W l`.
pub(super) struct WorktreeRows {
    /// Which `W l` it is for (`RowReads::seq`).
    seq: u64,
    /// The project and directory it was asked in.
    project: ProjectId,
    dir: PathBuf,
    found: Result<Found, String>,
}

/// The worktrees as the repository has them.
struct Found {
    /// In [`crate::git::worktree::list`]'s order.
    rows: Vec<Row>,
    /// When they were read, which every row's age counts from, and where.
    now: SystemTime,
    tz: jiff::tz::TimeZone,
}

/// What a walk has to say to the `W l` it is for.
pub(super) struct WorktreeTime {
    seq: u64,
    project: ProjectId,
    said: Said,
}

/// The reads `W l` has started.
#[derive(Default)]
pub(super) struct RowReads {
    /// Where they land. Drained by [`App::apply_worktree_rows`], which keeps
    /// only `seq`'s.
    pub(super) results: Landing<WorktreeRows>,
    /// Where the times of the lists open land, drained with them.
    pub(super) times: Landing<WorktreeTime>,
    /// The `W l` pressed last; rows read for any other are stale.
    seq: u64,
    dating: Dating,
    /// The list to be drawn, from its `W l` on.
    coming: Option<Coming>,
}

/// A `W l`'s list that isn't drawn yet.
struct Coming {
    project: ProjectId,
    side: Side,
    /// The directory it was asked in.
    dir: PathBuf,
    asked: Instant,
    /// Its rows, once they are read.
    list: Option<WorktreeList>,
    /// The keys and pastes typed at the files since, oldest first.
    typed: Vec<Event>,
    /// The prompt row says that it is still read.
    shown: bool,
}

/// When a row's worktree was last updated, as far as is known.
#[derive(Clone, Copy)]
enum Updated {
    /// Its walk hasn't ended.
    Awaited,
    /// Its walk couldn't be made.
    Unknown,
    /// `None` for a worktree with no directory.
    Known(Option<SystemTime>),
}

struct Row {
    wt: Worktree,
    /// When git last wrote its records, never later than when it was updated.
    records: Option<SystemTime>,
    /// When the last list found it was updated: a guess, never shown.
    before: Option<SystemTime>,
    updated: Updated,
}

impl Row {
    fn read(wt: Worktree) -> Self {
        Self {
            records: crate::git::last_updated::records_updated(&wt.git_dir),
            before: None,
            updated: Updated::Awaited,
            wt,
        }
    }

    /// The time the list orders it by: its own, or the best guess at it.
    fn newest(&self) -> Option<SystemTime> {
        match self.updated {
            Updated::Known(at) => at,
            Updated::Awaited | Updated::Unknown => self.records.max(self.before),
        }
    }

    /// Whether `self`, listed above `below`, belongs under it for sure: its
    /// time is known, and `below` has a later one or later git records.
    fn belongs_under(&self, below: &Self) -> bool {
        let Updated::Known(at) = self.updated else {
            return false;
        };
        let at_least = match below.updated {
            Updated::Known(at) => at,
            Updated::Awaited | Updated::Unknown => below.records,
        };
        at_least > at
    }
}

/// When each worktree a project listed was updated, by its git dir, as its
/// last walk found: where the next list puts it until it is walked again.
#[derive(Default)]
pub(super) struct LastTimes(HashMap<PathBuf, SystemTime>);

impl LastTimes {
    /// Give `rows`, all the worktrees of one repository, the times found last,
    /// and forget those of its worktrees that are gone.
    fn guess(&mut self, rows: &mut [Row]) {
        let Some(common_dir) = rows.first().map(|row| row.wt.git_dir.clone()) else {
            return;
        };
        for row in &mut *rows {
            row.before = self.0.get(&row.wt.git_dir).copied();
        }
        let linked = common_dir.join("worktrees");
        self.0.retain(|git_dir, _| {
            git_dir.parent() != Some(&linked) || rows.iter().any(|row| row.wt.git_dir == *git_dir)
        });
    }

    fn note(&mut self, said: &Said) {
        if let Said::Updated(git_dir, at) = said {
            match at {
                Some(at) => self.0.insert(git_dir.clone(), *at),
                None => self.0.remove(git_dir),
            };
        }
    }
}

/// What a list was given that was typed before it was drawn.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Ahead {
    Nothing,
    /// It is being given it.
    Keys,
    /// The last of it began a number that hasn't ended.
    Number,
    /// It would have opened a row nobody had seen, and what followed is dropped.
    Refused,
}

/// An open `W l`'s rows, which its pager shows and picks from.
pub(super) struct WorktreeList {
    seq: u64,
    /// The directory it was asked in.
    dir: PathBuf,
    /// In the order they are numbered.
    rows: Vec<Row>,
    now: SystemTime,
    tz: jiff::tz::TimeZone,
    /// Every time is in, or waits on a disk that doesn't answer.
    settled: bool,
    ahead: Ahead,
    /// Its walks, which end with it.
    dating: Option<Wanted>,
}

impl WorktreeList {
    fn new(seq: u64, dir: PathBuf, found: Found, last: &mut LastTimes) -> Self {
        let Found { mut rows, now, tz } = found;
        last.guess(&mut rows);
        // A bare repo's entry, git's first, has no working tree to date.
        if let Some(bare) = rows.first_mut().filter(|row| !row.wt.primary) {
            bare.updated = Updated::Known(None);
        }
        main_then_newest(&mut rows);
        Self {
            seq,
            dir,
            rows,
            now,
            tz,
            settled: false,
            ahead: Ahead::Nothing,
            dating: None,
        }
    }

    pub(super) const fn len(&self) -> usize {
        self.rows.len()
    }

    /// The folder of row `idx`, counted from 0.
    pub(super) fn path(&self, idx: usize) -> Option<&Path> {
        self.rows.get(idx).map(|row| row.wt.path.as_path())
    }

    /// The row of the worktree whose git dir is `git_dir`.
    fn position(&self, git_dir: &Path) -> Option<usize> {
        self.rows.iter().position(|row| row.wt.git_dir == git_dir)
    }

    /// Whether every walk has ended.
    fn is_whole(&self) -> bool {
        let awaited = |row: &Row| matches!(row.updated, Updated::Awaited);
        !self.rows.iter().any(awaited)
    }

    /// Whether some row is above one it belongs under.
    fn is_out_of_order(&self) -> bool {
        let linked = self.rows.get(1..).unwrap_or_default();
        let mut each = linked.iter().enumerate();
        each.any(|(i, row)| linked[i + 1..].iter().any(|below| row.belongs_under(below)))
    }

    /// Whether the rows are known to be in the order of their times.
    fn is_sure(&self) -> bool {
        let linked = self.rows.get(1..).unwrap_or_default();
        let known = |row: &Row| matches!(row.updated, Updated::Known(_));
        linked.iter().all(known) && !self.is_out_of_order()
    }

    /// Put the rows in the order of their times, as far as they are known.
    fn sort(&mut self) {
        main_then_newest(&mut self.rows);
    }

    /// Whether `Enter` may not open a row: it, or the number it ends, was typed
    /// before the list was drawn, for an order that isn't sure to be the one it has. What is typed
    /// after it is then for a folder that doesn't open.
    pub(super) fn refuses_a_pick(&mut self) -> bool {
        let blind = matches!(self.ahead, Ahead::Keys | Ahead::Number);
        let refused = blind && !self.is_sure();
        if refused {
            self.ahead = Ahead::Refused;
        }
        refused
    }

    /// The trees to walk, from the top.
    fn trees(&self) -> Vec<Tree> {
        let awaited = |row: &&Row| matches!(row.updated, Updated::Awaited);
        let awaited = self.rows.iter().filter(awaited);
        awaited
            .map(|row| Tree {
                path: row.wt.path.clone(),
                git_dir: row.wt.git_dir.clone(),
            })
            .collect()
    }

    /// Take in what a walk said.
    fn hear(&mut self, said: Said) {
        let (git_dir, updated) = match said {
            Said::Updated(git_dir, at) => (git_dir, Updated::Known(at)),
            Said::Stopped(git_dir) => (git_dir, Updated::Unknown),
            Said::Settled => {
                self.settled = true;
                return;
            }
        };
        if let Some(at) = self.position(&git_dir) {
            self.rows[at].updated = updated;
        }
    }

    /// Its rows, and the names of their columns.
    fn lines(&self) -> (Vec<String>, ColumnNames) {
        let labels: Vec<String> = self
            .rows
            .iter()
            .map(|row| match row.updated {
                Updated::Awaited => "…".to_owned(),
                Updated::Unknown => "?".to_owned(),
                Updated::Known(at) => updated_label(at, self.now, &self.tz),
            })
            .collect();
        let entries: Vec<(&Worktree, &str)> = self
            .rows
            .iter()
            .zip(&labels)
            .map(|(row, label)| (&row.wt, label.as_str()))
            .collect();
        let names = Widths::of(&entries).names();
        (worktree_rows(&entries, &self.dir), names)
    }

    /// Its title and its keys. That the rows are out of order waits for the times
    /// that will come, so that one [`SORT_KEY`] puts them right.
    fn title_and_keys(&self) -> (&'static str, ListKeys) {
        if self.settled && self.is_out_of_order() {
            (TITLE_UNSORTED, ListKeys::WORKTREES_UNSORTED)
        } else {
            (TITLE, ListKeys::WORKTREES)
        }
    }

    /// Show what is known now in `view`, the list's own pager, each row where
    /// it is.
    fn show_in(&self, view: &mut PagerView) {
        let (title, keys) = self.title_and_keys();
        title.clone_into(&mut view.title);
        view.list_keys = Some(keys);
        let (lines, names) = self.lines();
        view.lines = PagerView::new_plain(TITLE, lines).lines;
        view.column_names = Some(names);
        view.find_matches_again();
    }

    /// Sort the rows in `view`, the list's own pager, the cursor going with its
    /// tree.
    fn sort_in(&mut self, view: &mut PagerView, viewport: u16) {
        let cursor = view.picker_cursor.unwrap_or(0);
        let on = self.rows.get(cursor).map(|row| row.wt.git_dir.clone());
        self.sort();
        if let Some(now_at) = on.and_then(|git_dir| self.position(&git_dir)) {
            view.picker_move(now_at.cast_signed() - cursor.cast_signed(), viewport);
        }
        self.show_in(view);
    }
}

/// Order `rows`, as [`crate::git::worktree::list`] gives them, the way the
/// picker lists them: git's first entry stays first, the main worktree (or a
/// bare repo's own), the source the rest branch from; then the one updated
/// last, a tree with no time last.
fn main_then_newest(rows: &mut [Row]) {
    if let Some((_, linked)) = rows.split_first_mut() {
        linked.sort_by_key(|row| std::cmp::Reverse(row.newest()));
    }
}

/// The `W l` list's own pager in `project`, wherever it is kept: in view,
/// under the help or in the buffer history.
fn pager_of_the_list(project: &mut ProjectView) -> Option<&mut PagerView> {
    let is_list = |view: &PagerView| view.picker == Some(PickerKind::Worktrees);
    let shown = project.pager.as_mut().and_then(|view| {
        if is_list(view) {
            Some(view)
        } else {
            view.covered.as_deref_mut().filter(|view| is_list(view))
        }
    });
    shown.or_else(|| project.pager_history.iter_mut().find(|view| is_list(view)))
}

/// The widths the list pads its columns to, so each starts in one column on
/// every row.
#[derive(Default)]
struct Widths {
    number: usize,
    branch: usize,
    head: usize,
    updated: usize,
}

impl Widths {
    /// The widest of each column over `entries` and its name, a branch counted as far as
    /// [`BRANCH_MAX`].
    fn of(entries: &[(&Worktree, &str)]) -> Self {
        let widest =
            |width: fn(&(&Worktree, &str)) -> usize| entries.iter().map(width).max().unwrap_or(0);
        let [branch, head, ..] = WORKTREE_NAMES.map(str::len);
        Self {
            number: entries.len().to_string().len() + 2,
            branch: widest(|(wt, _)| display_width(&cut(&wt.branch, BRANCH_MAX))).max(branch),
            head: widest(|(wt, _)| wt.head.chars().count()).max(head),
            updated: widest(|(_, updated)| updated.chars().count()).max(UPDATED_WIDTH),
        }
    }

    /// The names of the columns, each two after the one before.
    fn names(&self) -> ColumnNames {
        let widths = [self.branch + 2, self.head + 2, self.updated + 2, 1];
        ColumnNames::of(self.number + 4, WORKTREE_NAMES.into_iter().zip(widths))
    }
}

/// `text` whole when it takes at most `max` columns, else its start and `…`, `max` at
/// most in all.
fn cut(text: &str, max: usize) -> String {
    if display_width(text) <= max {
        return text.to_owned();
    }
    format!("{}…", display_truncate(text, max.saturating_sub(1)))
}

/// The list's rows for `entries`, each worktree with its updated label, in
/// columns that line up.
fn worktree_rows(entries: &[(&Worktree, &str)], cur_dir: &Path) -> Vec<String> {
    let widths = Widths::of(entries);
    entries
        .iter()
        .enumerate()
        .map(|(i, (wt, updated))| worktree_row(i, wt, updated, cur_dir, &widths))
        .collect()
}

/// When a tree was updated, local time then how long ago:
/// `2026-11-14 17:50   12m ago`, or `—` for a tree with no time.
fn updated_label(at: Option<SystemTime>, now: SystemTime, tz: &jiff::tz::TimeZone) -> String {
    let Some(at) = at else {
        return "—".to_owned();
    };
    let local = jiff::Timestamp::try_from(at).map_or_else(
        |_| String::new(),
        |ts| {
            ts.to_zoned_datetime(tz.clone())
                .strftime("%Y-%m-%d %H:%M")
                .to_string()
        },
    );
    let secs = now.duration_since(at).unwrap_or_default().as_secs();
    let ago = match secs {
        0..60 => "<1m".to_owned(),
        60..3_600 => format!("{}m", secs / 60),
        3_600..86_400 => format!("{}h", secs / 3_600),
        86_400..86_400_000 => format!("{}d", secs / 86_400),
        // A day count past 999 would push the column over as it lands.
        _ => format!("{}y", secs / 31_557_600),
    };
    format!("{local} {ago:>4} ago")
}

/// One `W l` picker row: `[n]  branch  head  updated  path`, each padded to
/// `widths` (the number and the updated label to the right), marked
/// ` (main worktree)` for the repo's main checkout and ` ← current` for the
/// one the focused column sits in. The branch column names whatever is
/// checked out there, so without the main marker a main worktree holding a
/// feature branch reads exactly like a linked one — and then "where do I
/// switch back to?" has no answer on screen.
///
/// The path is tilde-collapsed like every other user-facing path display; the
/// switch target comes from the row's [`Worktree`], which keeps the real
/// absolute path, so shortening the label can't misdirect a jump.
fn worktree_row(i: usize, wt: &Worktree, updated: &str, cur_dir: &Path, widths: &Widths) -> String {
    let number = format!("[{}]", i + 1);
    format!(
        "  {number:>nw$}  {}  {:<hw$}  {updated:>uw$}  {}{}{}",
        display_pad_right(&cut(&wt.branch, BRANCH_MAX), widths.branch),
        wt.head,
        crate::paths::display_tilde(&wt.path),
        if wt.primary { " (main worktree)" } else { "" },
        if wt.path == cur_dir {
            " ← current"
        } else {
            ""
        },
        nw = widths.number,
        hw = widths.head,
        uw = widths.updated,
    )
}

impl App {
    /// W l — read the focused column's worktrees on a worker; the picker opens
    /// when they are dated, or [`WAIT`] after ([`App::settle_worktrees`]). A
    /// `W l` since supersedes one still being read.
    pub fn worktree_list(&mut self) {
        let dir = self.state.cur().listing.dir.clone();
        let seq = self.expect_worktrees(dir.clone());
        let project = self.state.active;
        let results = self
            .runtime
            .pickers
            .worktree_rows
            .results
            .sender(self.runtime.pane_wake_tx.clone(), Wake::WorktreeRows);
        let cooking = self.start_cooking();
        let asked = dir.clone();
        let work = move || {
            let _cooking = cooking;
            let found = crate::git::worktree::list(&dir)
                .map(|worktrees| Found {
                    rows: worktrees.into_iter().map(Row::read).collect(),
                    now: SystemTime::now(),
                    tz: jiff::tz::TimeZone::system(),
                })
                .ok_or_else(|| "not in a git repository (or no worktrees)".to_string());
            WorktreeRows {
                seq,
                project,
                dir,
                found,
            }
        };
        spawn_worker(results, work, move |why| WorktreeRows {
            seq,
            project,
            dir: asked,
            found: Err(format!("W l: {why}")),
        });
    }

    /// Expect the list of a `W l` in `dir`, where the focused column is, and
    /// return its number.
    fn expect_worktrees(&mut self, dir: PathBuf) -> u64 {
        let coming = Coming {
            project: self.state.active,
            side: self.state.focused_side(),
            dir,
            asked: Instant::now(),
            list: None,
            typed: Vec::new(),
            shown: false,
        };
        let reads = &mut self.runtime.pickers.worktree_rows;
        reads.seq += 1;
        reads.coming = Some(coming);
        reads.seq
    }

    /// Have the rows read for the `W l` pressed last dated, put the times that
    /// landed in the rows they are for, and draw the list once it is whole.
    /// Drained every pre-recv scan. Returns whether the frame changed.
    pub(crate) fn apply_worktree_rows(&mut self) -> bool {
        let said = self.date_worktree_rows();
        let changed = self.apply_worktree_times() | said;
        let coming = self.runtime.pickers.worktree_rows.coming.as_ref();
        let whole = coming
            .and_then(|c| c.list.as_ref())
            .is_some_and(WorktreeList::is_whole);
        (whole && self.draw_coming_list()) | changed
    }

    /// Draw the list whose wait is over by `now`, or say that it is still read,
    /// and wake for that.
    pub(super) fn settle_worktrees(&mut self, now: Instant, ctx: &mut RunCtx) {
        match self.worktrees_due() {
            Some(due) if now < due => {
                ctx.scheduler.arm(Deadline::WorktreeList, due);
                return;
            }
            Some(_) if self.end_worktrees_wait() => ctx.draw.mark(3),
            _ => {}
        }
        ctx.scheduler.disarm(Deadline::WorktreeList);
    }

    /// When the list to come waits no longer, or is said to be still read.
    fn worktrees_due(&self) -> Option<Instant> {
        let coming = self.runtime.pickers.worktree_rows.coming.as_ref()?;
        (coming.list.is_some() || !coming.shown).then(|| coming.asked + WAIT)
    }

    /// The list to come has waited for [`WAIT`]: draw it as far as it is known,
    /// or say that it is still read. Returns whether the frame changed.
    pub(super) fn end_worktrees_wait(&mut self) -> bool {
        let Some(coming) = self.runtime.pickers.worktree_rows.coming.as_mut() else {
            return false;
        };
        if coming.list.is_some() {
            return self.draw_coming_list();
        }
        !std::mem::replace(&mut coming.shown, true)
    }

    /// The prompt row's line for a repository slow to say its worktrees.
    pub(super) fn worktrees_notice(&self) -> Option<String> {
        let coming = self.runtime.pickers.worktree_rows.coming.as_ref()?;
        let here = coming.shown && coming.project == self.state.active;
        here.then(|| "reading the worktrees (Esc gives up)".to_owned())
    }

    /// Whether the user is where the list to come was asked for.
    fn is_where_asked(&self, coming: &Coming) -> bool {
        coming.project == self.state.active
            && coming.side == self.state.focused_side()
            && coming.dir == self.state.cur().listing.dir
    }

    /// Hold a key or paste typed at the files while a `W l`'s list is on its
    /// way: it is for the list. `Esc` gives the list up. A chord with `^a`
    /// isn't the files', so it goes on.
    pub(super) fn held_for_worktrees(&mut self, event: &Event) -> bool {
        let coming = self.runtime.pickers.worktree_rows.coming.as_ref();
        if !coming.is_some_and(|coming| self.is_where_asked(coming)) {
            return false;
        }
        if let Event::Key(key) = event {
            let chord = self.state.resolver.is_pending();
            if super::util::is_spyc_meta_when_pane_focused(*key, chord, true) {
                return false;
            }
            if key.code == KeyCode::Esc && key.modifiers.is_empty() {
                self.runtime.pickers.worktree_rows.coming = None;
                self.state.flash_info("W l: cancelled");
                return true;
            }
        }
        if let Some(coming) = self.runtime.pickers.worktree_rows.coming.as_mut() {
            coming.typed.push(event.clone());
        }
        true
    }

    /// Take the rows read for the `W l` pressed last, while the user is where
    /// it was asked, and have its trees dated. Returns whether the frame
    /// changed.
    fn date_worktree_rows(&mut self) -> bool {
        let landed = self.runtime.pickers.worktree_rows.results.drain();
        let latest = self.runtime.pickers.worktree_rows.seq;
        let Some(read) = landed.into_iter().find(|read| read.seq == latest) else {
            return false;
        };
        // Given up, or another project's `W l`, whose column isn't in view to
        // say anything.
        let Some(mut coming) = self.runtime.pickers.worktree_rows.coming.take() else {
            return false;
        };
        if read.project != self.state.active {
            return false;
        }
        if read.dir != self.state.cur().listing.dir {
            self.say_column_moved();
            return true;
        }
        let found = match read.found {
            Ok(found) => found,
            Err(why) => {
                self.state.flash_error(why);
                return true;
            }
        };
        let last = &mut self.view.project_mut().worktree_times;
        let mut list = WorktreeList::new(read.seq, read.dir, found, last);
        let refused = self.date_trees(&mut list);
        coming.list = Some(list);
        self.runtime.pickers.worktree_rows.coming = Some(coming);
        refused
    }

    /// Have `list`'s trees dated, in the project in view. Whether it is said
    /// that none can be.
    fn date_trees(&mut self, list: &mut WorktreeList) -> bool {
        let (seq, project) = (list.seq, self.state.active);
        let reads = &self.runtime.pickers.worktree_rows;
        let times = reads
            .times
            .sender(self.runtime.pane_wake_tx.clone(), Wake::WorktreeRows);
        let say = move |said| {
            let _ = times.send(WorktreeTime { seq, project, said });
        };
        // git's first entry is the repository's own.
        let repo = list.rows.first().map(|row| row.wt.git_dir.clone());
        match reads
            .dating
            .start(repo.unwrap_or_default(), list.trees(), say)
        {
            Ok(dating) => {
                list.dating = Some(dating);
                false
            }
            Err(e) => {
                for row in &mut list.rows {
                    if matches!(row.updated, Updated::Awaited) {
                        row.updated = Updated::Unknown;
                    }
                }
                let why = crate::threads::refused(&e);
                self.state
                    .flash_error(format!("W l: no worktree is dated: {why}"));
                true
            }
        }
    }

    fn say_column_moved(&mut self) {
        self.state
            .flash_info("W l: the column moved; press W l again");
    }

    /// Open the picker on the list to come, if the user is where it was asked,
    /// and give it what they typed since. Returns whether the frame changed.
    fn draw_coming_list(&mut self) -> bool {
        let Some(mut coming) = self.runtime.pickers.worktree_rows.coming.take() else {
            return false;
        };
        let Some(mut list) = coming.list.take() else {
            return false;
        };
        if coming.project != self.state.active {
            return false;
        }
        if !self.is_where_asked(&coming) {
            self.say_column_moved();
            return true;
        }
        if !coming.typed.is_empty() {
            list.ahead = Ahead::Keys;
        }
        self.open_worktree_list(list);
        if !coming.typed.is_empty() {
            self.state.folders.typed_ahead = Some(TypedAhead {
                project: coming.project,
                side: coming.side,
                dir: coming.dir,
                events: coming.typed,
                to: InputSink::PagerKey,
                after_a_chord: false,
                after_a_removal: false,
            });
        }
        true
    }

    /// Open the picker on `list` in the project in view.
    fn open_worktree_list(&mut self, mut list: WorktreeList) {
        self.clear_pending_pickers();
        list.sort();
        // The cursor starts on the worktree the focused column is in, so the
        // highlight reflects "where I am", else on the first row.
        let here = |row: &Row| row.wt.path == list.dir;
        let start = list.rows.iter().position(here).unwrap_or(0);
        let (lines, names) = list.lines();
        let mut view = PagerView::new_plain(TITLE, lines);
        view.column_names = Some(names);
        view.list_keys = Some(ListKeys::WORKTREES);
        // A highlighted picker row (j/k move it, Enter switches to it); `/`
        // search syncs the cursor to its match (see
        // `handle_pager_search_typing`). Mirrors the jump-history popup.
        view.picker_cursor = Some(start);
        view.picker = Some(pager::PickerKind::Worktrees);
        view.no_history = true;
        view.show_line_numbers = false;
        view.wrap = false;
        self.set_pager(view);
        self.view.project_mut().worktree_list = Some(list);
        // Down the list, the cursor's row may be past the first screen.
        let viewport = self.pager_viewport();
        if let Some(view) = &mut self.view.project_mut().pager {
            view.picker_move(0, viewport);
        }
    }

    /// Put the times that landed in the rows they are for. A list whose pager
    /// has gone is dropped, and its walks with it. Returns whether the frame
    /// changed.
    fn apply_worktree_times(&mut self) -> bool {
        let mut told = Vec::new();
        for time in self.runtime.pickers.worktree_rows.times.drain() {
            let Some(project) = self.view.project_by_id_mut(time.project) else {
                continue;
            };
            project.worktree_times.note(&time.said);
            let coming = self.runtime.pickers.worktree_rows.coming.as_mut();
            let coming = coming.and_then(|coming| coming.list.as_mut());
            if let Some(list) = coming.filter(|list| list.seq == time.seq) {
                list.hear(time.said);
                continue;
            }
            // A list since closed, or replaced by a later `W l`'s, hears none.
            let open = project.worktree_list.as_mut();
            if let Some(list) = open.filter(|list| list.seq == time.seq) {
                list.hear(time.said);
                told.push(time.project);
            }
        }
        told.dedup();
        for id in &told {
            let Some(project) = self.view.project_by_id_mut(*id) else {
                continue;
            };
            let Some(list) = project.worktree_list.take() else {
                continue;
            };
            if let Some(view) = pager_of_the_list(project) {
                list.show_in(view);
                project.worktree_list = Some(list);
            }
        }
        told.contains(&self.state.active) && self.picker_in_view(PickerKind::Worktrees)
    }

    /// [`SORT_KEY`] in the list in view.
    pub(super) fn sort_worktrees(&mut self) {
        let viewport = self.pager_viewport();
        let project = self.view.project_mut();
        let Some(mut list) = project.worktree_list.take() else {
            return;
        };
        if let Some(view) = pager_of_the_list(project) {
            list.sort_in(view, viewport);
        }
        project.worktree_list = Some(list);
    }

    /// What was typed before the list was drawn has been given to it.
    pub(super) fn worktrees_have_been_typed_at(&mut self) {
        let project = self.view.project_mut();
        let number = pager_of_the_list(project).is_some_and(|view| view.jump_buf.is_some());
        if let Some(list) = &mut project.worktree_list {
            list.ahead = if number && list.ahead == Ahead::Keys {
                Ahead::Number
            } else {
                Ahead::Nothing
            };
        }
    }

    /// A key came to the list with no number under way: one typed ahead ended.
    pub(super) fn no_number_ahead(&mut self) {
        let list = self.view.project_mut().worktree_list.as_mut();
        if let Some(list) = list.filter(|list| list.ahead == Ahead::Number) {
            list.ahead = Ahead::Nothing;
        }
    }

    /// Whether the list refused a key typed ahead, so that the rest is dropped.
    pub(super) fn worktrees_refused(&self) -> bool {
        let list = self.view.project().worktree_list.as_ref();
        list.is_some_and(|list| list.ahead == Ahead::Refused)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    /// Worktrees read for a `W l` land after the column has moved: the
    /// picker isn't opened for a place the user has left, and the user is
    /// told, never left with nothing.
    #[test]
    fn rows_for_a_column_that_moved_say_so() {
        let tmp = tempfile::tempdir().unwrap();
        crate::state::with_state_root(&tmp.path().join("state"), || {
            let dir = std::fs::canonicalize(tmp.path()).unwrap();
            std::fs::create_dir(dir.join("elsewhere")).unwrap();
            let mut app = App::test_app(dir.clone());
            let rows = WorktreeRows {
                seq: app.expect_worktrees(dir.clone()),
                project: app.state.active,
                dir: dir.clone(),
                found: Ok(found(vec![wt(&dir.display().to_string(), "main", true)])),
            };
            app.state
                .chdir_side(super::super::state::Side::Left, &dir.join("elsewhere"))
                .unwrap();
            let tx = app
                .runtime
                .pickers
                .worktree_rows
                .results
                .sender(None, Wake::WorktreeRows);
            let _ = tx.send(rows);
            assert!(app.apply_worktree_rows(), "the frame says nothing");
            assert!(
                app.view.project().pager.is_none(),
                "a picker for the old place"
            );
            let flash = app.flash_text().unwrap_or_default().to_owned();
            assert!(flash.contains("W l"), "{flash:?}");
        });
    }

    /// One row alone, its columns unpadded.
    fn worktree_row(i: usize, wt: &Worktree, updated: &str, cur_dir: &Path) -> String {
        super::worktree_row(i, wt, updated, cur_dir, &Widths::default())
    }

    fn wt(path: &str, branch: &str, primary: bool) -> Worktree {
        Worktree {
            path: std::path::PathBuf::from(path),
            head: "abc1234".to_string(),
            branch: branch.to_string(),
            primary,
            git_dir: PathBuf::from(path).join(".git"),
        }
    }

    fn found(worktrees: Vec<Worktree>) -> Found {
        Found {
            rows: worktrees.into_iter().map(Row::read).collect(),
            now: SystemTime::now(),
            tz: jiff::tz::TimeZone::UTC,
        }
    }

    /// `wt` updated at `at`.
    fn dated(wt: Worktree, at: Option<SystemTime>) -> Row {
        Row {
            wt,
            records: None,
            before: None,
            updated: Updated::Known(at),
        }
    }

    impl WorktreeList {
        pub(crate) const fn has_settled(&self) -> bool {
            self.settled
        }
    }

    impl App {
        /// Open the picker on worktrees at `paths`, none of them dated.
        pub(crate) fn open_test_worktrees(&mut self, paths: &[&Path]) {
            let at = |path: &&Path| wt(&path.display().to_string(), "b", false);
            let worktrees = paths.iter().map(at).collect();
            self.open_undated(self.state.cur().listing.dir.clone(), worktrees);
        }

        /// Open the picker on `trees`, the main one first: each its path, its
        /// branch and how many minutes ago it was updated. Asked for in `here`,
        /// every time in, and out of their order unless `by_time`.
        pub(crate) fn open_dated_worktrees(
            &mut self,
            here: &str,
            trees: &[(&str, &str, u64)],
            by_time: bool,
        ) {
            let now = SystemTime::UNIX_EPOCH + Duration::from_mins(29_977_345);
            let of = |(i, (path, branch, ago)): (usize, &(&str, &str, u64))| {
                let at = now - Duration::from_secs(ago * 60);
                dated(wt(path, branch, i == 0), Some(at))
            };
            let mut list =
                WorktreeList::new(0, here.into(), found(Vec::new()), &mut LastTimes::default());
            list.now = now;
            list.rows = trees.iter().enumerate().map(of).collect();
            list.settled = true;
            self.open_worktree_list(list);
            if by_time {
                return;
            }
            let project = self.view.project_mut();
            let mut list = project.worktree_list.take().expect("the list just opened");
            list.rows[1..].reverse();
            list.show_in(project.pager.as_mut().expect("its pager"));
            project.worktree_list = Some(list);
        }

        /// Open the picker on `worktrees`, asked for in `dir`, before any time
        /// is in.
        fn open_undated(&mut self, dir: PathBuf, worktrees: Vec<Worktree>) {
            let mut last = LastTimes::default();
            let mut list = WorktreeList::new(0, dir, found(worktrees), &mut last);
            self.date_trees(&mut list);
            self.open_worktree_list(list);
        }
    }

    /// The whole point of the marker: the main worktree is identifiable even
    /// when the branch checked out in it isn't the default one.
    #[test]
    fn main_worktree_row_is_marked_whatever_branch_it_holds() {
        let row = worktree_row(
            0,
            &wt("/src/proj", "fold-rule-8", true),
            "—",
            Path::new("/nope"),
        );
        assert!(
            row.contains("(main worktree)"),
            "main worktree row must say so: {row}"
        );
        assert!(row.contains("fold-rule-8"), "branch still shown: {row}");
    }

    #[test]
    fn linked_worktree_row_is_not_marked_main() {
        let row = worktree_row(
            1,
            &wt("/src/proj.worktrees/feat", "feat", false),
            "—",
            Path::new("/nope"),
        );
        assert!(
            !row.contains("(main worktree)"),
            "a linked worktree is not the main one: {row}"
        );
    }

    /// A bare repo has no working tree to mark, and its row already reads
    /// `(bare)` — so the marker must not claim otherwise.
    #[test]
    fn bare_repo_row_is_not_marked_main() {
        let row = worktree_row(
            0,
            &wt("/src/proj.git", "(bare)", false),
            "—",
            Path::new("/nope"),
        );
        assert!(row.contains("(bare)"), "bare label kept: {row}");
        assert!(
            !row.contains("(main worktree)"),
            "a bare repo has no main worktree: {row}"
        );
    }

    /// Paths under `$HOME` collapse to `~/…` like every other user-facing path
    /// display (DESIGN.md), and the markers still land after the shortened path.
    #[test]
    fn row_path_is_tilde_collapsed() {
        let Some(home) = std::env::var_os("HOME") else {
            return;
        };
        let home = home.to_string_lossy().trim_end_matches('/').to_string();
        let path = format!("{home}/src/proj");
        let row = worktree_row(0, &wt(&path, "fold-rule-8", true), "—", Path::new(&path));
        assert!(
            row.contains("~/src/proj (main worktree) ← current"),
            "path should be tilde-collapsed with markers intact: {row}"
        );
        assert!(!row.contains(&home), "absolute home prefix leaked: {row}");
    }

    #[test]
    fn row_path_outside_home_is_left_absolute() {
        let row = worktree_row(
            0,
            &wt("/srv/checkout", "main", true),
            "—",
            Path::new("/nope"),
        );
        assert!(
            row.contains("/srv/checkout"),
            "a non-home path stays as-is: {row}"
        );
    }

    #[test]
    fn both_markers_appear_when_the_user_is_in_the_main_worktree() {
        let row = worktree_row(
            0,
            &wt("/src/proj", "main", true),
            "—",
            Path::new("/src/proj"),
        );
        assert!(
            row.ends_with("(main worktree) ← current"),
            "main marker precedes the current marker: {row}"
        );
    }

    #[test]
    fn the_main_worktree_comes_first_then_the_tree_updated_last() {
        let at = |secs| Some(SystemTime::UNIX_EPOCH + Duration::from_secs(secs));
        let mut rows = vec![
            dated(wt("/main", "main", true), at(100)),
            dated(wt("/gone", "gone", false), None),
            dated(wt("/new", "new", false), at(300)),
            dated(wt("/mid", "mid", false), at(200)),
            dated(wt("/old", "old", false), at(50)),
        ];
        main_then_newest(&mut rows);
        let order: Vec<_> = rows.iter().map(|row| row.wt.branch.as_str()).collect();
        assert_eq!(order, ["main", "new", "mid", "old", "gone"]);
    }

    /// The main worktree leads even when it holds another branch, or is the
    /// one updated least.
    #[test]
    fn the_main_worktree_leads_whatever_it_holds_and_however_old() {
        let at = |secs| Some(SystemTime::UNIX_EPOCH + Duration::from_secs(secs));
        let mut rows = vec![
            dated(wt("/main", "feat/x", true), None),
            dated(wt("/new", "new", false), at(300)),
        ];
        main_then_newest(&mut rows);
        assert!(rows[0].wt.primary, "{:?}", rows[0].wt.path);
    }

    /// That a row belongs under another is said only of a time known: a tree
    /// not dated yet may be newer than its records.
    #[test]
    fn rows_are_out_of_order_only_when_no_time_to_come_can_mend_it() {
        let at = |secs| Some(SystemTime::UNIX_EPOCH + Duration::from_secs(secs));
        let awaited = |records| {
            let mut row = dated(wt("/w", "w", false), None);
            (row.records, row.before) = (at(records), at(900));
            row.updated = Updated::Awaited;
            row
        };
        let known = |secs| dated(wt("/k", "k", false), at(secs));
        assert!(!known(200).belongs_under(&known(100)));
        assert!(!known(200).belongs_under(&known(200)));
        assert!(known(100).belongs_under(&known(200)));
        assert!(!awaited(100).belongs_under(&known(200)), "it may be newer");
        assert!(!known(200).belongs_under(&awaited(100)), "it may be older");
        assert!(known(100).belongs_under(&awaited(200)));
        assert!(dated(wt("/gone", "g", false), None).belongs_under(&known(1)));
    }

    // ── The list as the user drives it (#2098) ──

    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    fn press(app: &mut App, code: KeyCode) {
        app.handle_key(KeyEvent::new(code, KeyModifiers::empty()))
            .expect("a key in the list");
        app.land_open_folders();
    }

    fn cursor(app: &App) -> usize {
        app.view
            .project()
            .pager
            .as_ref()
            .and_then(|v| v.picker_cursor)
            .expect("the list is open")
    }

    /// A `W l` list of one row per `branches`, each a directory of its own,
    /// the first the column's, as `W l` opens it. `test` gets the paths.
    fn with_list(branches: &[&str], test: impl FnOnce(&mut App, &[PathBuf])) {
        let tmp = tempfile::tempdir().unwrap();
        crate::state::with_state_root(&tmp.path().join("state"), || {
            let dir = std::fs::canonicalize(tmp.path()).unwrap();
            let paths: Vec<PathBuf> = (0..branches.len())
                .map(|i| {
                    let path = if i == 0 {
                        dir.clone()
                    } else {
                        dir.join(format!("wt{i}"))
                    };
                    std::fs::create_dir_all(&path).unwrap();
                    path
                })
                .collect();
            let rows = paths
                .iter()
                .zip(branches)
                .enumerate()
                .map(|(i, (path, branch))| wt(&path.display().to_string(), branch, i == 0))
                .collect();
            let mut app = App::test_app(dir.clone());
            app.open_undated(dir, rows);
            test(&mut app, &paths);
        });
    }

    /// A column in a worktree further down than a screen opens the list there.
    #[test]
    fn the_list_opens_with_its_cursor_on_the_screen() {
        // A short path, so that the row's end is on the screen as well.
        let tmp = tempfile::tempdir_in("/tmp").unwrap();
        crate::state::with_state_root(&tmp.path().join("state"), || {
            let dir = std::fs::canonicalize(tmp.path()).unwrap();
            let mut app = App::test_app(dir.clone());
            app.view.term_size = (120, 40);
            let mut paths: Vec<PathBuf> = (0..80).map(|i| dir.join(format!("t{i}"))).collect();
            paths.push(dir);
            let paths: Vec<&Path> = paths.iter().map(PathBuf::as_path).collect();
            app.open_test_worktrees(&paths);
            assert_eq!(cursor(&app), 80);
            let rows = screen(&mut app);
            assert!(
                rows.iter().any(|(text, _)| text.contains("← current")),
                "{rows:#?}"
            );
        });
    }

    fn twelve() -> Vec<String> {
        (1..=12).map(|i| format!("feat/item-{i:02}")).collect()
    }

    /// The screen, one string per row, drawn at 120 by 40.
    fn screen(app: &mut App) -> Vec<(String, Vec<ratatui::style::Color>)> {
        app.view.term_size = (120, 40);
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 40)).unwrap();
        terminal.draw(|f| app.render(f)).unwrap();
        let buffer = terminal.backend().buffer().clone();
        (0..40u16)
            .map(|y| {
                let cells: Vec<_> = (0..120u16).map(|x| buffer[(x, y)].clone()).collect();
                (
                    cells.iter().map(ratatui::buffer::Cell::symbol).collect(),
                    cells.iter().map(|c| c.bg).collect(),
                )
            })
            .collect()
    }

    #[test]
    fn g_and_gg_take_the_cursor_to_the_last_and_first_rows() {
        let branches = twelve();
        let branches: Vec<&str> = branches.iter().map(String::as_str).collect();
        with_list(&branches, |app, _| {
            press(app, KeyCode::Char('G'));
            assert_eq!(cursor(app), 11, "G goes to the last row");
            press(app, KeyCode::Char('g'));
            press(app, KeyCode::Char('g'));
            assert_eq!(cursor(app), 0, "gg goes to the first");
            press(app, KeyCode::End);
            assert_eq!(cursor(app), 11, "End as G");
            press(app, KeyCode::Home);
            assert_eq!(cursor(app), 0, "Home as gg");
        });
    }

    /// After a search, moving the cursor leaves the first match drawn as a
    /// match, not in the cursor's colour: one row looks selected.
    #[test]
    fn after_a_search_only_the_cursor_row_wears_the_cursor_colour() {
        let branches = [
            "main",
            "fix/one",
            "feat/a",
            "fix/two",
            "feat/b",
            "fix/three",
            "feat/c",
            "feat/d",
            "feat/e",
            "fix/four",
            "feat/f",
            "feat/g",
        ];
        with_list(&branches, |app, _| {
            for c in "/fix".chars() {
                press(app, KeyCode::Char(c));
            }
            press(app, KeyCode::Enter);
            assert_eq!(
                cursor(app),
                1,
                "the search lands the cursor on its first match"
            );
            press(app, KeyCode::Char('j'));
            assert_eq!(cursor(app), 2);
            let cursor_bg = app.view.theme.cursor_bg;
            let rows = screen(app);
            let in_cursor_colour: Vec<&str> = branches
                .iter()
                .filter(|branch| {
                    let label = format!("{branch} ");
                    rows.iter().any(|(text, bgs)| {
                        text.find(&label)
                            .is_some_and(|at| bgs[text[..at].chars().count()] == cursor_bg)
                    })
                })
                .copied()
                .collect();
            assert_eq!(in_cursor_colour, ["feat/a"], "only the cursor's row");
        });
    }

    /// `n` and `N` take the cursor to the next and previous match.
    #[test]
    fn n_and_shift_n_take_the_cursor_from_match_to_match() {
        let branches = [
            "main",
            "fix/one",
            "feat/a",
            "fix/two",
            "feat/b",
            "fix/three",
        ];
        with_list(&branches, |app, _| {
            for c in "/fix".chars() {
                press(app, KeyCode::Char(c));
            }
            press(app, KeyCode::Enter);
            press(app, KeyCode::Char('n'));
            assert_eq!(cursor(app), 3, "n");
            press(app, KeyCode::Char('n'));
            assert_eq!(cursor(app), 5);
            press(app, KeyCode::Char('N'));
            assert_eq!(cursor(app), 3, "N");
        });
    }

    /// A number then Enter picks that row, past 9 too; the number shows while
    /// it's typed, and Esc drops it.
    #[test]
    fn a_number_then_enter_switches_to_that_row() {
        let branches = twelve();
        let branches: Vec<&str> = branches.iter().map(String::as_str).collect();
        with_list(&branches, |app, paths| {
            press(app, KeyCode::Char('1'));
            press(app, KeyCode::Char('2'));
            assert!(
                app.view.project().pager.is_some(),
                "a digit alone picks nothing"
            );
            assert!(
                screen(app).iter().any(|(text, _)| text.contains("12_")),
                "the typed number is shown"
            );
            press(app, KeyCode::Enter);
            assert!(app.view.project().pager.is_none(), "Enter picks");
            assert_eq!(app.state.cur().listing.dir, paths[11]);
        });
        with_list(&branches, |app, paths| {
            press(app, KeyCode::Char('3'));
            press(app, KeyCode::Esc);
            assert!(
                app.view.project().pager.is_some(),
                "Esc drops the number, not the list"
            );
            assert!(
                !screen(app).iter().any(|(text, _)| text.contains("3_")),
                "and the number is gone"
            );
            press(app, KeyCode::Char('4'));
            press(app, KeyCode::Enter);
            assert_eq!(app.state.cur().listing.dir, paths[3], "one digit and Enter");
        });
        with_list(&branches, |app, paths| {
            press(app, KeyCode::Char('9'));
            press(app, KeyCode::Char('9'));
            press(app, KeyCode::Enter);
            assert!(
                app.view.project().pager.is_some(),
                "no row 99: the list stays"
            );
            assert_eq!(app.state.cur().listing.dir, paths[0]);
        });
    }

    /// The rows for `worktrees`, each dated `updated`, as the list shows them.
    fn rows_of(worktrees: &[Worktree], updated: &[&str], cur_dir: &Path) -> Vec<String> {
        let entries: Vec<(&Worktree, &str)> =
            worktrees.iter().zip(updated.iter().copied()).collect();
        worktree_rows(&entries, cur_dir)
    }

    /// The column, in characters, where `part` starts in `row`.
    fn column(row: &str, part: &str) -> usize {
        let at = row
            .find(part)
            .unwrap_or_else(|| panic!("{part:?} in {row:?}"));
        row[..at].chars().count()
    }

    /// Number, branch, hash, date, age and path each start in one column on
    /// every row, rows 10 on and a long branch included.
    #[test]
    fn every_rows_columns_line_up() {
        let long = "feat/a-branch-name-much-longer-than-any-other-in-this-list-of-worktrees";
        let worktrees: Vec<Worktree> = (0..12)
            .map(|i| Worktree {
                path: PathBuf::from(format!("/w/proj.worktrees/t{i}")),
                head: format!("{:07x}", 0xabc_0000 + i),
                branch: if i == 4 {
                    long.to_string()
                } else {
                    format!("b{i}")
                },
                primary: false,
                git_dir: PathBuf::new(),
            })
            .collect();
        let updated: Vec<&str> = (0..12)
            .map(|i| match i % 3 {
                0 => "2026-11-14 17:40  12m ago",
                1 => "2026-11-02 09:05  40d ago",
                _ => "—",
            })
            .collect();
        let rows = rows_of(&worktrees, &updated, Path::new("/nope"));
        let first = &rows[0];
        for (i, (row, wt)) in rows.iter().zip(&worktrees).enumerate() {
            assert_eq!(
                column(row, "]"),
                column(first, "]"),
                "number, row {}: {row}",
                i + 1
            );
            assert_eq!(
                column(row, &wt.head),
                column(first, &worktrees[0].head),
                "hash, row {}: {row}",
                i + 1
            );
            assert_eq!(
                column(row, "/w/"),
                column(first, "/w/"),
                "path, row {}: {row}",
                i + 1
            );
            if row.contains(" ago") {
                assert_eq!(
                    column(row, " ago"),
                    column(first, " ago"),
                    "age, row {}: {row}",
                    i + 1
                );
            }
        }
        assert!(rows[4].contains('…'), "a long branch is cut: {}", rows[4]);
    }

    #[test]
    fn the_updated_column_reads_local_time_then_how_long_ago() {
        let tz = jiff::tz::TimeZone::fixed(jiff::tz::Offset::from_hours(-5).unwrap());
        let at = SystemTime::UNIX_EPOCH + Duration::from_mins(29_386_000);
        let label = |later| updated_label(Some(at), at + Duration::from_secs(later), &tz);
        assert_eq!(label(30), "2025-11-14 17:40  <1m ago");
        assert_eq!(label(12 * 60), "2025-11-14 17:40  12m ago");
        assert_eq!(label(3 * 3_600), "2025-11-14 17:40   3h ago");
        assert_eq!(label(40 * 86_400), "2025-11-14 17:40  40d ago");
        assert_eq!(label(999 * 86_400), "2025-11-14 17:40 999d ago");
        assert_eq!(label(1_000 * 86_400), "2025-11-14 17:40   2y ago");
        assert_eq!(updated_label(None, at, &tz), "—");
    }
}
