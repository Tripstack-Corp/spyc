//! How many folder reads may wait on disks that don't answer (#60). A read that
//! has begun can't be stopped, so each opening given up leaves its thread until
//! the disk answers. A few are let out for one folder, since a share that was
//! mounted again answers a new read and never the old ones. A further try then
//! starts none: it takes what the newest of them finds. Past [`MOST`] over every
//! folder, one that would need a read of its own fails at once and says why.

use crate::app::file_ops::{FileOp, FileOutcome};
use crate::app::state::ProjectId;
use crate::app::state::folder::{FolderAsked, FolderOpen};
use crate::app::{App, Wake};

/// The reads let out for one folder.
const FOR_ONE_FOLDER: usize = 4;

/// The reads let out in all.
const MOST: usize = 32;

/// A folder read a worker has.
pub(in crate::app) struct ReadOut {
    /// The number of the opening it was begun for, which it lands with.
    number: u64,
    /// The opening that waits on it.
    serves: u64,
    project: ProjectId,
    asked: Option<FolderAsked>,
}

impl App {
    /// The read to start for `open`, if it is to have one of its own.
    pub(in crate::app) fn let_out(&mut self, open: Box<FolderOpen>) -> Option<FileOp> {
        let (project, number) = (self.state.active, open.number);
        let asked = open.asked();
        let same =
            |read: &ReadOut| asked.is_some() && read.asked == asked && read.project == project;
        let reads = &self.runtime.listing_refresh.out;
        let out = reads.iter().filter(|read| same(read)).count();
        let full = reads.len() >= MOST;
        let given_up = reads
            .iter()
            .rposition(|read| same(read) && !self.state.is_opening(project, read.serves));
        if let Some(at) = given_up.filter(|_| full || out >= FOR_ONE_FOLDER) {
            self.runtime.listing_refresh.out[at].serves = number;
            // It began before this was asked for.
            for side in self.state.active_sides() {
                let opening = self.state.col_mut(side).opening.as_mut();
                if let Some(opening) = opening.filter(|o| o.is(number)) {
                    opening.unheard = true;
                }
            }
            return None;
        }
        if full {
            let why = format!("{MOST} folders haven't answered: try again once their disk does");
            let read = Err(why);
            let results = self
                .runtime
                .file_results
                .sender(self.runtime.pane_wake_tx.clone(), Wake::FileOp);
            let _ = results.send((project, FileOutcome::FolderOpened { number, read }));
            return None;
        }
        self.runtime.listing_refresh.out.push(ReadOut {
            number,
            serves: number,
            project,
            asked,
        });
        Some(FileOp::OpenFolder(open))
    }

    /// `outcome`, with a folder's read under the number of the opening that
    /// waits on it.
    pub(in crate::app) fn for_its_opening(&mut self, outcome: FileOutcome) -> FileOutcome {
        let FileOutcome::FolderOpened { number, read } = outcome else {
            return outcome;
        };
        let reads = &mut self.runtime.listing_refresh.out;
        let at = reads.iter().position(|read| read.number == number);
        let number = at.map_or(number, |at| reads.remove(at).serves);
        FileOutcome::FolderOpened { number, read }
    }
}
