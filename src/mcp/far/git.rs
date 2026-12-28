//! `git_status`, `git_log` and `git_diff` of a mapped repository, for an agent
//! on another host (#2182).
//!
//! The answers are those the local tools give (`super::super::readers`), of a
//! repository opened within the map ([`Opened::within`]): no filter's program is
//! run, and an answer says where one was left out.

use std::fmt::Write as _;
use std::path::PathBuf;

use serde_json::Value;

use super::super::answer::cleaned_text;
use super::super::readers::{
    DiffMode, DiffScope, commits_json, diff_model_to_unified, scope_of, status_rows,
};
use crate::git::diff_model;
use crate::git::model::{DiffKind, DiffModel};
use crate::git::reach::Opened;

/// A repository whole inside the map, as directories the disk has.
pub(super) struct Repository {
    /// Its top.
    pub top: PathBuf,
    /// The mapped directory its working folder is in.
    pub within: PathBuf,
    /// Every directory the map gives.
    pub dirs: Vec<PathBuf>,
}

/// What git couldn't read isn't said: it may name a path here.
fn unread() -> String {
    "spyc's machine couldn't read that repository".into()
}

impl Repository {
    fn open(&self) -> Result<Opened, String> {
        Opened::within(&self.top, &self.within, &self.dirs)
    }

    /// `git_status`: each entry as a local one, with `filter_not_run` where a
    /// filter was left out of the comparison.
    pub(super) fn status(&self) -> Result<String, String> {
        let repo = self.open()?;
        let entries = crate::git::status::status_of(&repo).map_err(|_| unread())?;
        let mut rows = status_rows(&entries);
        let left_out = repo.filters_left_out(entries.iter().map(|e| e.rela_path.as_str()));
        for (path, filter) in left_out {
            let row = rows.iter_mut().find(|row| row["path"] == path.as_str());
            if let Some(row) = row {
                row["filter_not_run"] = filter.into();
            }
        }
        Ok(Value::Array(rows).to_string())
    }

    /// `git_log`.
    pub(super) fn log(&self, limit: usize) -> Result<String, String> {
        let commits = crate::git::log::recent_of(&*self.open()?, limit);
        Ok(commits_json(&commits))
    }

    /// `git_diff`: the patch, then a line for each file a filter was left out
    /// of.
    pub(super) fn diff(&self, args: &Value) -> Result<String, String> {
        let (scope, paths) = scope_of(args)?;
        let mut repo = self.open()?;
        let model = match &scope {
            DiffScope::Between(DiffMode::Cached) => diff_model::head_to_index(&repo, &paths),
            DiffScope::Between(DiffMode::Unstaged) => {
                diff_model::index_to_worktree(&mut repo, &paths)
            }
            DiffScope::Between(DiffMode::HeadToWorktree) => {
                diff_model::head_to_worktree(&mut repo, &paths)
            }
            DiffScope::SinceBase(base) => {
                let diff = diff_model::since_base(&mut repo, base.as_deref(), &paths);
                Some(diff.map_err(|e| format!("git_diff: {e:#}"))?.model)
            }
        };
        let mut model = model.ok_or_else(unread)?;
        for file in &mut model.files {
            if matches!(&file.kind, DiffKind::Error(why) if why.contains('/')) {
                file.kind = DiffKind::Error("it couldn't be read".into());
            }
        }
        let mut patch = diff_model_to_unified(&model);
        if scope != DiffScope::Between(DiffMode::Cached) {
            for (path, filter) in repo.filters_left_out(here(&model)) {
                let (path, filter) = (cleaned_text(&path), cleaned_text(&filter));
                let _ = writeln!(
                    patch,
                    "({path} is shown without its filter `{filter}`, a program spyc runs for no \
                     other host; git's own diff of it may differ)"
                );
            }
        }
        Ok(patch)
    }
}

/// The files of `model` read from the working folder.
fn here(model: &DiffModel) -> impl Iterator<Item = &str> {
    let submodule = |kind: &DiffKind| {
        matches!(
            kind,
            DiffKind::Submodule { .. } | DiffKind::SubmoduleConflict { .. }
        )
    };
    (model.files.iter())
        .filter(move |file| !submodule(&file.kind))
        .filter_map(|file| file.new_path.as_deref())
}
