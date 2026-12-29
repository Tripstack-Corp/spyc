//! Opening a project, in the same two halves as a folder (#60). The read makes
//! every look at the disk that the project needs, on a worker, so one whose
//! disk doesn't answer opens nothing and holds nothing up. The loop then makes
//! the project from what it found (`App::land_project`).

use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result, bail};

use super::{KnownRepo, KnownStatus, RepoPlace, RepoRead};
use crate::app::config::Look;
use crate::app::session_restore::{landings, opens_at};
use crate::app::state::{AppState, Project, ProjectId, Side};
use crate::config::{Config, ConfigPlaces};
use crate::state::sessions::SavedProject;

/// A directory that is a project's, and whether it is known to be canonical,
/// so that nobody has to ask its disk, which may be another's and dead.
#[derive(Debug)]
struct Known {
    path: PathBuf,
    canonical: bool,
}

impl Known {
    /// `path`, canonical if one of `canonical` is in it.
    fn new<'a>(path: &Path, mut canonical: impl Iterator<Item = &'a Path>) -> Self {
        Self {
            path: path.to_path_buf(),
            canonical: canonical.any(|inside| inside.starts_with(path)),
        }
    }

    /// Whether it names `dir`, a canonical directory: it may through a link.
    fn names(&self, dir: &Path) -> bool {
        self.path == dir
            || (!self.canonical && std::fs::canonicalize(&self.path).is_ok_and(|at| at == dir))
    }
}

/// An open project, by its directories.
#[derive(Debug)]
struct OpenAt {
    id: ProjectId,
    anchor: Known,
    start: Known,
}

/// What the Model knows that a project's read needs.
#[derive(Debug)]
pub(in crate::app) struct ProjectSeek {
    open: Vec<OpenAt>,
    /// Where the projects closed lately were anchored.
    closed: Vec<Known>,
    config: ConfigPlaces,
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
}

/// A project to add, with everything that is read from its disk for that.
pub struct NewProject {
    pub dir: PathBuf,
    pub anchor: PathBuf,
    pub config: Config,
    /// What was wrong with its config.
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
            Ok(config) => {
                let warned = (!config.warnings.is_empty())
                    .then(|| format!("config: {}", config.warnings.join("; ")));
                (config, warned)
            }
            Err(e) => (
                places.stand_in(anchor),
                Some(format!("config error: {e:#}")),
            ),
        };
        let unknown = KnownRepo {
            root: None,
            place: RepoPlace::default(),
            head: None,
            status: KnownStatus {
                of: None,
                heard: None,
                owed: false,
            },
        };
        Self {
            dir: dir.to_path_buf(),
            anchor: anchor.to_path_buf(),
            config,
            problem,
            files,
            repo: unknown.read_repo(dir, false),
        }
    }
}

impl ProjectSeek {
    /// Look for the project `path` is, or the closed one to reopen. Blocks for
    /// as long as the disk takes.
    pub(super) fn find(self, path: &Path) -> Result<ProjectFound> {
        let Some(saved) = self.saved else {
            let dir = std::fs::canonicalize(path)
                .with_context(|| format!("opening {}", path.display()))?;
            if !crate::fs::folder_is_there(&dir) {
                bail!("{} is not a directory", dir.display());
            }
            let has_it = |p: &&OpenAt| p.anchor.names(&dir) || p.start.names(&dir);
            let closed = self.closed.into_iter().filter(|at| at.names(&dir));
            return Ok(ProjectFound {
                open: self.open.iter().find(has_it).map(|p| p.id),
                closed: closed.map(|at| at.path).collect(),
                new: NewProject::read(&dir, &dir, &self.config),
                saved: None,
            });
        };
        let Some(at) = opens_at(&saved) else {
            bail!("its directories are gone");
        };
        let dir = std::fs::canonicalize(at).with_context(|| format!("opening {}", at.display()))?;
        let (anchor, start) = crate::app::projects::saved_dirs(&saved);
        let has_it = |p: &&OpenAt| p.anchor.names(&anchor) || p.start.names(&start);
        let open = self.open.iter().find(has_it).map(|p| p.id);
        wait_for_places_of(&saved);
        Ok(ProjectFound {
            open,
            closed: Vec::new(),
            new: NewProject::read(&dir, saved.anchor(), &self.config),
            saved: Some(saved),
        })
    }
}

/// Look at each place that reopening `saved` looks at again on the loop, its
/// column's folder, its tabs' and its preview, so that a disk that doesn't
/// answer is waited for here.
fn wait_for_places_of(saved: &SavedProject) {
    for dir in landings(saved) {
        if dir.is_dir() {
            let _ = crate::fs::Listing::read(dir);
            break;
        }
        if crate::app::archive::archive_ancestor_of(dir).is_some() {
            break;
        }
    }
    let preview = saved.vsplit.as_ref().and_then(|s| s.preview_path.as_ref());
    let tabs = saved.tabs.iter().map(|tab| &tab.cwd);
    for path in tabs.chain(preview).chain(&saved.home) {
        let _ = std::fs::metadata(path);
    }
}

impl AppState {
    /// What a worker is to know to find a project: `saved`, one that closed, or
    /// the one at the path asked for.
    pub(in crate::app) fn project_seek(&self, saved: Option<Box<SavedProject>>) -> ProjectSeek {
        let at = |p: &Project| {
            // A column that was read has a canonical path.
            let read = || {
                let columns = std::iter::once(&p.left).chain(p.right.as_ref());
                let read = columns.filter(|col| col.installs > 0);
                read.map(|col| col.listing.dir.as_path())
            };
            OpenAt {
                id: p.id,
                anchor: Known::new(p.anchor(), read()),
                start: Known::new(&p.start_dir, read()),
            }
        };
        let closed = |closed: &crate::state::sessions::ClosedProject| {
            let left = closed.project.left_cwd.as_deref();
            Known::new(closed.project.anchor(), left.into_iter())
        };
        ProjectSeek {
            open: self.open_projects().map(at).collect(),
            closed: self.closed_projects.iter().map(closed).collect(),
            config: ConfigPlaces::here(),
            saved,
        }
    }

    /// Point `side`, a new project's column, at the repository its read found.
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
