//! Off-thread filesystem-watch control worker.
//!
//! `notify`'s inotify backend (Linux) does a *synchronous* per-subdir
//! `inotify_add_watch` walk on the calling thread — many milliseconds on a
//! `$HOME`-shaped tree, enough to stall the event loop. So the watcher lives on
//! this worker; the main loop only sends [`WatchCommand`]s and the blocking
//! (un)watch syscalls happen here. (macOS FSEvents / Windows are OS-level and
//! don't pay this cost, but the seam is uniform.)
//!
//! On Linux a recursive watch takes an inotify watch per subdir, out of a
//! budget all the user's programs share, so a listing takes a bounded share of
//! it ([`budget`]). Past the bound, or where the budget is spent, the listing
//! is watched at its top alone and the user is told once: what is in view
//! still refreshes, and changes further down aren't followed. The worker says
//! how far down it hears ([`WatchReach`]), so the git markers are walked again
//! where a change may have gone unheard: on entering a folder, and as an agent
//! stops working. In any tree what changes beside the listing goes unheard, so
//! they are walked again on a step out of it too, as an agent stops working
//! and at `^L`. Events arrive on the unified channel as
//! [`Message::FsEvent`].
//!
//! A column's folder is read before it is watched, and the walk that watches a
//! large tree takes a while, so the worker says when it listens
//! ([`WatchNote::Listening`]) and what changed until then is looked for
//! (`App::settle_unwatched`).
//!
//! On Linux a folder removed and made again has no watch, so the worker looks
//! again as a listing comes or goes ([`above`]).

use std::path::{Path, PathBuf};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Weak};
use std::time::Duration;

use notify::event::{AccessKind, AccessMode};
use notify::{EventKind, EventKindMask, RecursiveMode, Watcher};

use super::state::WatchReach;
use super::{App, Message, RunCtx, Wake};
use crate::fs::WakingSender;

mod above;
mod budget;
#[cfg(test)]
mod budget_tests;
#[cfg(test)]
mod marks_tests;
#[cfg(test)]
mod remade_tests;

use above::{Above, Heard};
use budget::Growth;

/// True for a pure read/open watcher event — one that never changes a file's
/// content or the directory structure, so a file manager has nothing to react
/// to. Dropped at the callback so it never reaches the loop.
///
/// This is load-bearing on Linux, and so is asking for none of them
/// ([`listening_for`]): `notify`'s own inotify mask includes `IN_OPEN`
/// (→ `Access(Open)`) and may `IN_CLOSE_NOWRITE` (→ `Access(Close(Read))`). spyc's
/// own git-status / gitignore-excludes machinery opens every `.gitignore` in
/// the tree to build the ignore stack; under the recursive watch each open
/// fires an `Access(Open)` event, which drives a refresh that opens them
/// again — a self-sustaining storm (observed at ~21 k events/s in a small
/// repo). macOS FSEvents never reports opens, so it's invisible in dev.
/// `Access(Close(Write))` (a real write completion) and every Create / Modify
/// / Remove event pass through.
// SPYC-TRAP(fs-watch-readonly-access): dropping open/read events breaks a
// self-sustaining inotify storm invisible on macOS (FSEvents has no opens).
pub(super) const fn is_readonly_access(kind: EventKind) -> bool {
    matches!(
        kind,
        EventKind::Access(
            AccessKind::Open(_) | AccessKind::Read | AccessKind::Close(AccessMode::Read)
        )
    )
}

/// Whether `ev` says only that the file this spyc logs to was written to, which
/// `is_it` tells. It logs each event it hears of, so one of these would ask for
/// the next (`debug_log`). To remove or rename it writes nothing, and is a change
/// like any other.
fn is_of_the_own_log(ev: &notify::Event, is_it: impl Fn(&Path) -> bool) -> bool {
    let writes = !matches!(
        ev.kind,
        EventKind::Remove(_) | EventKind::Modify(notify::event::ModifyKind::Name(_))
    );
    writes && !ev.need_rescan() && !ev.paths.is_empty() && ev.paths.iter().all(|path| is_it(path))
}

/// What the watcher asks to hear: everything but opens and reads. Dropped here
/// alone they still take room in inotify's queue, where counting a large tree,
/// or walking it for git, can crowd out what matters, and an overflow asks for
/// both again.
fn listening_for() -> notify::Config {
    let kinds = EventKindMask::CORE | EventKindMask::ACCESS_CLOSE;
    notify::Config::default().with_event_kinds(kinds)
}

/// Watch-topology change requested by the event loop. The worker owns the
/// actual watch state; the main loop just describes the target topology.
pub enum WatchCommand {
    /// Re-point the recursive listing watch onto `dir`, the non-recursive
    /// gitdir watch onto `gitdir`, and the non-recursive preview-parent watch
    /// onto `preview`'s parent dir (unwatching the previous targets). Sent
    /// whenever the listing cwd OR the open vertical-split preview changes.
    SyncListing {
        /// Which this is of those asked, for the word that it is done.
        number: u64,
        dir: PathBuf,
        gitdir: Option<PathBuf>,
        /// The **second** commander's (column `b`) listing dir + gitdir,
        /// watched the same way as the primary's so `b`'s git markers refresh
        /// on fs-events too (not just the ≤1 s poll). `None` when no second
        /// commander is open.
        dir_right: Option<PathBuf>,
        gitdir_right: Option<PathBuf>,
        /// The vertical-split preview's source file (`None` when no split is
        /// open). Its *parent* dir is watched non-recursively so a
        /// replace-on-save survives (file-level watches go deaf on the rename)
        /// — but only when that parent lies OUTSIDE the recursive listing watch,
        /// which already delivers events for files beneath it.
        preview: Option<PathBuf>,
    },
    /// Watch exactly these config-file parent dirs, non-recursively: the
    /// candidates of every open project (`App::config_parents`). Sent when
    /// the set changes, as a start dir moves or a project opens or closes.
    SyncConfigParents(Vec<PathBuf>),
    /// Count the trees watched recursively again, as they grew under their
    /// watches or a watch was refused. The watcher's own, never the loop's.
    Recount,
    /// Watch the listings afresh, as one of them has come or gone. The
    /// watcher's own too.
    LookAgain,
}

