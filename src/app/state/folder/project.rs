//! Opening a project, in the same two halves as a folder (#60). The read makes
//! every look at the disk that the project needs, on a worker, so one whose
//! disk doesn't answer opens nothing and holds nothing up. The loop then makes
//! the project from what it found (`App::land_project`).

use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result, bail};

use super::RepoRead;
use crate::app::config::Look;
use crate::app::session_restore::opens_at;
use crate::app::session_restore::places::{Places, Reader};
use crate::app::state::{AppState, Project, ProjectId, Side};
use crate::config::{Config, ConfigPlaces};
use crate::state::sessions::SavedProject;

/// An open project, by its directories, canonical.
#[derive(Debug)]
struct OpenAt {
    id: ProjectId,
    anchor: PathBuf,
    start: PathBuf,
}

/// What the Model knows that a project's read needs.
#[derive(Debug)]
pub(in crate::app) struct ProjectSeek {
    open: Vec<OpenAt>,
    /// Where the projects closed lately were anchored, as saved and canonical.
    closed: Vec<(PathBuf, PathBuf)>,
    reader: Reader,
    /// The closed project to reopen, rather than a directory to open.
    saved: Option<Box<SavedProject>>,
}

/// What a project's read found.
pub struct ProjectFound {
    /// The project already open there.
    pub open: Option<ProjectId>,
    /// The anchors of closed projects that name its directory.
    pub closed: Vec<PathBuf>,
    pub new: NewProject,
    pub saved: Option<Box<SavedProject>>,
    /// What the disk said of the places that reopening `saved` goes by.
    pub(in crate::app) places: Places,
}

/// A project to add, with everything that is read from its disk for that.
pub struct NewProject {
    pub dir: PathBuf,
    pub anchor: PathBuf,
    pub config: Config,
    /// Why its config didn't load, if it didn't.
    pub problem: Option<String>,
    /// Its files, as they were before they were read.
    pub(in crate::app) files: Look,
    pub repo: RepoRead,
}

impl NewProject {
    /// The project started at `dir`, a canonical directory, its config read as
    /// a launch there reads it, with the user's own file for `anchor`. One that
    /// can't load leaves the defaults. Blocks for as long as the disk takes.
    pub fn read(dir: &Path, anchor: &Path, places: &ConfigPlaces) -> Self {
        let files = Look::at_opening(dir, anchor, places);
        let (config, problem) = match places.load_for_project(dir, anchor) {
            Ok(config) => (config, None),
            Err(e) => (
                places.stand_in(anchor),
                Some(format!("config error: {e:#}")),
            ),
        };
        Self {
            dir: dir.to_path_buf(),
            anchor: anchor.to_path_buf(),
            config,
            problem,
            files,
            repo: RepoRead::of(dir),
        }
    }

    /// The project started at `dir`, whose disk hasn't answered: the defaults,
    /// in no repository, its own config owed (`Project::config_owed`).
    pub(in crate::app) fn unanswered(dir: &Path, anchor: &Path, places: &ConfigPlaces) -> Self {
        Self {
            dir: dir.to_path_buf(),
            anchor: anchor.to_path_buf(),
            config: places.stand_in_unanswered(anchor),
            problem: None,
            files: Look::nothing(),
            repo: RepoRead::default(),
        }
    }
}

impl ProjectSeek {
    /// Look for the project `path` is, or the closed one to reopen. Blocks for
    /// as long as the disk takes.
    pub(super) fn find(self, path: &Path) -> Result<ProjectFound> {
        let Some(saved) = self.saved else {
            let dir = crate::fs::real_path(path)
                .with_context(|| format!("opening {}", path.display()))?;
            if !crate::fs::folder_is_there(&dir) {
                bail!("{} is not a directory", dir.display());
            }
            let has_it = |p: &&OpenAt| p.anchor == dir || p.start == dir;
            let closed = self.closed.into_iter().filter(|(_, real)| *real == dir);
            return Ok(ProjectFound {
                open: self.open.iter().find(has_it).map(|p| p.id),
                closed: closed.map(|(at, _)| at).collect(),
                new: NewProject::read(&dir, &dir, &self.reader.config),
                saved: None,
                places: Places::default(),
            });
        };
        let Some(at) = opens_at(&saved) else {
            bail!("its directories are gone");
        };
        let dir = crate::fs::real_path(at).with_context(|| format!("opening {}", at.display()))?;
        let (anchor, start) = crate::app::projects::saved_dirs(&saved);
        let has_it = |p: &&OpenAt| p.anchor == anchor || p.start == start;
        let open = self.open.iter().find(has_it).map(|p| p.id);
        let places = Places::of_reopened(&saved, &self.reader);
        Ok(ProjectFound {
            open,
            closed: Vec::new(),
            new: NewProject::read(&dir, saved.anchor(), &self.reader.config),
            saved: Some(saved),
            places,
        })
    }
}

impl AppState {
    /// What a worker is to know to find a project: `saved`, one that closed, or
    /// the one at the path asked for.
    pub(in crate::app) fn project_seek(&self, saved: Option<Box<SavedProject>>) -> ProjectSeek {
        let at = |p: &Project| {
            let (anchor, start) = self.real_dirs(p);
            OpenAt {
                id: p.id,
                anchor,
                start,
            }
        };
        let closed = |closed: &crate::state::sessions::ClosedProject| {
            let anchor = closed.project.anchor();
            (anchor.to_path_buf(), self.real_dir(anchor).to_path_buf())
        };
        ProjectSeek {
            open: self.open_projects().map(at).collect(),
            closed: self.closed_projects.iter().map(closed).collect(),
            reader: self.reader(),
            saved,
        }
    }

    /// Point `side`, a column that knew no repository, at the one a read found.
    pub(in crate::app) fn enter_read_repo(&mut self, side: Side, repo: RepoRead) {
        let RepoRead {
            root,
            place,
            branch,
            head,
            ..
        } = repo;
        self.enter_repo(side, root, place);
        let cache = &mut self.col_mut(side).git_cache;
        cache.head_branch_cache = head;
        cache.branch.clone_from(&branch);
        let info = branch.map(|branch| self.branch_with_dirty(side, branch));
        self.col_mut(side).git.info = info;
    }
}
