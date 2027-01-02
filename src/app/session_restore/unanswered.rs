//! What a restore makes of a project whose disk hasn't answered (#2675): its
//! list unread, what it showed kept for when it is read, its config owed, and
//! none of its programs started.

use super::places::At;
use super::unsent::{BackFrom, ComesBack};
use super::{App, landings};
use crate::app::config::OwedConfig;
use crate::app::state::Side;
use crate::config::ConfigPlaces;
use crate::state::sessions::{SavedProject, SavedTab};

/// Why a tab wasn't opened, for `:session`.
const NOT_LOOKED: &str = "the disk its folder is on didn't answer";

impl App {
    /// Leave column `a` of `project`, the one in force, where it was, unread,
    /// started at `start_dir`. The project in view asks a worker for it at once,
    /// another once it is gone to.
    pub(super) fn restore_unread(
        &mut self,
        project: &SavedProject,
        start_dir: &std::path::PathBuf,
    ) {
        let places = &self.runtime.disks.restores.places;
        let anchor = project.anchor();
        let mut there = landings(project).filter(|dir| places.at(dir) != At::Gone);
        let dir = there.next().unwrap_or(anchor).to_path_buf();
        let home = project.home.as_ref();
        let home = home.filter(|home| places.at(home).may_be_a_folder());
        let owed = OwedConfig {
            of: (project.start_dir.clone(), anchor.to_path_buf()),
            at: (start_dir.clone(), home.unwrap_or(start_dir).clone()),
        };
        let shown = project.left_column.clone();
        let shown = shown.filter(|_| project.left_cwd.as_ref() == Some(&dir));
        self.state.leave_unread(Side::Left, &dir, shown);
        self.state.set_start_dir(start_dir);
        self.owe_config(owed, ConfigPlaces::here().stand_in_unanswered(anchor));
        if !self.state.in_background {
            self.open_unread_columns("couldn't go to the session's folder");
        }
    }

    /// How `tab` comes back, its folder unknown: taken back from its jar, whose
    /// program is in it already, else kept saved.
    pub(super) fn comes_back_unanswered(&self, tab: &SavedTab, from: BackFrom<'_>) -> ComesBack {
        if from.copy().is_none() && tab.copy_of.is_none() && self.in_its_jar(tab) {
            ComesBack::FromItsJar
        } else {
            ComesBack::Unopened(NOT_LOOKED.to_owned())
        }
    }
}