impl App {
    /// Re-point the worker when the open projects' config dirs changed, or a
    /// column's listing dir or the open vertical-split preview moved; the (un)watch syscalls run on the worker,
    /// and `ctx` keeps the send-dedup keys. Names `a` and `b` by field rather
    /// than by focus: each column's tree and gitdir are watched under their own
    /// key whichever one has the keyboard.
    pub(super) fn sync_watch(&mut self, ctx: &mut RunCtx) {
        let config = self.config_parents();
        if (config != ctx.watched_config || self.view.config_watch_gen != ctx.watched_config_gen)
            && let Some(tx) = ctx.watch_tx.as_ref()
        {
            let _ = tx.send(WatchCommand::SyncConfigParents(config.clone()));
            ctx.watched_config = config;
            ctx.watched_config_gen = self.view.config_watch_gen;
        }
        let preview = self
            .view
            .project()
            .right_pager
            .as_ref()
            .and_then(|v| v.source_path.clone());
        let dir = self.state.active_project().left.local_dir().to_path_buf();
        let dir_right = self
            .state
            .active_project()
            .right
            .as_ref()
            .map(|c| c.local_dir().to_path_buf());
        let unchanged = ctx.watched_listing.as_ref() == Some(&dir)
            && ctx.watched_preview == preview
            && ctx.watched_listing_right == dir_right;
        let Some(tx) = ctx.watch_tx.as_ref().filter(|_| !unchanged) else {
            return;
        };
        let refresh = &mut self.runtime.listing_refresh;
        refresh.listening.clear();
        refresh.watch_asked += 1;
        let _ = tx.send(WatchCommand::SyncListing {
            number: refresh.watch_asked,
            dir: dir.clone(),
            gitdir: self
                .state
                .active_project()
                .left
                .git_cache
                .current_gitdir
                .clone(),
            dir_right: dir_right.clone(),
            gitdir_right: self
                .state
                .active_project()
                .right
                .as_ref()
                .and_then(|c| c.git_cache.current_gitdir.clone()),
            preview: preview.clone(),
        });
        ctx.watched_listing = Some(dir);
        ctx.watched_preview = preview;
        ctx.watched_listing_right = dir_right;
    }

    /// Start the watch worker, which hears for `msg_tx`, with the config files'
    /// parent dirs watched up front.
    pub(super) fn start_watching(
        &self,
        msg_tx: &Sender<Message>,
        config_parents: Vec<PathBuf>,
    ) -> Option<Arc<Sender<WatchCommand>>> {
        let notes = self
            .runtime
            .watch_notes
            .sender_waking(self.loop_waker(Wake::WatchedFlat));
        spawn_watch_worker(msg_tx, config_parents, notes)
    }

    /// Take what the worker landed: which listings it watches, how far down it
    /// hears, for the git markers, and that a listing is too large to watch
    /// whole, for the user. Whether the frame changed.
    pub(super) fn apply_watch_notes(&mut self) -> bool {
        let mut changed = false;
        for note in self.runtime.watch_notes.drain() {
            changed |= match note {
                WatchNote::Reach(reach) => self.state.note_watch_reach(reach),
                WatchNote::TooLarge(dir) => {
                    self.state.flash_info(format!(
                        "{} has too many folders to watch them all",
                        crate::paths::display_tilde(&dir)
                    ));
                    true
                }
                // Word of listings asked for before the last ones says nothing
                // of these.
                WatchNote::Listening { number, listed } => {
                    let refresh = &mut self.runtime.listing_refresh;
                    if number == refresh.watch_asked {
                        refresh.listening = listed;
                    }
                    false
                }
            };
        }
        changed
    }

    /// `^L`: draw the whole screen afresh, and look again for files and git
    /// changes the watcher may have missed. Nothing tells spyc that its terminal
    /// was reset, so what images it holds is taken for lost.
    pub(super) fn redraw(&mut self) {
        self.view.needs_full_repaint = true;
        crate::terminal::held_images::may_be_lost();
        self.reread_columns();
        self.state.walk_all();
    }
}

/// What the watch worker tells the loop, on `Runtime::watch_notes`.
#[derive(Debug, PartialEq, Eq)]
pub enum WatchNote {
    /// How far down each listing is heard, whenever that changes and one is,
    /// or was, heard at its top alone.
    Reach(WatchReach),
    /// The first listing watched at its top alone; said once a run.
    TooLarge(PathBuf),
    /// The listings [`WatchCommand::SyncListing`] `number` asked for are
    /// watched now, as far as they can be.
    Listening { number: u64, listed: Vec<PathBuf> },
}

/// How long events gather before the loop is given more of them.
const GATHER_FOR: Duration = Duration::from_millis(20);

/// Hand `out` what the sender returned takes: the first at once, then what
/// came during each `rest` together. A build's events come one at a time,
/// thousands a second, and each would be a pass of the loop.
fn gather(out: Sender<Message>, rest: impl Fn() + Send + 'static) -> Sender<Message> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        while let Ok(first) = rx.recv() {
            for message in std::iter::once(first).chain(rx.try_iter()) {
                if out.send(message).is_err() {
                    return;
                }
            }
            rest();
        }
    });
    tx
}

