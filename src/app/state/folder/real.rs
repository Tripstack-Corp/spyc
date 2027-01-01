//! What the projects' folders are called on disk, as whoever read each found it
//! (#2675). To tell whether a folder is an open project's then asks no disk,
//! which may be another project's and dead.

use std::path::{Path, PathBuf};

use crate::app::state::{AppState, Project};

impl AppState {
    /// `dir`, a project's home or start dir, is `real` on disk.
    pub(in crate::app) fn note_real_dir(&mut self, dir: &Path, real: PathBuf) {
        if dir == real {
            self.folders.real.remove(dir);
        } else {
            self.folders.real.insert(dir.to_path_buf(), real);
        }
    }

    /// `dir`, canonical: as it is given but for one known to be a link.
    pub(in crate::app) fn real_dir<'a>(&'a self, dir: &'a Path) -> &'a Path {
        self.folders.real.get(dir).map_or(dir, PathBuf::as_path)
    }

    /// The anchor and the start dir of `project`, canonical.
    pub(in crate::app) fn real_dirs(&self, project: &Project) -> (PathBuf, PathBuf) {
        let real = |dir: &Path| self.real_dir(dir).to_path_buf();
        (real(project.anchor()), real(&project.start_dir))
    }
}
