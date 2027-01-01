//! A folder a column is opening, from the request until its read lands (#60).
//!
//! The column keeps showing the folder it is in. What the user types at the
//! list meanwhile is meant for the folder being opened, so it waits in the
//! [`Opening`], and so does what a script or a list of effects asked for after
//! it. An opening ends once: by the landing that names its number, by `Esc`, or
//! by any other move of the column. Whatever lands for one that has ended is
//! dropped, and what waited in it goes with it.

use std::borrow::Cow;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Instant;

use anyhow::Result;
use crossterm::event::Event;

use super::seek::Place;
use super::{AskedOn, FolderRead, FolderRequest, Seek};
use crate::app::file_ops::PagerDest;
use crate::app::navigate::{FarFile, FarWant};
use crate::app::pager_handler::{FileAsked, FoundFile, Tell};
use crate::app::route::InputSink;
use crate::app::state::restore::ClosedColumn;
use crate::app::state::worked_on::{Work, WorkedOn};
use crate::app::state::{AppState, Focus, ProjectId, Side};
use crate::app::{ActivateIntent, Effect};
use crate::fs::entry::Seen;
use crate::lua::LuaRequest;
use crate::pane::pathref::PathRef;
use crate::remote::files::{self, Coming};
use crate::state::sessions::SavedColumn;

/// A folder to open, and what to do there.
pub(in crate::app) struct Want {
    /// A relative path starts from the column's folder.
    pub path: PathBuf,
    pub seek: Seek,
    /// The row to put the cursor on, unless the read finds another.
    pub focus: Option<PathBuf>,
    /// What to say once it is open.
    pub on_ok: Option<String>,
    /// What a failure's message begins with. Empty when the reason says all.
    pub err_prefix: Cow<'static, str>,
    pub after: After,
    /// An agent asked, not the user: it takes none of their keys.
    pub agents: bool,
    /// It is looked for on another host.
    pub far: Option<FarWant>,
}

impl Want {
    /// `path`, with nothing to do there.
    pub fn new(path: PathBuf, seek: Seek, err_prefix: impl Into<Cow<'static, str>>) -> Self {
        Self {
            path,
            seek,
            focus: None,
            on_ok: None,
            err_prefix: err_prefix.into(),
            after: After::Stay,
            agents: false,
            far: None,
        }
    }
}

/// What follows an opening, besides what waits in it.
pub(in crate::app) enum After {
    Stay,
    /// Open this entry of the folder: `Enter` in the inventory, on an item.
    OpenEntry(PathBuf, ActivateIntent),
    /// Open the path as a file if it leads to no folder ([`Seek::OrFile`]).
    IfAFile(ActivateIntent),
    /// The pane printed it: open the file at its line, or say the line.
    Printed {
        open: bool,
    },
    /// Put this in the `J` history.
    Remember(String),
    /// Put back what a session's column showed, unless the cursor is on the
    /// archive it was in.
    Restored(Box<SavedColumn>),
    /// The same for a list the user closed and asked for again.
    Reopened(Box<ClosedColumn>),
    /// The folder the column was in has gone. What was typed at its rows is for
    /// neither.
    SentHome,
    /// It is a file: show it there.
    Shows(PagerDest),
    /// An agent or a script navigated: say so, and write the context it reads.
    Navigated,
    /// Go to the project it is, if the user is still where they asked: with this
    /// focus, and this taking the keys.
    Project(Focus, InputSink),
}

/// An opening under way.
pub(in crate::app) struct Opening {
    number: u64,
    pub want: Want,
    /// The user asked, not an agent in a project out of view.
    pub users: bool,
    /// A Lua handler asked, so landing must not fire `dir_changed` at it.
    pub from_lua: bool,
    /// The user asked from the pane, and goes back to it if nothing opens.
    pub from_pane: bool,
    pub asked: Instant,
    /// The prompt row says so.
    pub shown: bool,
    /// It is a file that has to be downloaded first, this large.
    pub to_download: Option<u64>,
    /// It is a picture on another host, of which this much has come.
    pub coming: Option<Coming>,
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
    /// Whether it is the one numbered `number`.
    pub const fn is(&self, number: u64) -> bool {
        self.number == number
    }