/// Spawn the watch-control worker. Returns the command sender, or `None` if
/// the watcher couldn't be created (degrades to poll-only, same as before).
///
/// The worker builds and owns the `RecommendedWatcher` so neither the
/// watcher nor its blocking (un)watch syscalls ever touch the main thread.
/// `config_parents` are the parent directories of the config files, watched
/// non-recursively up front. The worker terminates (and drops the watcher,
/// stopping `notify`'s thread) when the returned sender drops at teardown —
/// the same detached-thread lifecycle as the git/MCP forwarders. What it has
/// to say is sent on `notes`.
pub fn spawn_watch_worker(
    msg_tx: &Sender<Message>,
    config_parents: Vec<PathBuf>,
    notes: WakingSender<WatchNote>,
) -> Option<Arc<Sender<WatchCommand>>> {
    let (cmd_tx, cmd_rx) = std::sync::mpsc::channel::<WatchCommand>();
    let cmd_tx = Arc::new(cmd_tx);
    let growth = Arc::new(Growth::default());
    // The watcher posts each `Ok(Event)` onto the unified channel as
    // `Message::FsEvent`, dropping `Err` at the boundary (preserving the
    // prior Ok-only drain contract). Its own sender to the worker is weak: the
    // worker ends when the loop's drops, and the watcher with it.
    let watcher_tx = gather(msg_tx.clone(), || std::thread::sleep(GATHER_FOR));
    let worker: Weak<Sender<WatchCommand>> = Arc::downgrade(&cmd_tx);
    let heard = Arc::clone(&growth);
    let places = Arc::new(Above::default());
    let above = Arc::clone(&places);
    let to_loop = watcher_tx.clone();
    let hear = move |res: notify::Result<notify::Event>| {
        let ask = |what| {
            if let Some(tx) = worker.upgrade() {
                let _ = tx.send(what);
            }
        };
        match res.as_ref().map(|ev| above.hear(ev)) {
            Ok(Heard::Beside) => return,
            Ok(Heard::Look) => ask(WatchCommand::LookAgain),
            _ => {}
        }
        if heard.saw_growth(&res) {
            ask(WatchCommand::Recount);
        }
        if let Ok(ev) = res
            && !is_readonly_access(ev.kind)
            && !is_of_the_own_log(&ev, crate::debug_log::is_own)
        {
            let _ = watcher_tx.send(Message::FsEvent(ev));
        }
    };
    let mut watcher = notify::RecommendedWatcher::new(hear, listening_for()).ok()?;

    // Config files are watched via their *parent* directories, not the files,
    // because editors that replace-on-save (vim, VS Code, nvim) remove the old
    // inode before creating the new one. Non-recursive; small set. The worker
    // watches them, as it does the rest: one may be on a disk that doesn't
    // answer.
    let mut slots = Slots {
        bound: budget::bound(),
        growth,
        follows: above::needed(),
        places,
        ..Slots::default()
    };

    std::thread::spawn(move || {
        slots.sync_config(&mut watcher, config_parents);
        let mut told = false;
        let mut last = WatchReach::default();
        // Owned by the worker: the dirs the watcher currently holds. The main
        // loop tracks the last-requested targets separately, only to avoid
        // sending redundant commands.
        while let Ok(cmd) = cmd_rx.recv() {
            let listing = match &cmd {
                WatchCommand::SyncListing { number, .. } => Some(*number),
                _ => None,
            };
            match cmd {
                WatchCommand::SyncListing {
                    dir,
                    gitdir,
                    dir_right,
                    gitdir_right,
                    preview,
                    ..
                } => slots.sync_listing(
                    &mut watcher,
                    &dir,
                    gitdir.as_deref(),
                    dir_right.as_deref(),
                    gitdir_right.as_deref(),
                    preview.as_deref(),
                ),
                WatchCommand::SyncConfigParents(parents) => {
                    slots.sync_config(&mut watcher, parents);
                }
                WatchCommand::Recount => {
                    let unheard = slots.recount(&mut watcher);
                    if !unheard.is_empty() {
                        let _ = to_loop.send(Message::FsEvent(read_again(unheard)));
                    }
                }
                WatchCommand::LookAgain => {
                    let unheard = slots.look_again(&mut watcher);
                    let _ = to_loop.send(Message::FsEvent(read_again(unheard)));
                }
            }
            slots.tell_above();
            if let Some(number) = listing {
                let listed = slots.listed.clone();
                let _ = notes.send(WatchNote::Listening { number, listed });
            }
            let reach = slots.reach();
            if reach != last && (reach.any_flat() || last.any_flat()) {
                let _ = notes.send(WatchNote::Reach(reach.clone()));
            }
            last = reach;
            if let Some(dir) = slots.went_flat.take()
                && !std::mem::replace(&mut told, true)
            {
                let _ = notes.send(WatchNote::TooLarge(dir));
            }
        }
        // cmd_tx dropped at teardown → recv errs → drop `watcher` here, which
        // stops notify's internal thread.
    });
    Some(cmd_tx)
}

/// That something in `dirs` may have changed unheard, as `notify` says it of
/// events it dropped.
fn read_again(dirs: Vec<PathBuf>) -> notify::Event {
    let event = notify::Event::new(EventKind::Other).set_flag(notify::event::Flag::Rescan);
    dirs.into_iter().fold(event, notify::Event::add_path)
}

/// The two calls the worker makes on its watcher, so the bookkeeping in
/// [`Slots`] can be tested against a stand-in.
trait Watches {
    /// Watch `dir`; whether it took.
    fn watch(&mut self, dir: &Path, mode: RecursiveMode) -> bool;
    fn unwatch(&mut self, dir: &Path);
}

impl Watches for notify::RecommendedWatcher {
    fn watch(&mut self, dir: &Path, mode: RecursiveMode) -> bool {
        Watcher::watch(self, dir, mode).is_ok()
    }

    fn unwatch(&mut self, dir: &Path) {
        let _ = Watcher::unwatch(self, dir);
    }
}

/// One of the slots.
type Slot = fn(&mut Slots) -> &mut Option<Held>;

/// The columns' listings, the slots that watch a whole tree.
const LISTINGS: [Slot; 2] = [|s| &mut s.listing, |s| &mut s.listing_right];

/// A tree of more dirs than one listing's watch may take.
struct TooLarge;

/// A dir a slot watches, and how: a listing's is recursive unless its tree was
/// too large.
struct Held {
    dir: PathBuf,
    mode: RecursiveMode,
    /// How many dirs the watcher is to have seen made ([`Growth::made`]) by
    /// the time this tree wants counting again. `None` for one never counted.
    recount_at: Option<usize>,
}

/// What the watcher holds, slot by slot, and the config dirs it watches.
/// `notify` keeps one watch per path, and on inotify unwatching a dir a
/// recursive watch covers drops every watch beneath it, so a dir a slot
/// covers is never watched or unwatched on its own, and what a slot lets go
/// of is put back beneath it ([`Slots::restore_under`]).
#[derive(Default)]
struct Slots {
    listing: Option<Held>,
    git: Option<Held>,
    listing_right: Option<Held>,
    git_right: Option<Held>,
    preview: Option<Held>,
    /// The folders above each listing that tell of it, two for each, where a
    /// watch doesn't follow the listing's path ([`above`]).
    aboves: [Option<Held>; 4],
    /// Whether those are needed.
    follows: bool,
    /// What the watcher's thread is told of them.
    places: Arc<Above>,
    /// The listings on screen, watched or not.
    listed: Vec<PathBuf>,
    /// The file the preview slot is for, whose dir it holds only where the
    /// listing's watch doesn't reach.
    previewed: Option<PathBuf>,
    /// The most dirs one listing may hold; `None` is no bound.
    bound: Option<usize>,
    /// What the watcher has seen made since the listings were counted.
    growth: Arc<Growth>,
    /// The listing last watched at its top alone, until it is told.
    went_flat: Option<PathBuf>,
    /// The config files' parent dirs.
    config: Vec<PathBuf>,
    /// Those of them that didn't exist when last synced, so not watched: a
    /// resend tries them again.
    config_missing: Vec<PathBuf>,
}

