//! A folder a column is opening, from the request until its read lands (#60).
//!
//! The column keeps showing the folder it is in. What the user types at the
//! list meanwhile is meant for the folder being opened, so it waits in the
//! [`Opening`], and so does what a script or a list of effects asked for after
//! it. An opening ends once: by the landing that names its number, by `Esc`, or
//! by any other move of the column. Whatever lands for one that has ended is
//! dropped, and what waited in it goes with it.

use std::path::{Path, PathBuf};
use std::time::Instant;

use anyhow::Result;
use crossterm::event::Event;

use super::{FolderRead, FolderRequest};
use crate::app::state::{AppState, ProjectId, Side};
use crate::app::{ActivateIntent, Effect};
use crate::lua::LuaRequest;

/// A folder to open, and what to do there.
pub(in crate::app) struct Want {
    /// A relative path starts from the column's folder.
    pub path: PathBuf,
    /// The row to put the cursor on.
    pub focus: Option<PathBuf>,
    /// What to say once it is open.
    pub on_ok: Option<String>,
    /// What a failure's message begins with.
    pub err_prefix: &'static str,
    pub after: After,
}

/// What follows an opening, besides what waits in it.
pub(in crate::app) enum After {
    Stay,
    /// Open this entry of the folder: `Enter` in the inventory, on an item.
    OpenEntry(PathBuf, ActivateIntent),
    /// The path is a link. Open it as a file if it leads to no folder.
    IfAFile(ActivateIntent),
}

/// An opening under way.
pub(in crate::app) struct Opening {
    number: u64,
    pub want: Want,
    /// The user asked, not an agent in a project out of view.
    pub users: bool,
    /// A Lua handler asked, so landing must not fire `dir_changed` at it.
    pub from_lua: bool,
    pub asked: Instant,
    /// The prompt row says so.
    pub shown: bool,
    /// Something changed on disk since, or the user was in another project,
    /// whose folders alone are watched. The read may lack it.
    pub unheard: bool,
    /// The column was given a listing of its own folder since.
    pub relisted: bool,
    /// The keys and pastes typed at the list since, oldest first.
    pub typed: Vec<Event>,
    /// The effects that followed it in its list.
    pub effects: Vec<Effect>,
    /// The requests that followed it in its script.
    pub requests: Vec<LuaRequest>,
}

impl Opening {
    /// Whether anything was asked for since, to follow it.
    pub const fn has_waiting(&self) -> bool {
        !(self.typed.is_empty() && self.effects.is_empty() && self.requests.is_empty())
    }
}

/// Said when what waited for a folder won't be run.
pub(in crate::app) const DROPPED: &str = "what was asked for while a folder opened was dropped";

/// What the openings of folders keep between them.
#[derive(Default)]
pub(in crate::app) struct Folders {
    /// How many have begun: the last one's number.
    pub asked: u64,
    pub typed_ahead: Option<TypedAhead>,
    /// A folder that landed may lack what changed as it opened: the next
    /// refresh reads the columns again.
    pub relist: bool,
}

/// What was typed for a folder that is now open, until the list takes it.
pub(in crate::app) struct TypedAhead {
    pub project: ProjectId,
    pub side: Side,
    pub dir: PathBuf,
    pub events: Vec<Event>,
    /// A file was opened, not a folder: they are for its pager.
    pub to_pager: bool,
    /// A chord was under way as the folder opened, and goes first.
    pub after_a_chord: bool,
}

/// An opening's read, for a worker.
#[derive(Debug)]
pub struct FolderOpen {
    pub number: u64,
    request: FolderRequest,
}

impl FolderOpen {
    /// Blocks for as long as the disk takes ([`FolderRequest::read`]).
    pub fn read(self) -> Result<FolderRead, String> {
        self.request.read().map_err(|e| format!("{e:#}"))
    }
}

impl AppState {
    /// Move `side` into a folder of a mounted archive, whose listing is in the
    /// Model, so that there is nothing to wait for. `false` when `path` is in
    /// none as it is spelled, which a read may still find it to be.
    pub(in crate::app) fn enter_mounted(&mut self, side: Side, path: &Path) -> bool {
        let plain = !path
            .components()
            .any(|part| part == std::path::Component::ParentDir);
        plain && self.chdir_into_mount(side, path)
    }

    /// Begin opening `want` in `side`, in place of any other it was opening.
    /// The read is the caller's to run.
    pub(in crate::app) fn begin_opening(
        &mut self,
        side: Side,
        want: Want,
        asked: Instant,
        from_lua: bool,
    ) -> FolderOpen {
        self.folders.asked += 1;
        let number = self.folders.asked;
        let request = FolderRequest {
            may_be_a_file: matches!(want.after, After::IfAFile(_)),
            ..self.folder_request(side, &want.path)
        };
        let users = !self.in_background;
        self.drop_opening(side);
        self.col_mut(side).opening = Some(Opening {
            number,
            want,
            users,
            from_lua,
            asked,
            shown: false,
            unheard: false,
            relisted: false,
            typed: Vec::new(),
            effects: Vec::new(),
            requests: Vec::new(),
        });
        FolderOpen { number, request }
    }

    /// End what `side` is opening: the column goes elsewhere. What waited for
    /// that folder goes with it, and the user is told.
    pub(in crate::app::state) fn drop_opening(&mut self, side: Side) {
        let opening = self.col_mut(side).opening.take();
        if opening.is_some_and(|opening| opening.has_waiting()) {
            self.flash_info(DROPPED);
        }
    }

    /// Note, for each folder being opened, what its read may lack: any change
    /// `heard` now, and all of them in a project the user isn't in.
    pub(in crate::app) fn note_unheard_by_openings(&mut self, heard: bool) {
        let active = self.active;
        for project in &mut self.projects {
            let missed = heard || project.id != active;
            for column in std::iter::once(&mut project.left).chain(project.right.as_mut()) {
                if let Some(opening) = column.opening.as_mut() {
                    opening.unheard |= missed;
                }
            }
        }
    }

    /// `read`, with the listing `side` was given meanwhile in place of its own
    /// when they are of one folder: `:cd .`, and a refresh as it was read.
    pub(in crate::app) fn keeping_newer_listing(&self, side: Side, read: FolderRead) -> FolderRead {
        let held = &self.col(side).listing;
        match read {
            FolderRead::OnDisk(mut folder) if folder.listing.dir == held.dir => {
                folder.listing = held.clone();
                FolderRead::OnDisk(folder)
            }
            read => read,
        }
    }

    /// End the opening `number` of the active project, if it is still under way.
    pub(in crate::app) fn end_opening(&mut self, number: u64) -> Option<(Side, Opening)> {
        self.active_sides().find_map(|side| {
            let opening = &mut self.col_mut(side).opening;
            opening
                .take_if(|opening| opening.number == number)
                .map(|opening| (side, opening))
        })
    }
}