    /// The folder, as the user is told of it.
    pub fn shown_as(&self) -> String {
        if let Some(far) = &self.want.far {
            return far.shown.clone();
        }
        match self.want.after {
            After::Printed { .. } => "the path the pane printed".into(),
            After::SentHome => "home, since this folder has gone".into(),
            After::Project(..) => {
                format!("project {}", crate::paths::display_tilde(&self.want.path))
            }
            _ => crate::paths::display_tilde(&self.want.path),
        }
    }

    /// Whether it is a file, which leaves the column in its folder.
    pub const fn is_file(&self) -> bool {
        matches!(self.want.after, After::Shows(_))
    }

    /// What it is, for a sentence about it.
    pub const fn what(&self) -> &'static str {
        if self.is_file() { "a file" } else { "a folder" }
    }

    /// Whether the user, or a script of theirs, asked for it. Nobody asked for
    /// a column to be sent home, and a session's column is put back as soon as
    /// what took its place fails.
    pub const fn is_the_users(&self) -> bool {
        !self.want.agents && !matches!(self.want.after, After::SentHome | After::Restored(_))
    }

    /// Whether anything was asked for since, to follow it.
    pub const fn has_waiting(&self) -> bool {
        !(self.typed.is_empty() && self.effects.is_empty() && self.requests.is_empty())
    }
}

/// Said when what waited for a folder won't be run.
pub(in crate::app) const DROPPED: &str = "what was asked for while it opened was dropped";

/// What the openings of folders keep between them.
#[derive(Default)]
pub(in crate::app) struct Folders {
    /// The projects' folders that are links, and what each names
    /// (`AppState::real_dir`).
    pub real: HashMap<PathBuf, PathBuf>,
    /// How many have begun: the last one's number.
    pub asked: u64,
    pub typed_ahead: Option<TypedAhead>,
    /// The column the last `spyc -c` command ran in, where those after it are
    /// to run too.
    pub startup_at: Option<(ProjectId, Side)>,
    /// The columns whose folder may have gone.
    pub check: Vec<(ProjectId, Side)>,
    /// A folder that landed may lack what changed as it opened: the next
    /// refresh reads the columns again.
    pub relist: bool,
    /// What the prompt being answered was opened on.
    pub answering: Option<Box<AskedOn>>,
    /// What a `dd` half typed removes, as its first `d` was typed.
    pub removing: Option<(Vec<PathBuf>, Seen)>,
    /// What the question before a removal was asked of.
    pub asked_to_remove: Seen,
    /// What the copies and moves asked for work on, until each starts.
    pub work: Work,
    /// That of the one now at the archive screen.
    pub screened: Option<WorkedOn>,
}

/// What was typed for a folder that is now open, until the list takes it.
pub(in crate::app) struct TypedAhead {
    pub project: ProjectId,
    pub side: Side,
    pub dir: PathBuf,
    pub events: Vec<Event>,
    /// What is to take them: the list, or the view of a file that was opened.
    pub to: InputSink,
    /// A chord was under way as the folder opened, and goes first.
    pub after_a_chord: bool,
    /// The last key given removes files, or brings some back, and goes first
    /// until that is done.
    pub after_a_removal: bool,
}

/// What an opening's read found.
pub struct Found {
    pub read: FolderRead,
    /// The row that leads to what was asked for.
    pub row: Option<PathBuf>,
    /// The file there as the pane printed it, which is how it is opened.
    pub printed: Option<PathRef>,
    /// What to say of it.
    pub said: Option<String>,
    /// The file it is on another host.
    pub(in crate::app) far: Option<FarFile>,
    /// The file it is here.
    pub(in crate::app) file: Option<Box<FoundFile>>,
}

impl Found {
    const fn only(read: FolderRead) -> Self {
        Self {
            read,
            row: None,
            printed: None,
            said: None,
            far: None,
            file: None,
        }
    }
}

/// An opening's read, for a worker.
#[derive(Debug)]
pub struct FolderOpen {
    pub number: u64,
    seek: Seek,
    request: FolderRequest,
}

/// What a read was asked for: another asked for the same finds the same.
#[derive(PartialEq, Eq)]
pub struct FolderAsked {
    path: PathBuf,
    how: std::mem::Discriminant<Seek>,
    file: Option<FileAsked>,
}

