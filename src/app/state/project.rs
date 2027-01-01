//! `Project`: a home directory and everything the user is doing under it —
//! the file columns, the split, the pane layout and where the keyboard was
//! (#99, `docs/archive/PROJECTS_PLAN.md` §0). The active project is reached
//! through `AppState::active_project()` / `active_project_mut()`, which the
//! column handles (`cur()`, `col(side)`, …) delegate through; another one
//! through `AppState::project(id)` / `open_projects()`.

use std::path::PathBuf;

use crate::config::Config;
use crate::keymap::UserKeymap;

use super::restore::DeferredTab;
use super::{Commander, Focus, PaneLayout, VSplit};
pub use crate::project_id::ProjectId;

/// A home directory and everything the user is doing under it: the file
/// columns, the split's shape, the pane layout, and where the keyboard was.
/// See `docs/archive/PROJECTS_PLAN.md` §0 and §1a.
pub struct Project {
    pub id: ProjectId,
    /// Today's `project_home`. Stays `Option`, not required: `:project
    /// clear` (`state/dispatch.rs`) sets it to `None` today and must keep
    /// working unchanged — making a project's home mandatory belongs to a
    /// later step (once a project's home is its identity), not this one.
    pub home: Option<PathBuf>,
    /// The left (primary) file-commander's per-browser Model state. Always
    /// present — the single-column default *is* the left commander.
    pub left: Commander,
    /// The right (secondary) file-commander, when a second column is open.
    pub right: Option<Commander>,
    /// The highest `list_generation` a right column closed or replaced had. The
    /// next one's goes on from it, so nothing kept of an earlier one's rows is
    /// taken for the new one's (`AppState::swap_right`).
    pub right_generation: u64,
    /// The vertical (left/right) split, when open. `None` is the
    /// single-column default.
    pub vsplit: Option<VSplit>,
    /// Which surface owns the keyboard, in this project.
    pub focus: Focus,
    /// This project's bottom-pane layout + prompt state.
    pub pane: PaneLayout,
    pub start_dir: PathBuf,
    pub prev_dir: Option<PathBuf>,
    pub config: Config,
    pub user_keymap: UserKeymap,
    /// Tabs a restore into this project refused or couldn't spawn, kept
    /// verbatim on every save of it.
    pub deferred_tabs: Vec<DeferredTab>,
    /// The `(start_dir, anchor)` its config was last read for, kept even when
    /// that read failed, so a move of either reads it again once
    /// (`App::settle_project_configs`). `None` for a config never read from
    /// files.
    pub config_key: Option<(PathBuf, PathBuf)>,
    /// Its own config, which its disk hasn't given yet.
    pub(in crate::app) config_owed: Option<crate::app::config::OwedConfig>,
    /// What `:setenv` set here, for every program the project starts.
    pub env: crate::envset::ProjectEnv,
    /// The remote hosts on its list (`app::remote_hosts`), by name.
    pub remote_hosts: Vec<String>,
}

impl Project {
    /// Build a fresh project around an already-constructed `left` commander
    /// (its `Listing`, masks, git state, harpoon, … are set up by the
    /// caller, exactly as `App::new` builds today's single commander) and
    /// the config/keymap it resolved to get there. `right`/`vsplit`/
    /// `prev_dir` start empty and `focus` starts on the file list, matching
    /// what `App::new`'s single `AppState` literal set today.
    pub fn new(
        home: Option<PathBuf>,
        left: Commander,
        start_dir: PathBuf,
        config: Config,
        user_keymap: UserKeymap,
        pane: PaneLayout,
    ) -> Self {
        Self {
            id: ProjectId::new(),
            home,
            left,
            right: None,
            right_generation: 0,
            vsplit: None,
            focus: Focus::default(),
            pane,
            start_dir,
            prev_dir: None,
            config,
            user_keymap,
            deferred_tabs: Vec::new(),
            config_key: None,
            config_owed: None,
            env: crate::envset::ProjectEnv::default(),
            remote_hosts: Vec::new(),
        }
    }

    /// What the project is called: the name of the user's own file for it
    /// (`config::project_file`), else its home's last component, else its
    /// start directory's.
    pub fn label(&self) -> String {
        self.config.project.as_ref().map_or_else(
            || crate::state::sessions::label_of(self.anchor()),
            |file| file.label.clone(),
        )
    }

    /// The `(start_dir, anchor)` its config is read for.
    pub fn config_inputs(&self) -> (PathBuf, PathBuf) {
        (self.start_dir.clone(), self.anchor().to_path_buf())
    }

    /// Where the project is anchored: its home, else the start directory a
    /// project with no home is anchored at. An agent's worktree tools act
    /// here, on the agent's project, never on the directory the user happens
    /// to be browsing.
    pub fn anchor(&self) -> &std::path::Path {
        self.home.as_deref().unwrap_or(&self.start_dir)
    }
}