impl Slots {
    /// Reconcile every listing-side slot to the requested topology. Runs on
    /// the watch worker, so the blocking recursive `inotify_add_watch` walk
    /// never stalls the event loop.
    fn sync_listing(
        &mut self,
        w: &mut impl Watches,
        dir: &Path,
        gitdir: Option<&Path>,
        dir_right: Option<&Path>,
        gitdir_right: Option<&Path>,
        preview: Option<&Path>,
    ) {
        self.listed = [Some(dir), dir_right]
            .into_iter()
            .flatten()
            .map(Path::to_path_buf)
            .collect();
        // First, so that a listing made again as it is watched is told of: the
        // walk of a large tree takes a while.
        self.sync_above(w);
        self.tell_above();
        // Recursive: catches changes anywhere below the listing dir so git
        // status markers update on the parent directory row when a file is
        // added/modified in a subdirectory (e.g. touching `docs/foo.md` while
        // sitting at the repo root). Events under `.git/` are filtered to
        // specific files (`index`, `HEAD`) by `listings_of` to avoid
        // `.git/objects` / pack / lockfile churn cascading into needless `git
        // status` calls. A tree too large to watch whole is watched at its top
        // alone (`Self::start_watch`).
        self.sync_slot(w, |s| &mut s.listing, Some(dir), RecursiveMode::Recursive);
        // Watch the repo's *resolved* gitdir non-recursively. For a normal repo
        // that's `<root>/.git`; for a linked worktree it's
        // `<main>/.git/worktrees/<name>/` (resolved from the `.git` *file*),
        // which lives OUTSIDE the working tree — without watching it, a
        // worktree's index/HEAD changes (stage, commit, checkout, branch
        // switch) never fire the watcher and markers only refresh on the slower
        // periodic poll. We can't watch the `index` *file* directly: git
        // commits via atomic rename (write `index.lock`, rename to `index`),
        // which replaces the inode — a file-level watch follows the *old* inode
        // and goes deaf. A directory watch sees the rename land. NonRecursive
        // bounds the noise even with huge `.git/objects` trees. `gitdir` is
        // resolved + cached on chdir (`current_gitdir`).
        self.sync_slot(w, |s| &mut s.git, gitdir, RecursiveMode::NonRecursive);
        // Watch the vertical-split preview's *parent* dir non-recursively (same
        // replace-on-save rationale as the config + gitdir watches: a
        // file-level watch follows the old inode through an editor's atomic
        // rename and goes deaf).
        self.previewed = preview.map(Path::to_path_buf);
        self.sync_preview(w);
        // Column `b`: same recursive-tree + non-recursive-gitdir watches as the
        // primary, so `b`'s working-tree edits and index/HEAD changes fire
        // events too. `None` dir → unwatch.
        self.sync_slot(
            w,
            |s| &mut s.listing_right,
            dir_right,
            RecursiveMode::Recursive,
        );
        self.sync_slot(
            w,
            |s| &mut s.git_right,
            gitdir_right,
            RecursiveMode::NonRecursive,
        );
        self.ask_for_a_count();
    }

    /// Whether each listing is heard all the way down. One that took no watch
    /// isn't.
    fn reach(&self) -> WatchReach {
        let whole = |dir: &Path| self.recursive().any(|held| dir.starts_with(held));
        WatchReach(
            self.listed
                .iter()
                .map(|dir| (dir.clone(), whole(dir)))
                .collect(),
        )
    }

    /// Reconcile the preview's slot to the file previewed and to how the
    /// listing is watched now.
    fn sync_preview(&mut self, w: &mut impl Watches) {
        let whole = self
            .listing
            .as_ref()
            .filter(|held| held.mode == RecursiveMode::Recursive);
        let want = match whole {
            Some(listing) => preview_parent_to_watch(self.previewed.as_deref(), &listing.dir),
            None => self
                .previewed
                .as_deref()
                .and_then(Path::parent)
                .map(Path::to_path_buf),
        };
        self.sync_slot(
            w,
            |s| &mut s.preview,
            want.as_deref(),
            RecursiveMode::NonRecursive,
        );
    }

    /// Reconcile one slot to `want` in `mode`, letting go of its old dir
    /// first. On a `watch` error the slot is left empty (the poll carries
    /// refresh).
    fn sync_slot(
        &mut self,
        w: &mut impl Watches,
        slot: Slot,
        want: Option<&Path>,
        mode: RecursiveMode,
    ) {
        if slot(self).as_ref().map(|held| held.dir.as_path()) == want {
            return;
        }
        if let Some(old) = slot(self).take() {
            self.drop_watch(w, &old.dir, old.mode);
        }
        if let Some(dir) = want {
            *slot(self) = self.start_watch(w, dir, mode);
        }
    }

    /// Watch `dir` in `mode` for a slot, and how it is held. A tree past the
    /// bound, or one the user's budget had no room for, is watched at its top
    /// alone. `None` when that took no watch either.
    fn start_watch(
        &mut self,
        w: &mut impl Watches,
        dir: &Path,
        mode: RecursiveMode,
    ) -> Option<Held> {
        let whole = mode == RecursiveMode::Recursive;
        if whole && let Ok(recount_at) = self.count_dirs(dir) {
            if w.watch(dir, mode) {
                return Some(Held {
                    dir: dir.to_path_buf(),
                    mode,
                    recount_at,
                });
            }
            // A walk that failed partway keeps the watches it took, out of the
            // user's budget: give them back.
            self.drop_watch(w, dir, mode);
        }
        // On a dir the other listing watches whole, a watch of it alone would
        // take that one's place.
        if !self.recursive().any(|r| dir.starts_with(r))
            && !w.watch(dir, RecursiveMode::NonRecursive)
        {
            return None;
        }
        if whole {
            self.went_flat = Some(dir.to_path_buf());
        }
        Some(Held {
            dir: dir.to_path_buf(),
            mode: RecursiveMode::NonRecursive,
            recount_at: None,
        })
    }

    /// Count the dirs in `dir`: when to count them again, or `Err` when there
    /// are more than one listing may take. The next count waits for as many new
    /// dirs as there is room for, or an eighth of the bound, so a tree close to
    /// the bound isn't counted for every dir made in it.
    fn count_dirs(&self, dir: &Path) -> Result<Option<usize>, TooLarge> {
        let Some(most) = self.bound else {
            return Ok(None);
        };
        // Read first, so a dir made during the count is counted or awaited.
        let made = self.growth.made();
        let dirs = budget::directories(dir, most);
        if dirs > most {
            return Err(TooLarge);
        }
        Ok(Some(made + (most - dirs).max(most / 8)))
    }

    /// Unwatch `dir`, held in `mode` by a slot already empty, and put back
    /// what still wants a watch there.
    fn drop_watch(&self, w: &mut impl Watches, dir: &Path, mode: RecursiveMode) {
        let kept = match mode {
            // Another slot's watch of `dir` alone doesn't want what's beneath.
            RecursiveMode::Recursive => self.recursive().any(|r| dir.starts_with(r)),
            RecursiveMode::NonRecursive => self.covers(dir),
        };
        if !kept {
            w.unwatch(dir);
            self.restore_under(w, dir, mode);
        }
    }

