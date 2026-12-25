//! What a listing's recursive watch may take of the user's inotify budget.
//!
//! On Linux a recursive watch is one inotify watch for each directory, out of
//! a budget (`fs.inotify.max_user_watches`) every program the user runs
//! shares: a home watched whole can leave none for the rest (#888). So the
//! directories are counted first, and past [`bound`] the listing is watched at
//! its top alone. [`Growth`] is how a tree that grows under its watch is
//! counted again. FSEvents watches a tree of any size as one path, so macOS
//! has no bound.

use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use notify::event::{CreateKind, ModifyKind, RenameMode};
use notify::{ErrorKind, Event, EventKind};

/// The most directories one listing's watch takes, however large the budget.
const MOST: usize = 16_384;

/// The share of the user's budget one listing's watch may take.
const SHARE: usize = 8;

/// The most directories a listing's watch may take, or `None` where a watch
/// costs the same whatever it covers.
pub(super) fn bound() -> Option<usize> {
    if !cfg!(target_os = "linux") {
        return None;
    }
    let budget = std::fs::read_to_string("/proc/sys/fs/inotify/max_user_watches")
        .ok()
        .and_then(|budget| budget.trim().parse::<usize>().ok());
    Some(budget.map_or(MOST, |budget| (budget / SHARE).clamp(1, MOST)))
}

/// How many directories a recursive watch of `dir` takes, itself included,
/// through links to directories as `notify` walks them. The count stops one
/// past `most`.
pub(super) fn directories(dir: &Path, most: usize) -> usize {
    ignore::WalkBuilder::new(dir)
        .standard_filters(false)
        .follow_links(true)
        .build()
        .filter_map(Result::ok)
        .filter(|entry| entry.file_type().is_some_and(|kind| kind.is_dir()))
        .take(most + 1)
        .count()
}

/// The directories made under the recursive watches since the worker began,
/// and how many there may be before the trees are counted again.
pub(super) struct Growth {
    made: AtomicUsize,
    /// The `made` at which to ask for a count; `usize::MAX` when none is
    /// wanted, as when one has been asked for.
    ask_at: AtomicUsize,
    /// A watch was refused since the last count: the user's budget is spent.
    ran_out: AtomicBool,
}

impl Default for Growth {
    fn default() -> Self {
        Self {
            made: AtomicUsize::new(0),
            ask_at: AtomicUsize::new(usize::MAX),
            ran_out: AtomicBool::new(false),
        }
    }
}

impl Growth {
    /// Take note of what the watcher reports. Whether the trees are to be
    /// counted again now, said once until they have been.
    pub(super) fn saw_growth(&self, heard: &notify::Result<Event>) -> bool {
        let made = match heard {
            Err(e) => {
                let refused = matches!(e.kind, ErrorKind::MaxFilesWatch);
                return refused && !self.ran_out.swap(true, Ordering::AcqRel);
            }
            Ok(ev) => match ev.kind {
                EventKind::Create(CreateKind::Folder) => {
                    self.made.fetch_add(1, Ordering::AcqRel) + 1
                }
                // A directory moved in brings all of its own unannounced.
                EventKind::Modify(ModifyKind::Name(RenameMode::To))
                    if self.wanted() && ev.paths.iter().any(|p| p.is_dir()) =>
                {
                    usize::MAX - 1
                }
                // Folders may be among the events dropped.
                EventKind::Other if ev.need_rescan() => usize::MAX - 1,
                _ => return false,
            },
        };
        made >= self.ask_at.load(Ordering::Acquire)
            && self.ask_at.swap(usize::MAX, Ordering::AcqRel) != usize::MAX
    }

    /// Whether a count may be asked for.
    fn wanted(&self) -> bool {
        self.ask_at.load(Ordering::Acquire) != usize::MAX
    }

    /// How many directories have been made so far.
    pub(super) fn made(&self) -> usize {
        self.made.load(Ordering::Acquire)
    }

    /// Ask for a count once `made` reaches `at`; for none with `None`.
    pub(super) fn ask_at(&self, at: Option<usize>) {
        self.ask_at
            .store(at.unwrap_or(usize::MAX), Ordering::Release);
    }

    /// Whether a watch was refused since this was last asked.
    pub(super) fn take_ran_out(&self) -> bool {
        self.ran_out.swap(false, Ordering::AcqRel)
    }
}
