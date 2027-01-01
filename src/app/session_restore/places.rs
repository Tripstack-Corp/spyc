//! What a restore asks the disks, asked before it begins and off the loop
//! (#2675): the folders of the saved projects and their tabs, each on a thread
//! of its own, so one on a disk that doesn't answer holds back no other. A
//! folder the user stopped waiting for has no answer, which is neither there
//! nor gone: its project opens with an unread list, and a tab there that no jar
//! runs is kept saved, unopened.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::app::state::AppState;
use crate::app::state::folder::{BlankRequest, FolderRead, NewProject};
use crate::config::ConfigPlaces;
use crate::state::sessions::{SavedProject, SavedTab};

/// What a path a session saved is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::app) enum At {
    /// A folder, by its canonical path.
    Folder(PathBuf),
    /// A place in an archive, which is a file.
    InArchive,
    Gone,
    /// Its disk hasn't said.
    NoAnswer,
}

impl At {
    /// Ask the disk. Blocks for as long as it takes.
    pub(super) fn look(path: &Path) -> Self {
        if crate::fs::folder_is_there(path) {
            return crate::fs::real_path(path).map_or(Self::Gone, Self::Folder);
        }
        crate::app::archive::archive_ancestor_of(path).map_or(Self::Gone, |_| Self::InArchive)
    }

    /// Whether it is a folder, as far as is known.
    pub(super) const fn may_be_a_folder(&self) -> bool {
        matches!(self, Self::Folder(_) | Self::NoAnswer)
    }
}

/// Where a saved project's column `a` lands.
pub(in crate::app) enum ColumnRead {
    /// The first of its [`super::landings`] that could be read.
    Folder(FolderRead),
    /// The place in an archive it was at, and the folder that holds the archive.
    InArchive {
        at: PathBuf,
        archive: PathBuf,
        beside: Option<FolderRead>,
    },
    /// Nowhere, and why when a folder was there.
    Nowhere(Option<String>),
    NoAnswer,
}

/// Which project a read is of: its start directory, its anchor and its
/// column's.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(in crate::app) struct Of {
    pub(super) start: PathBuf,
    pub(super) anchor: PathBuf,
    left: Option<PathBuf>,
}

impl Of {
    pub(super) fn project(saved: &SavedProject) -> Self {
        Self {
            start: saved.start_dir.clone(),
            anchor: saved.anchor().to_path_buf(),
            left: saved.left_cwd.clone(),
        }
    }
}

/// What a worker read of one saved project's disk.
pub(in crate::app) struct ProjectRead {
    /// It as a project to add; `None` when none of its directories is left.
    pub(super) new: Option<NewProject>,
    column: ColumnRead,
}

/// What the read of a project needs of the Model.
#[derive(Debug)]
pub(in crate::app) struct Reader {
    pub(in crate::app) config: ConfigPlaces,
    request: BlankRequest,
}

impl AppState {
    /// What reads a saved project's disk, on any thread.
    pub(in crate::app) fn reader(&self) -> Reader {
        Reader {
            config: ConfigPlaces::here(),
            request: self.blank_request(),
        }
    }
}

impl Reader {
    /// Everything a restore of `saved` reads of its disk. Blocks for as long
    /// as that takes.
    pub(super) fn read(&self, saved: &SavedProject) -> ProjectRead {
        ProjectRead {
            new: self.read_project(saved),
            column: self.read_column(saved),
        }
    }

    fn read_project(&self, saved: &SavedProject) -> Option<NewProject> {
        let at = crate::fs::real_path(super::opens_at(saved)?).ok()?;
        Some(NewProject::read(&at, saved.anchor(), &self.config))
    }

    fn read_column(&self, saved: &SavedProject) -> ColumnRead {
        let mut why = None;
        for dir in super::landings(saved) {
            if crate::fs::folder_is_there(dir) {
                match self.request.of(dir).read() {
                    Ok(read) => return ColumnRead::Folder(read),
                    Err(e) => why = Some(format!("session chdir: {e:#}")),
                }
            } else if let Some((archive, _)) = crate::app::archive::archive_ancestor_of(dir) {
                let beside = archive.parent();
                let beside = beside.and_then(|dir| self.request.of(dir).read().ok());
                return ColumnRead::InArchive {
                    at: dir.to_path_buf(),
                    archive,
                    beside,
                };
            }
        }
        ColumnRead::Nowhere(why)
    }
}