    /// Count the listings watched whole again, and watch at its top alone each
    /// that has grown past the bound, or each one once a watch was refused:
    /// the budget is spent, and what they hold is what the user's other
    /// programs go without. Returns those let go of: until the one watch had
    /// taken the other's place, nothing in them was heard.
    fn recount(&mut self, w: &mut impl Watches) -> Vec<PathBuf> {
        let ran_out = self.growth.take_ran_out();
        // Every one too large is let go of before any is watched again, as the
        // two columns may show one dir, or one inside the other.
        let mut too_large = Vec::new();
        for slot in LISTINGS {
            let Some(held) = slot(self).take_if(|held| held.mode == RecursiveMode::Recursive)
            else {
                continue;
            };
            match self.count_dirs(&held.dir) {
                Ok(recount_at) if !ran_out => *slot(self) = Some(Held { recount_at, ..held }),
                _ => too_large.push((slot, held.dir)),
            }
        }
        for (_, dir) in &too_large {
            self.drop_watch(w, dir, RecursiveMode::Recursive);
        }
        let mut let_go = Vec::new();
        for (slot, dir) in too_large {
            *slot(self) = self.start_watch(w, &dir, RecursiveMode::NonRecursive);
            self.went_flat = Some(dir.clone());
            let_go.push(dir);
        }
        self.sync_preview(w);
        self.ask_for_a_count();
        let_go
    }

    /// Have the watcher ask for a [`WatchCommand::Recount`] once a listing
    /// watched whole wants one.
    fn ask_for_a_count(&self) {
        let listings = [&self.listing, &self.listing_right];
        let at = listings.into_iter().flatten().filter_map(|h| h.recount_at);
        self.growth.ask_at(at.min());
    }

    /// Put back what still wants a watch after a slot let go of `dir`, held in
    /// `mode`. On inotify, unwatching a dir watched recursively drops every
    /// watch beneath it too, so each slot and config dir beneath it is
    /// watched again; a non-recursive watch takes only its own dir, a config
    /// dir there included. Each goes through [`rewatch`], so FSEvents, which
    /// dropped nothing beneath, isn't handed a second copy of a path.
    fn restore_under(&self, w: &mut impl Watches, dir: &Path, mode: RecursiveMode) {
        let recursive = matches!(mode, RecursiveMode::Recursive);
        if recursive {
            for kept in self.recursive().filter(|r| r.starts_with(dir)) {
                rewatch(w, kept, RecursiveMode::Recursive);
            }
            for kept in self.flat().filter(|f| f.starts_with(dir)) {
                rewatch(w, kept, RecursiveMode::NonRecursive);
            }
        }
        for kept in self.config.iter().filter(|c| {
            (if recursive {
                c.starts_with(dir)
            } else {
                *c == dir
            }) && !self.covers(c)
        }) {
            rewatch(w, kept, RecursiveMode::NonRecursive);
        }
    }

    /// Watch exactly `parents` as config dirs. One no longer named is
    /// unwatched, and a new one watched, unless a slot covers it either way;
    /// one that didn't exist last time is tried again.
    fn sync_config(&mut self, w: &mut impl Watches, parents: Vec<PathBuf>) {
        let mut wanted: Vec<PathBuf> = Vec::new();
        for parent in parents {
            if !wanted.contains(&parent) {
                wanted.push(parent);
            }
        }
        let old = std::mem::replace(&mut self.config, wanted);
        for gone in old.iter().filter(|p| !self.config.contains(p)) {
            if !self.covers(gone) {
                w.unwatch(gone);
            }
        }
        let missing = std::mem::take(&mut self.config_missing);
        for new in self
            .config
            .iter()
            .filter(|p| !old.contains(p) || missing.contains(p))
        {
            if self.covers(new) {
                continue;
            }
            if crate::fs::folder_is_there(new) {
                w.watch(new, RecursiveMode::NonRecursive);
            } else {
                self.config_missing.push(new.clone());
            }
        }
    }

    /// The dirs held in `mode`.
    fn held_in(&self, mode: RecursiveMode) -> impl Iterator<Item = &Path> {
        [
            &self.listing,
            &self.listing_right,
            &self.git,
            &self.git_right,
            &self.preview,
        ]
        .into_iter()
        .chain(&self.aboves)
        .flatten()
        .filter(move |held| held.mode == mode)
        .map(|held| held.dir.as_path())
    }

    /// The dirs watched with all that is beneath them.
    fn recursive(&self) -> impl Iterator<Item = &Path> {
        self.held_in(RecursiveMode::Recursive)
    }

    /// The dirs watched alone.
    fn flat(&self) -> impl Iterator<Item = &Path> {
        self.held_in(RecursiveMode::NonRecursive)
    }

    /// Whether a slot covers `dir`: holds it, or holds a dir above it
    /// recursively. A covered dir is never watched or unwatched on its own:
    /// a second watch on one path replaces the first's mode, and unwatching a
    /// dir a recursive watch walked into cuts a hole in it.
    fn covers(&self, dir: &Path) -> bool {
        self.recursive().any(|r| dir.starts_with(r)) || self.flat().any(|f| f == dir)
    }
}

/// Watch `dir` afresh: dropped first, so a backend that kept it (FSEvents,
/// which appends a path on each `watch`) holds one copy, not two.
fn rewatch(w: &mut impl Watches, dir: &Path, mode: RecursiveMode) {
    w.unwatch(dir);
    w.watch(dir, mode);
}

/// The parent dir to watch for a vertical-split `preview` file, or `None` when
/// no separate watch is needed. Returns the preview's parent — but only when it
/// lies OUTSIDE the recursive listing watch (`new_dir`): a parent at or under
/// the listing dir already gets the file's events from that recursive watch, and
/// double-watching the same dir then unwatching one of them can interfere on
/// inotify. So this covers only a preview whose file lives outside the cwd (e.g.
/// after browsing away with the split still open).
fn preview_parent_to_watch(preview: Option<&Path>, new_dir: &Path) -> Option<PathBuf> {
    preview
        .and_then(Path::parent)
        .filter(|pp| !pp.starts_with(new_dir))
        .map(Path::to_path_buf)
}

#[cfg(test)]
mod tests {
    use super::{
        Message, Slots, Watches, gather, is_of_the_own_log, is_readonly_access,
        preview_parent_to_watch,
    };
    use notify::event::{AccessKind, AccessMode, CreateKind, DataChange, MetadataKind, ModifyKind};
    use notify::{EventKind, RecursiveMode};
    use std::collections::HashMap;
    use std::path::{Path, PathBuf};

