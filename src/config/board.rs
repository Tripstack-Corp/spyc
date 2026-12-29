//! `[board]`: whether a project's agents read each other's posts.

use std::path::Path;

use serde::Deserialize;

use super::load::Trust;

/// What is said beside a mistake in `[board]`.
pub(super) const KEPT_OFF: &str = "agents can't read the board";

/// `[board]`.
#[derive(Debug, Clone, Copy)]
pub struct BoardConfig {
    /// Whether an agent may read what the project's other agents posted
    /// (`read_board`). What it reads goes to its maker, so it is off where a
    /// file of the user's that may say so can't be read, and a repo's file can
    /// turn it off and not on.
    pub agents_read: bool,
}

impl Default for BoardConfig {
    fn default() -> Self {
        Self { agents_read: true }
    }
}

impl BoardConfig {
    /// Take what `file`, the one at `source`, sets. Returns what to warn of.
    pub(super) fn merge(
        &mut self,
        file: &FileBoard,
        source: &Path,
        trust: Trust,
    ) -> Option<String> {
        let on = file.agents_read?;
        if on && !self.agents_read && trust == Trust::Project {
            return Some(format!(
                "{}: [board] agents_read ignored — only your own config files may turn it on",
                source.display()
            ));
        }
        self.agents_read = on;
        None
    }
}

/// On-disk shape of `[board]`.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub(super) struct FileBoard {
    agents_read: Option<bool>,
}