/// The answers so far. A path or a project nobody asked about is asked about
/// as it is wanted, on the caller's thread.
#[derive(Default)]
pub(in crate::app) struct Places {
    paths: HashMap<PathBuf, At>,
    /// `None` for one with no answer.
    projects: HashMap<Of, Option<ProjectRead>>,
}

impl Places {
    /// What `path` is.
    pub(in crate::app) fn at(&self, path: &Path) -> At {
        let known = self.paths.get(path).cloned();
        known.unwrap_or_else(|| At::look(path))
    }

    /// `path` canonical, if a disk has said it is a folder.
    pub(super) fn known(&self, path: &Path) -> Option<PathBuf> {
        match self.paths.get(path)? {
            At::Folder(real) => Some(real.clone()),
            _ => None,
        }
    }

    /// `path` canonical, where that is known.
    pub(in crate::app) fn canonical(&self, path: &Path) -> PathBuf {
        match self.paths.get(path) {
            Some(At::Folder(canonical)) => canonical.clone(),
            Some(_) => path.to_path_buf(),
            None => crate::fs::real_path(path).unwrap_or_else(|_| path.to_path_buf()),
        }
    }

    /// Whether `tab`, on this host, is on a disk that hasn't answered, or
    /// would open at `anchor`, which is.
    pub(super) fn keeps_back(&self, tab: &SavedTab, anchor: &Path) -> bool {
        tab.remote.is_none()
            && match self.at(&tab.cwd) {
                At::NoAnswer => true,
                At::Folder(_) => false,
                At::Gone | At::InArchive => self.at(anchor) == At::NoAnswer,
            }
    }

    /// Whether column `a` of `saved` has somewhere to land, as far as is known.
    pub(super) fn has_a_place(&self, saved: &SavedProject) -> bool {
        super::landings(saved).any(|dir| self.at(dir) != At::Gone)
    }

    /// Whether the disk of `saved` hasn't answered.
    pub(super) fn is_unanswered(&self, saved: &SavedProject) -> bool {
        matches!(self.projects.get(&Of::project(saved)), Some(None))
    }

    pub(super) fn note(&mut self, path: PathBuf, at: At) {
        self.paths.insert(path, at);
    }

    pub(super) fn note_project(&mut self, of: Of, read: Option<ProjectRead>) {
        self.projects.insert(of, read);
    }

    /// Everything that reopening `saved` goes by but the project itself, which
    /// is read apart. Blocks for as long as the disk takes.
    pub(in crate::app) fn of_reopened(saved: &SavedProject, reader: &Reader) -> Self {
        let mut places = Self::default();
        for path in paths_of(saved) {
            let at = At::look(&path);
            places.note(path, at);
        }
        let read = ProjectRead {
            new: None,
            column: reader.read_column(saved),
        };
        places.note_project(Of::project(saved), Some(read));
        places
    }

    /// `saved` as a project to add, `None` when it has nowhere to open.
    pub(super) fn take_project(
        &mut self,
        saved: &SavedProject,
        reader: &Reader,
    ) -> Option<NewProject> {
        if self.is_unanswered(saved) {
            let (anchor, places) = (saved.anchor(), &reader.config);
            let mut dirs = super::openings(saved);
            let dir = dirs.find(|dir| self.at(dir).may_be_a_folder())?;
            return Some(NewProject::unanswered(&self.canonical(dir), anchor, places));
        }
        match self.projects.get_mut(&Of::project(saved)) {
            Some(Some(read)) => read.new.take(),
            _ => reader.read_project(saved),
        }
    }

    /// Where `saved`'s column `a` lands.
    pub(super) fn take_column(&mut self, saved: &SavedProject, reader: &Reader) -> ColumnRead {
        match self.projects.get_mut(&Of::project(saved)) {
            Some(Some(read)) => std::mem::replace(&mut read.column, ColumnRead::Nowhere(None)),
            Some(None) => ColumnRead::NoAnswer,
            None => reader.read_column(saved),
        }
    }
}

/// The paths a restore of `saved` looks at, each once.
pub(super) fn paths_of(saved: &SavedProject) -> Vec<PathBuf> {
    let here = saved.tabs.iter().filter(|tab| tab.remote.is_none());
    let mut paths: Vec<PathBuf> = super::landings(saved)
        .chain(here.map(|tab| tab.cwd.as_path()))
        .chain(saved.home.as_deref())
        .map(Path::to_path_buf)
        .collect();
    paths.sort();
    paths.dedup();
    paths
}