    /// Once a listing is watched the worker says so, so that what changed
    /// before it was is looked for.
    #[test]
    fn the_worker_says_when_a_listing_is_watched() {
        let tmp = tempfile::tempdir().unwrap();
        let (heard, _events) = std::sync::mpsc::channel();
        let (say, said) = std::sync::mpsc::channel();
        let notes = super::WakingSender::new(say, std::sync::Arc::new(|| {}));
        let worker = super::spawn_watch_worker(&heard, Vec::new(), notes).expect("a watcher");
        let asked = super::WatchCommand::SyncListing {
            number: 7,
            dir: tmp.path().to_path_buf(),
            gitdir: None,
            dir_right: None,
            gitdir_right: None,
            preview: None,
        };
        worker.send(asked).unwrap();
        // The worker ends with its last command's note sent.
        drop(worker);
        let listed = super::WatchNote::Listening {
            number: 7,
            listed: vec![tmp.path().to_path_buf()],
        };
        assert!(said.iter().any(|note| note == listed));
    }

    /// The folders of the config files are watched from the start, one of which
    /// may be on a disk that doesn't answer: the loop doesn't wait for it.
    #[test]
    fn a_dead_config_folder_holds_the_worker_and_not_the_start() {
        let tmp = tempfile::tempdir().unwrap();
        let slow = crate::fs::read_watch::ReadWatch::holding_looks(tmp.path());
        let (heard, _events) = std::sync::mpsc::channel();
        let (say, _said) = std::sync::mpsc::channel();
        let notes = super::WakingSender::new(say, std::sync::Arc::new(|| {}));
        let parents = vec![tmp.path().to_path_buf()];
        let worker = super::spawn_watch_worker(&heard, parents, notes).expect("a watcher");
        slow.until_held();
        assert_eq!(slow.reads_on_this_thread(), 0);
        drop(worker);
    }

    /// The first event reaches the loop at once, and those that come while it
    /// is left alone reach it together, in order.
    #[test]
    fn events_gather_between_one_burst_and_the_next() {
        let (out, loop_rx) = std::sync::mpsc::channel();
        let (resting, rests) = std::sync::mpsc::channel();
        let (wake, woken) = std::sync::mpsc::channel::<()>();
        let events = gather(out, move || {
            let _ = resting.send(());
            let _ = woken.recv();
        });
        let send = |name: &str| {
            let event = notify::Event::new(EventKind::Any).add_path(name.into());
            events.send(Message::FsEvent(event)).unwrap();
        };
        let came = || -> Vec<PathBuf> {
            (loop_rx.try_iter())
                .map(|message| match message {
                    Message::FsEvent(event) => event.paths[0].clone(),
                    _ => panic!("no event"),
                })
                .collect()
        };
        let rested = || {
            let every = std::time::Duration::from_millis(1);
            crate::patience::until("the burst to end", every, || rests.try_recv().is_ok());
        };
        send("a");
        rested();
        assert_eq!(came(), [Path::new("a")], "held back");
        send("b");
        send("c");
        assert_eq!(came(), [] as [PathBuf; 0], "one at a time");
        wake.send(()).unwrap();
        rested();
        assert_eq!(came(), [Path::new("b"), Path::new("c")]);
    }

    /// A watcher that keeps one watch per path, as `notify` does.
    #[derive(Default)]
    struct OnePerPath(HashMap<PathBuf, RecursiveMode>);

    impl Watches for OnePerPath {
        fn watch(&mut self, dir: &Path, mode: RecursiveMode) -> bool {
            self.0.insert(dir.to_path_buf(), mode);
            true
        }

        fn unwatch(&mut self, dir: &Path) {
            self.0.remove(dir);
        }
    }

    fn listing_at(slots: &mut Slots, w: &mut impl Watches, dir: &Path) {
        slots.sync_listing(w, dir, None, None, None, None);
    }

    /// A watcher with inotify's semantics, as `notify` drives it: one watch
    /// per path, a recursive watch standing for every dir beneath it, and
    /// unwatching a dir watched recursively, or one a recursive watch walked
    /// into, dropping every watch at or beneath it.
    #[derive(Default)]
    struct Inotify {
        watches: HashMap<PathBuf, RecursiveMode>,
        /// Dirs beneath a recursive watch that lost theirs.
        holes: Vec<PathBuf>,
    }

    impl Inotify {
        fn walked_into(&self, dir: &Path) -> bool {
            self.watches
                .iter()
                .any(|(d, m)| *m == RecursiveMode::Recursive && dir.starts_with(d) && d != dir)
        }

        /// Whether an event in `dir` reaches the watcher.
        fn hears(&self, dir: &Path) -> bool {
            self.watches.contains_key(dir)
                || (self
                    .watches
                    .iter()
                    .any(|(d, m)| *m == RecursiveMode::Recursive && dir.starts_with(d))
                    && !self.holes.iter().any(|h| dir.starts_with(h)))
        }
    }

    impl Watches for Inotify {
        fn watch(&mut self, dir: &Path, mode: RecursiveMode) -> bool {
            self.holes.retain(|h| match mode {
                RecursiveMode::Recursive => !h.starts_with(dir),
                RecursiveMode::NonRecursive => h != dir,
            });
            self.watches.insert(dir.to_path_buf(), mode);
            true
        }

        fn unwatch(&mut self, dir: &Path) {
            let walked_into = self.walked_into(dir);
            if walked_into || self.watches.get(dir) == Some(&RecursiveMode::Recursive) {
                self.watches.retain(|d, _| !d.starts_with(dir));
                if walked_into {
                    self.holes.push(dir.to_path_buf());
                }
            } else {
                self.watches.remove(dir);
            }
        }
    }

    /// A start dir dropped from the config dirs while a column's recursive
    /// watch covers it (`h` up from it, then `gS` there) is left to that
    /// watch: unwatching it would cut a hole in the column's tree.
    #[test]
    fn a_config_dir_a_listing_covers_is_never_unwatched_on_its_own() {
        let tmp = tempfile::tempdir().unwrap();
        let (src, repo) = (tmp.path().to_path_buf(), tmp.path().join("repo"));
        std::fs::create_dir(&repo).unwrap();
        let (mut slots, mut w) = (Slots::default(), Inotify::default());
        slots.sync_config(&mut w, vec![repo.clone()]);
        listing_at(&mut slots, &mut w, &repo);
        listing_at(&mut slots, &mut w, &src);
        slots.sync_config(&mut w, vec![src.clone()]);
        assert!(w.hears(&repo.join("deep")), "a hole in the column's tree");
    }