impl FolderOpen {
    /// What it asks for, unless that hangs on more than the path.
    pub fn asked(&self) -> Option<FolderAsked> {
        let file = match &self.seek {
            Seek::Folder | Seek::OrFile | Seek::LeadsTo | Seek::Saved => None,
            Seek::File(seek) => Some(seek.asked()),
            _ => return None,
        };
        Some(FolderAsked {
            path: self.request.path.clone(),
            how: std::mem::discriminant(&self.seek),
            file,
        })
    }

    /// Have a file's read `tell` that it has to download it.
    pub(in crate::app) fn tells(&mut self, tell: Tell) {
        if let Seek::File(seek) = &mut self.seek {
            seek.tells(tell);
        }
    }

    /// Have the read of a file on another host `tell` how much of it has come.
    pub(in crate::app) fn tells_far(&mut self, tell: files::Tell) {
        match &mut self.seek {
            Seek::Far(seek) => seek.tells(tell),
            Seek::FarFolder(open) => open.tells(tell),
            _ => {}
        }
    }

    /// Blocks for as long as the disk takes.
    pub fn read(self) -> Result<Found, String> {
        self.find().map_err(|e| format!("{e:#}"))
    }

    fn find(mut self) -> Result<Found> {
        let (row, printed, said) = match self.seek.follow(&self.request.path)? {
            Place::Folder {
                path,
                row,
                printed,
                said,
            } => {
                self.request.path = path;
                (row, printed, said)
            }
            Place::Same { row, printed, said } => {
                return Ok(Found {
                    read: FolderRead::Same,
                    row: Some(row),
                    printed: Some(printed),
                    said,
                    far: None,
                    file: None,
                });
            }
            Place::NotAFolder => return Ok(Found::only(FolderRead::NotAFolder)),
            Place::Far(file) => {
                return Ok(Found {
                    far: Some(file),
                    ..Found::only(FolderRead::NotAFolder)
                });
            }
            Place::File(file) => {
                return Ok(Found {
                    file: Some(file),
                    ..Found::only(FolderRead::NotAFolder)
                });
            }
            Place::FarFolder { listing, row } => {
                return Ok(Found {
                    row,
                    ..Found::only(FolderRead::Far(listing))
                });
            }
            Place::Project(found) => return Ok(Found::only(FolderRead::Project(found))),
        };
        let read = self.request.read()?;
        Ok(Found {
            read,
            row,
            printed,
            said,
            far: None,
            file: None,
        })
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
        mut want: Want,
        asked: Instant,
        from_lua: bool,
    ) -> FolderOpen {
        self.folders.asked += 1;
        let number = self.folders.asked;
        let request = self.folder_request(side, &want.path);
        let seek = std::mem::take(&mut want.seek);
        let users = !self.in_background;
        self.drop_opening(side);
        self.col_mut(side).opening = Some(Opening {
            number,
            want,
            users,
            from_lua,
            from_pane: false,
            asked,
            shown: false,
            to_download: None,
            coming: None,
            unheard: false,
            relisted: false,
            typed: Vec::new(),
            effects: Vec::new(),
            requests: Vec::new(),
        });
        FolderOpen {
            number,
            seek,
            request,
        }
    }

    /// A read of the file at `path` for a place beside the list, numbered as an
    /// opening is. `side` goes on as it is.
    pub(in crate::app) fn read_beside(
        &mut self,
        side: Side,
        path: &Path,
        seek: Seek,
    ) -> FolderOpen {
        self.folders.asked += 1;
        FolderOpen {
            number: self.folders.asked,
            seek,
            request: self.folder_request(side, path),
        }
    }

    /// End what `side` is opening: the column goes elsewhere. What waited for
    /// that folder goes with it, and the user is told.
    pub(in crate::app) fn drop_opening(&mut self, side: Side) {
        let opening = self.col_mut(side).opening.take();
        if opening.is_some_and(|opening| opening.has_waiting()) {
            self.flash_info(DROPPED);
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

    /// Whether `project` is still opening the folder numbered `number`.
    pub(in crate::app) fn is_opening(&self, project: ProjectId, number: u64) -> bool {
        self.openings_in(project).any(|o| o.number == number)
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
