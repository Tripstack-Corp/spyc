//! `[delete]`: whether `R` and `dd` ask first, and whose word it is that they don't.

use serde::Deserialize;

/// `[delete]` — confirmation behaviour for `R` / `dd` removal.
#[derive(Debug, Clone)]
pub struct DeleteConfig {
    /// When true (default), `R` and `dd` show a `y/N` confirmation
    /// prompt before moving anything to the graveyard. Setting to
    /// false enables "yolo mode" — deletions fire immediately on
    /// `dd` / `R`, no prompt, no warning highlight. The graveyard
    /// is still the destination either way, so `:graveyard` can recover.
    pub confirm: bool,
    /// `confirm` is false by the repo's file, whatever `~/.spycrc.toml` says, and not by the
    /// user's own for the project.
    pub off_by_repo: bool,
}

impl Default for DeleteConfig {
    fn default() -> Self {
        Self {
            confirm: true,
            off_by_repo: false,
        }
    }
}

impl DeleteConfig {
    /// Take what `file` sets. It is the repo's when `of_repo`.
    pub(super) const fn merge(&mut self, file: &FileDelete, of_repo: bool) {
        if let Some(asks) = file.confirm {
            self.confirm = asks;
            self.off_by_repo = !asks && of_repo;
        }
    }
}

/// On-disk shape of `[delete]`. `Option` for "didn't set" disambig
/// — letting the user write `[delete]` with no body still keeps
/// defaults.
#[derive(Debug, Default, Deserialize)]
pub(super) struct FileDelete {
    confirm: Option<bool>,
}
