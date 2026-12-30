//! Reading a column's folder again, on a worker, where a change in it may have
//! gone unheard (#60): on the way back to a project, at `^L`, where the watcher
//! dropped events, and between a folder's read and the watch on it. And where
//! one was heard in the column without the keyboard.
//!
//! That last gap is there each time a column goes to a folder outside the one
//! it was in, since the watch follows the column and may take a while to walk a
//! large tree. So the watcher says when it listens
//! ([`WatchNote::Listening`](crate::app::watch::WatchNote::Listening)), by the
//! number it was asked with, as its word on a folder may come after the column
//! has left it and gone back. A worker then compares the folder's own time with
//! the one it had before it was read, and reads the names again only where the
//! two differ. An edit to a file there leaves the folder's time as it was: the
//! new size shows at the next refresh.
//!
//! One read of a folder is out at a time, so a disk that doesn't answer has one
//! thread waiting on it however often it is asked for.

use std::path::{Path, PathBuf};

use crate::app::file_ops::FileOp;
use crate::app::state::Side;
use crate::app::{App, RunCtx};
use crate::fs::Listing;

/// Which folders a worker reads again.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Reread {
    /// One whose time isn't the one the column's listing goes by.
    IfChanged,
    Always,
}

/// A read out for a column of the project.
pub(in crate::app) struct Relist {
    side: Side,
    dir: PathBuf,
    which: Reread,
    /// The column's count of listings as it was asked for.
    installs: u64,
    /// Asked for again since.
    again: Option<Reread>,
}

impl App {
    /// Read the folder `side` shows again.
    pub(in crate::app) fn reread(&mut self, side: Side, which: Reread) {
        let col = self.state.col(side);
        if col.is_far() {
            return;
        }
        let dir = col.listing.dir.clone();
        let (installs, as_of) = (col.installs, col.listing.as_of);
        let relists = &mut self.runtime.project_mut().relists;
        if let Some(out) = relists.iter_mut().find(|r| r.side == side && r.dir == dir) {
            out.again = out.again.max(Some(which));
            return;
        }
        relists.push(Relist {
            side,
            dir: dir.clone(),
            which,
            installs,
            again: None,
        });
        let unless = as_of.filter(|_| which == Reread::IfChanged);
        self.spawn_file_op(FileOp::Relist { side, dir, unless });
    }

    /// Land what [`Self::reread`] asked for: `None` where the folder is as the
    /// column lists it.
    pub(in crate::app) fn land_relist(
        &mut self,
        side: Side,
        dir: &Path,
        read: Option<Result<Listing, String>>,
    ) {
        let relists = &mut self.runtime.project_mut().relists;
        let at = relists.iter().position(|r| r.side == side && r.dir == dir);
        let Some(out) = at.map(|at| relists.swap_remove(at)) else {
            return;
        };
        if self
            .state
            .get_col(side)
            .is_none_or(|c| c.listing.dir != dir)
        {
            return;
        }
        let mut again = out.again;
        match read {
            None => {}
            // Nothing tells which of the two is newer.
            Some(Ok(_)) if self.state.col(side).installs != out.installs => {
                again = Some(Reread::Always);
            }
            Some(Ok(listing)) => {
                // Whoever has a folder read whatever its time sees to its git
                // markers.
                self.state.col_mut(side).git_cache.pending_worktree_rewalk |=
                    out.which == Reread::IfChanged;
                self.state.install_relisted(side, listing);
                self.view.project_mut().context_dirty = true;
            }
            Some(Err(e)) => {
                crate::spyc_debug!("relist: reading {side:?}'s directory failed: {e}");
                self.state.check_columns();
            }
        }
        if let Some(which) = again {
            self.reread(side, which);
        }
    }

    /// `^L`: read each column in view again. A folder inside an archive is
    /// listed from its index, and one that opens is being read.
    pub(in crate::app) fn reread_columns(&mut self) {
        for side in self.state.active_sides() {
            if self.state.dir_on_disk(side).is_some() && !self.state.col(side).unread {
                self.reread(side, Reread::Always);
            }
        }
    }

    /// The watcher's refresh, for a column without the keyboard: read each
    /// again in which a change was heard. Its git markers are walked at the next
    /// poll, which the change flagged them for. The one with the keyboard has a
    /// read of its own (`App::spawn_listing_refresh`).
    pub(in crate::app) fn reread_heard(&mut self) {
        let focused = self.state.focused_side();
        for side in self.state.active_sides() {
            let col = self.state.col_mut(side);
            if !std::mem::take(&mut col.heard) || side == focused || col.unread {
                continue;
            }
            let dir = col.listing.dir.clone();
            if !self.state.mounts.contains(&dir) && !self.state.mounts.is_reading_again(&dir) {
                self.reread(side, Reread::Always);
            }
        }
    }

    /// Look for what changed in each folder a column came to before it was
    /// watched, once it is, or at once with no watcher.
    pub(in crate::app) fn settle_unwatched(&mut self, ctx: &RunCtx) {
        for side in self.state.active_sides() {
            let col = self.state.col(side);
            if !col.unwatched || col.unread {
                continue;
            }
            let Some(dir) = self.state.dir_on_disk(side) else {
                continue;
            };
            if ctx.watch_tx.is_none() || self.runtime.listing_refresh.listening.contains(&dir) {
                self.state.col_mut(side).unwatched = false;
                self.reread(side, Reread::IfChanged);
            }
        }
    }
}
