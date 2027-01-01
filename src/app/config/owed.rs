//! The config of a project whose disk hasn't answered (#2675). It opens with
//! the defaults, and a worker brings its own once the disk says. Until then no
//! look at the config files goes to that disk from the loop.

use std::path::PathBuf;

use crate::app::App;
use crate::app::state::Project;
use crate::app::state::folder::NewProject;
use crate::config::Config;

/// A project's config that a worker is still to bring.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::app) struct OwedConfig {
    /// The `(start_dir, anchor)` the worker reads.
    pub(in crate::app) of: (PathBuf, PathBuf),
    /// The project's as it opened, which may be another of its folders.
    pub(in crate::app) at: (PathBuf, PathBuf),
}

impl Project {
    /// Whether its config waits for its disk, which another home doesn't change:
    /// the start directory's file is on it still. One started elsewhere since
    /// reads what is there.
    pub(super) fn waits_for_config(&self) -> bool {
        let owed = self.config_owed.as_ref();
        owed.is_some_and(|owed| owed.at.0 == self.start_dir)
    }
}

impl App {
    /// Give the project in force `stand_in` until its own config, `owed`, lands.
    pub(in crate::app) fn owe_config(&mut self, owed: OwedConfig, stand_in: Config) {
        self.install_config(stand_in, true);
        let project = self.state.active_project_mut();
        project.config_key = Some(owed.at.clone());
        project.config_owed = Some(owed);
    }

    /// Put in force the config a worker read for the project that waits for
    /// that `of` these folders: `new`, or none when the read stopped, and the
    /// defaults stay. Whether the frame changed.
    pub(in crate::app) fn adopt_owed_config(
        &mut self,
        of: &(PathBuf, PathBuf),
        new: Option<NewProject>,
    ) -> bool {
        let waits = |p: &&Project| p.config_owed.as_ref().is_some_and(|owed| owed.of == *of);
        let Some(id) = self.state.open_projects().find(waits).map(|p| p.id) else {
            return false;
        };
        let Some(project) = self.state.open_projects_mut().find(|p| p.id == id) else {
            return false;
        };
        let waited = project.waits_for_config();
        project.config_owed = None;
        if !waited {
            return false;
        }
        let (start_dir, anchor) = project.config_inputs();
        if start_dir != of.0 {
            // Read where the project is: `settle_project_configs` does.
            project.config_key = Some(of.clone());
            return true;
        }
        let Some(new) = new else {
            return false;
        };
        let (mut config, problem) = (new.config, new.problem);
        self.view.config_reads.note_opened(&new.dir, new.files);
        for other in self.state.open_projects().filter(|p| p.id != id) {
            config.pane.agent_hud_as_beside(&other.config.pane);
        }
        let mut said = None;
        if id == self.state.active {
            self.adopt_read(Ok(config), false);
        } else {
            said = self.adopt_read_elsewhere(id, Ok(config), false);
        }
        if let Some(problem) = problem {
            let label = self.state.label_of(id).unwrap_or_default();
            self.state.flash_error(format!("{label}: {problem}"));
        } else if let Some(said) = said {
            self.state.raise(said);
        }
        // It has another home since, which a file of the user's may name:
        // `settle_project_configs` looks.
        if anchor != of.1
            && let Some(project) = self.state.open_projects_mut().find(|p| p.id == id)
        {
            project.config_key = Some(of.clone());
        }
        true
    }
}