    /// Leaving a dir watched recursively (`~`) puts back every config watch
    /// beneath it, not only one on the dir itself.
    #[test]
    fn leaving_a_dir_puts_back_the_config_watches_beneath_it() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        let (lua, proj, elsewhere) = (
            home.join("config"),
            home.join("proj"),
            tmp.path().join("elsewhere"),
        );
        for d in [&lua, &proj, &elsewhere] {
            std::fs::create_dir_all(d).unwrap();
        }
        let (mut slots, mut w) = (Slots::default(), Inotify::default());
        slots.sync_config(&mut w, vec![home.clone(), lua.clone(), proj.clone()]);
        listing_at(&mut slots, &mut w, &home);
        listing_at(&mut slots, &mut w, &elsewhere);
        for dir in [&home, &lua, &proj] {
            assert!(w.hears(dir), "{} went unwatched", dir.display());
        }
    }

    /// The listing leaving the repo root (`l` into `src`) unwatches it, which
    /// on inotify takes the gitdir's watch beneath it: the gitdir is watched
    /// again.
    #[test]
    fn a_gitdir_beneath_a_dir_the_listing_leaves_is_watched_again() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().to_path_buf();
        let (git, src) = (repo.join(".git"), repo.join("src"));
        for d in [&git, &src] {
            std::fs::create_dir(d).unwrap();
        }
        let (mut slots, mut w) = (Slots::default(), Inotify::default());
        slots.sync_listing(&mut w, &repo, Some(&git), None, None, None);
        slots.sync_listing(&mut w, &src, Some(&git), None, None, None);
        assert!(w.hears(&git), "index and HEAD changes go unheard");
    }

    /// Column `a` leaving a dir column `b` stands beneath takes `b`'s
    /// watches on inotify: `b`'s tree is watched again.
    #[test]
    fn a_column_beneath_a_dir_another_column_leaves_is_watched_again() {
        let tmp = tempfile::tempdir().unwrap();
        let (outer, inner) = (tmp.path().to_path_buf(), tmp.path().join("inner"));
        let elsewhere = tempfile::tempdir().unwrap();
        std::fs::create_dir(&inner).unwrap();
        let (mut slots, mut w) = (Slots::default(), Inotify::default());
        slots.sync_listing(&mut w, &outer, None, Some(&inner), None, None);
        slots.sync_listing(&mut w, elsewhere.path(), None, Some(&inner), None, None);
        assert!(w.hears(&inner.join("deep")), "column b's tree went deaf");
    }

    /// A watcher with FSEvents' list semantics, as `notify` drives it: each
    /// `watch` appends its path, and `unwatch` drops every copy. `calls`
    /// logs every `watch`, kept or not.
    #[derive(Default)]
    struct FsEvents {
        paths: Vec<(PathBuf, RecursiveMode)>,
        calls: Vec<PathBuf>,
    }

    impl Watches for FsEvents {
        fn watch(&mut self, dir: &Path, mode: RecursiveMode) -> bool {
            self.paths.push((dir.to_path_buf(), mode));
            self.calls.push(dir.to_path_buf());
            true
        }

        fn unwatch(&mut self, dir: &Path) {
            self.paths.retain(|(d, _)| d != dir);
        }
    }

    /// Leaving and coming back to a dir over and over hands FSEvents one copy
    /// of each path beneath it, however many times it was put back.
    #[test]
    fn putting_watches_back_hands_fsevents_no_second_copy() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().to_path_buf();
        let (git, src) = (repo.join(".git"), repo.join("src"));
        for d in [&git, &src] {
            std::fs::create_dir(d).unwrap();
        }
        let (mut slots, mut w) = (Slots::default(), FsEvents::default());
        for _ in 0..3 {
            slots.sync_listing(&mut w, &repo, Some(&git), None, None, None);
            slots.sync_listing(&mut w, &src, Some(&git), None, None, None);
        }
        let copies = w.paths.iter().filter(|(d, _)| *d == git).count();
        assert_eq!(copies, 1, "{:?}", w.paths);
    }

    /// A non-recursive slot letting go of a dir (the preview's parent, above
    /// the listing) takes no watch beneath it, so the listing isn't walked
    /// again.
    #[test]
    fn a_flat_slot_letting_go_walks_no_listing_again() {
        let tmp = tempfile::tempdir().unwrap();
        let (parent, listing) = (tmp.path().to_path_buf(), tmp.path().join("listing"));
        std::fs::create_dir(&listing).unwrap();
        let preview = parent.join("doc.md");
        let (mut slots, mut w) = (Slots::default(), FsEvents::default());
        slots.sync_listing(&mut w, &listing, None, None, None, Some(&preview));
        slots.sync_listing(&mut w, &listing, None, None, None, None);
        let walks = w.calls.iter().filter(|d| **d == listing).count();
        assert_eq!(walks, 1, "the listing was walked again: {:?}", w.calls);
    }

    /// Column `b` in a dir inside column `a`'s tree: when `b` leaves, `a`'s
    /// tree stays whole, since unwatching a dir a recursive watch walked into
    /// cuts a hole in it.
    #[test]
    fn a_column_leaving_a_dir_inside_another_columns_tree_leaves_it_whole() {
        let tmp = tempfile::tempdir().unwrap();
        let (outer, inner) = (tmp.path().to_path_buf(), tmp.path().join("inner"));
        let elsewhere = tempfile::tempdir().unwrap();
        std::fs::create_dir(&inner).unwrap();
        let (mut slots, mut w) = (Slots::default(), Inotify::default());
        slots.sync_listing(&mut w, &outer, None, Some(&inner), None, None);
        slots.sync_listing(&mut w, &outer, None, Some(elsewhere.path()), None, None);
        assert!(w.hears(&inner.join("deep")), "column a's tree has a hole");
    }

    /// A project's start dir is a config dir, and a column stands in it at
    /// first. Moving the column away unwatches the dir, which takes the config
    /// watch with it, so the config watch is put back.
    #[test]
    fn a_config_dir_a_listing_leaves_is_watched_again() {
        let tmp = tempfile::tempdir().unwrap();
        let (start, elsewhere) = (tmp.path().join("start"), tmp.path().join("elsewhere"));
        for d in [&start, &elsewhere] {
            std::fs::create_dir(d).unwrap();
        }
        let (mut slots, mut w) = (Slots::default(), OnePerPath::default());
        slots.sync_config(&mut w, vec![start.clone()]);
        listing_at(&mut slots, &mut w, &start);
        listing_at(&mut slots, &mut w, &elsewhere);
        assert_eq!(w.0.get(&start), Some(&RecursiveMode::NonRecursive));
        assert_eq!(w.0.get(&elsewhere), Some(&RecursiveMode::Recursive));
    }

    /// A config dir a column stands in keeps the column's recursive watch: a
    /// non-recursive config watch over it would stop events from below.
    #[test]
    fn a_config_dir_a_listing_holds_keeps_its_recursive_watch() {
        let tmp = tempfile::tempdir().unwrap();
        let start = tmp.path().to_path_buf();
        let (mut slots, mut w) = (Slots::default(), OnePerPath::default());
        listing_at(&mut slots, &mut w, &start);
        slots.sync_config(&mut w, vec![start.clone()]);
        assert_eq!(w.0.get(&start), Some(&RecursiveMode::Recursive));
    }

    /// A config dir that doesn't exist yet is watched on the first resend
    /// after it does, though the set sent is the same.
    #[test]
    fn a_config_dir_made_later_is_watched_on_a_resend() {
        let tmp = tempfile::tempdir().unwrap();
        let later = tmp.path().join("later");
        let (mut slots, mut w) = (Slots::default(), OnePerPath::default());
        slots.sync_config(&mut w, vec![later.clone()]);
        assert_eq!(w.0.get(&later), None);
        std::fs::create_dir(&later).unwrap();
        slots.sync_config(&mut w, vec![later.clone()]);
        assert_eq!(w.0.get(&later), Some(&RecursiveMode::NonRecursive));
    }

    /// A watcher that takes no watch: the user's budget is spent.
    struct Refuses;

    impl Watches for Refuses {
        fn watch(&mut self, _: &Path, _: RecursiveMode) -> bool {
            false
        }

        fn unwatch(&mut self, _: &Path) {}
    }

    /// A listing that took no watch at all is said to be unheard, so a step
    /// into a folder beneath it looks for what changed there.
    #[test]
    fn a_listing_that_took_no_watch_is_said_to_be_unheard() {
        let tmp = tempfile::tempdir().unwrap();
        let (left, right) = (tmp.path().join("left"), tmp.path().join("right"));
        for d in [&left, &right] {
            std::fs::create_dir(d).unwrap();
        }
        let mut slots = Slots::default();
        slots.sync_listing(&mut Refuses, &left, None, Some(&right), None, None);
        let unheard = [&left, &right].map(|d| (d.clone(), false)).to_vec();
        assert_eq!(slots.reach(), super::WatchReach(unheard));
    }

    /// A config dir no longer named is unwatched, unless a column stands in it.
    #[test]
    fn a_config_dir_no_longer_named_is_unwatched_unless_a_listing_holds_it() {
        let tmp = tempfile::tempdir().unwrap();
        let (gone, held) = (tmp.path().join("gone"), tmp.path().join("held"));
        for d in [&gone, &held] {
            std::fs::create_dir(d).unwrap();
        }
        let (mut slots, mut w) = (Slots::default(), OnePerPath::default());
        slots.sync_config(&mut w, vec![gone.clone(), held.clone()]);
        listing_at(&mut slots, &mut w, &held);
        slots.sync_config(&mut w, Vec::new());
        assert_eq!(w.0.get(&gone), None);
        assert_eq!(w.0.get(&held), Some(&RecursiveMode::Recursive));
    }
    #[test]
    fn readonly_access_events_are_dropped() {
        // The inotify `IN_OPEN` / `IN_CLOSE_NOWRITE` storm: pure reads.
        assert!(is_readonly_access(EventKind::Access(AccessKind::Open(
            AccessMode::Any
        ))));
        assert!(is_readonly_access(EventKind::Access(AccessKind::Read)));
        assert!(is_readonly_access(EventKind::Access(AccessKind::Close(
            AccessMode::Read
        ))));
    }

    /// A write to this spyc's own debug log is no news, by whatever path it is
    /// named. All else is: what comes with it, another spyc's log, and what
    /// removes or renames it.
    #[test]
    fn only_a_write_to_the_own_log_is_no_news() {
        let log = |path: &Path| path.ends_with("spyc-debug-7.log");
        let event = |kind, names: &[&str]| {
            let event = notify::Event::new(kind);
            let add = |event: notify::Event, name| event.add_path(PathBuf::from("/a").join(name));
            names.iter().fold(event, add)
        };
        let written = EventKind::Modify(ModifyKind::Data(DataChange::Any));
        let made = EventKind::Create(CreateKind::File);
        let own = "link/spyc-debug-7.log";
        assert!(is_of_the_own_log(&event(written, &[own]), log));
        assert!(is_of_the_own_log(&event(made, &[own]), log));
        for (kind, names) in [
            (written, &[own, "b.txt"][..]),
            (written, &["spyc-debug-8.log"]),
            (written, &[]),
            (EventKind::Remove(notify::event::RemoveKind::File), &[own]),
            (
                EventKind::Modify(ModifyKind::Name(notify::event::RenameMode::Any)),
                &[own],
            ),
        ] {
            assert!(!is_of_the_own_log(&event(kind, names), log), "{names:?}");
        }
        let missed = event(EventKind::Other, &[own]).set_flag(notify::event::Flag::Rescan);
        assert!(!is_of_the_own_log(&missed, log), "events were dropped");
        assert!(!is_of_the_own_log(&event(written, &[own]), |_| false));
    }

    #[test]
    fn mutating_events_pass_through() {
        // `Access(Close(Write))` is a real write completion — it must survive.
        assert!(!is_readonly_access(EventKind::Access(AccessKind::Close(
            AccessMode::Write
        ))));
        assert!(!is_readonly_access(EventKind::Create(CreateKind::File)));
        assert!(!is_readonly_access(EventKind::Modify(ModifyKind::Data(
            DataChange::Any
        ))));
        assert!(!is_readonly_access(EventKind::Modify(
            ModifyKind::Metadata(MetadataKind::Any)
        )));
        assert!(!is_readonly_access(EventKind::Modify(ModifyKind::Name(
            notify::event::RenameMode::Both
        ))));
    }

    #[test]
    fn no_preview_means_no_watch() {
        assert_eq!(preview_parent_to_watch(None, Path::new("/repo")), None);
    }

    #[test]
    fn preview_under_listing_dir_is_covered_by_recursive_watch() {
        // File directly in the cwd, or in a subdir of it → the recursive
        // listing watch already delivers its events, so no separate watch.
        assert_eq!(
            preview_parent_to_watch(Some(Path::new("/repo/doc.md")), Path::new("/repo")),
            None
        );
        assert_eq!(
            preview_parent_to_watch(Some(Path::new("/repo/docs/sub/doc.md")), Path::new("/repo")),
            None
        );
    }

    #[test]
    fn preview_outside_listing_dir_watches_its_parent() {
        // Browsed away with the split still open: the file's dir is no longer
        // under the listing watch, so watch its parent non-recursively.
        assert_eq!(
            preview_parent_to_watch(Some(Path::new("/other/place/doc.md")), Path::new("/repo")),
            Some(PathBuf::from("/other/place"))
        );
    }
}
