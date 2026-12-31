//! How many reads of folders and files may wait on disks that don't answer
//! (#60, #2837). What is said here of a folder goes for a file too. A read that
//! has begun can't be stopped, so each opening given up leaves its thread until
//! the disk answers. A few are let out for one folder, since a share that was
//! mounted again answers a new read and never the old ones. A further try then
//! starts none: it takes what the newest of them finds. Past [`MOST`] over every
//! folder, one that would need a read of its own fails at once and says why. An
//! agent's fails sooner, past [`AGENTS_MOST`] of theirs, so that agents alone
//! can't use up the reads the user needs.

use super::Reread;
use crate::app::file_ops::{FileOp, FileOutcome};
use crate::app::state::ProjectId;
use crate::app::state::folder::{FolderAsked, FolderOpen};
use crate::app::{App, Wake};
use crate::remote::files::{Coming, Tell};

/// The reads let out for one folder.
const FOR_ONE_FOLDER: usize = 4;

/// The reads let out in all.
const MOST: usize = 32;

/// The reads of those that agents may have out.
const AGENTS_MOST: usize = 16;

/// A folder read a worker has.
pub(in crate::app) struct ReadOut {
    /// The number of the opening it was begun for, which it lands with.
    number: u64,
    /// The opening that waits on it.
    serves: u64,
    project: ProjectId,
    asked: Option<FolderAsked>,
    /// An agent asked.
    agents: bool,
    /// It is of a file to be downloaded, this large.
    to_download: Option<u64>,
}

impl App {
    /// The read to start for `open`, if it is to have one of its own.
    pub(in crate::app) fn let_out(&mut self, open: Box<FolderOpen>) -> Option<Box<FolderOpen>> {
        let (project, number) = (self.state.active, open.number);
        let asked = open.asked();
        let same =
            |read: &ReadOut| asked.is_some() && read.asked == asked && read.project == project;
        let reads = &self.runtime.listing_refresh.out;
        let out = reads.iter().filter(|read| same(read)).count();
        let agents = self.an_agent_asked(number);
        let agents_out = reads.iter().filter(|read| read.agents).count();
        let most = if agents && agents_out >= AGENTS_MOST {
            Some(AGENTS_MOST)
        } else {
            (reads.len() >= MOST).then_some(MOST)
        };
        let full = most.is_some();
        let given_up = reads
            .iter()
            .rposition(|read| same(read) && !self.is_awaited(project, read.serves));
        if let Some(at) = given_up.filter(|_| full || out >= FOR_ONE_FOLDER) {
            let read = &mut self.runtime.listing_refresh.out[at];
            read.serves = number;
            if let Some(size) = read.to_download {
                self.note_download(number, size);
            }
            // It began before this was asked for.
            for side in self.state.active_sides() {
                let opening = self.state.col_mut(side).opening.as_mut();
                if let Some(opening) = opening.filter(|o| o.is(number)) {
                    opening.unheard = true;
                }
            }
            return None;
        }
        if let Some(most) = most {
            let why =
                format!("{most} folders or files haven't answered: try again once their disk does");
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
            agents,
            to_download: None,
        });
        Some(open)
    }

    /// The read of `open`, which says so first if its file has to be downloaded,
    /// and as it goes how much of a picture has come from another host.
    pub(in crate::app) fn telling(&self, mut open: Box<FolderOpen>) -> FileOp {
        let (project, number) = (self.state.active, open.number);
        let results = || {
            self.runtime
                .file_results
                .sender(self.runtime.pane_wake_tx.clone(), Wake::FileOp)
        };
        let (to_download, coming) = (results(), results());
        open.tells(Box::new(move |size| {
            let _ = to_download.send((project, FileOutcome::NotHere { number, size }));
        }));
        open.tells_far(Tell(Some(Box::new(move |so_far| {
            let _ = coming.send((project, FileOutcome::Coming { number, so_far }));
        }))));
        FileOp::OpenFolder(open)
    }

    /// Whether opening `number` of `project`, or a file beside, still waits.
    fn is_awaited(&self, project: ProjectId, number: u64) -> bool {
        let views = self.view.project_by_id(project);
        let mut beside = views
            .into_iter()
            .flat_map(|v| v.beside.iter().chain(&v.turning));
        self.state.is_opening(project, number) || beside.any(|beside| beside.is(number))
    }

    /// The read `number` is of a file to be downloaded: what waits on it says so.
    pub(in crate::app) fn heard_not_here(&mut self, number: u64, size: u64) {
        let reads = &mut self.runtime.listing_refresh.out;
        if let Some(read) = reads.iter_mut().find(|read| read.number == number) {
            read.to_download = Some(size);
            let serves = read.serves;
            self.note_download(serves, size);
        }
    }

    /// This much has come of the picture that opening `number` reads.
    pub(in crate::app) fn heard_coming(&mut self, number: u64, so_far: Coming) {
        for side in self.state.active_sides() {
            let opening = self.state.col_mut(side).opening.as_mut();
            if let Some(opening) = opening.filter(|o| o.is(number)) {
                opening.coming = Some(so_far);
            }
        }
    }

    fn note_download(&mut self, number: u64, size: u64) {
        for side in self.state.active_sides() {
            let opening = self.state.col_mut(side).opening.as_mut();
            if let Some(opening) = opening.filter(|o| o.is(number)) {
                opening.to_download = Some(size);
            }
        }
        let project = self.view.project_mut();
        for beside in project.beside.iter_mut().chain(&mut project.turning) {
            if beside.is(number) {
                beside.to_download = Some(size);
            }
        }
        self.say_turning();
    }

    /// Whether opening `number` of the project in hand is an agent's.
    fn an_agent_asked(&self, number: u64) -> bool {
        let mut openings = self
            .state
            .active_sides()
            .filter_map(|side| self.state.col(side).opening.as_ref());
        openings.any(|o| o.is(number) && (o.want.agents || !o.users))
    }

    /// `outcome`, with a folder's read under the number of the opening that
    /// waits on it.
    pub(in crate::app) fn for_its_opening(&mut self, outcome: FileOutcome) -> FileOutcome {
        let FileOutcome::FolderOpened { number, read } = outcome else {
            return outcome;
        };
        let reads = &mut self.runtime.listing_refresh.out;
        let at = reads.iter().position(|read| read.number == number);
        let out = at.map(|at| reads.remove(at));
        if out.as_ref().is_some_and(|out| out.to_download.is_some()) && read.is_ok() {
            self.reread_what_was_away();
        }
        let number = out.map_or(number, |out| out.serves);
        FileOutcome::FolderOpened { number, read }
    }

    /// A file has been downloaded: read the folders again that show one as not
    /// here, for its mark to go. The time of its folder stays, and nothing says
    /// that the watch hears of it.
    fn reread_what_was_away(&mut self) {
        for side in self.state.active_sides() {
            let col = self.state.col(side);
            if !col.unread && col.listing.entries.iter().any(|entry| entry.away) {
                self.reread(side, Reread::Always);
            }
        }
    }
}
