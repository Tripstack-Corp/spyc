//! `git_status`, `git_log` and `git_diff` of a mapped repository, for an agent
//! on another host (#2182).
//!
//! The answers are those the local tools give (`super::super::readers`), of a
//! repository opened within the map ([`Opened::within`]): no filter's program is
//! run, and an answer says where one was left out.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use serde_json::Value;

use super::super::answer::cleaned_text;
use super::super::readers::{
    DiffMode, DiffScope, commits_json, diff_model_to_unified, scope_of, status_rows,
};
use crate::git::diff_model;
use crate::git::discovery::{is_git_folder, tracks};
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

/// Why there is no patch.
pub(super) enum NoPatch {
    /// What the reader says.
    Unread(String),
    /// The path at this place in `paths` can't be answered.
    Path(usize, Unanswered),
}

/// Why a diff has no answer for a path.
pub(super) enum Unanswered {
    /// It names nothing the patch could show.
    Nothing,
    /// It is in this repository or worktree inside the one asked, by its top.
    Inside(String),
}

impl From<String> for NoPatch {
    fn from(why: String) -> Self {
        Self::Unread(why)
    }
}

/// What `tool` couldn't read, and why unless that names a path of this machine.
fn unread(tool: &str, why: &anyhow::Error) -> String {
    let why = format!("{why:#}");
    if names_a_place(&why) {
        format!("{tool}: spyc's machine couldn't read that repository")
    } else {
        format!("{tool}: {}", cleaned_text(&why))
    }
}

/// Whether `why` has a path that isn't by the repository's top: a `/` with no
/// name before it, or a way up.
fn names_a_place(why: &str) -> bool {
    let in_a_name = |c: char| c.is_alphanumeric() || matches!(c, '_' | '-' | '.');
    let mut before = None;
    why.contains("../")
        || why.chars().any(|c| {
            let starts = c == '/' && !before.is_some_and(in_a_name);
            before = Some(c);
            starts
        })
}

impl Repository {
    fn open(&self) -> Result<Opened, String> {
        Opened::within(&self.top, &self.within, &self.dirs)
    }

    /// `git_status`: each entry as a local one, with `filter_not_run` where a
    /// filter was left out of the comparison.
    pub(super) fn status(&self) -> Result<String, String> {
        let repo = self.open()?;
        let entries = crate::git::status::status_of(&repo).map_err(|e| unread("git_status", &e))?;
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
        let commits =
            crate::git::log::recent_of(&*self.open()?, limit).map_err(|e| unread("git_log", &e))?;
        Ok(commits_json(&commits))
    }

    /// `git_diff`: the patch, then a line for each file a filter was left out
    /// of. `args`' `paths` are by the top. One that can't be answered is an
    /// error, as an empty patch reads as no change.
    pub(super) fn diff(&self, args: &Value) -> Result<String, NoPatch> {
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
                diff_model::since_base(&mut repo, base.as_deref(), &paths).map(|diff| diff.model)
            }
        };
        let mut model = model.map_err(|e| unread("git_diff", &e))?;
        for file in &mut model.files {
            if matches!(&file.kind, DiffKind::Error(why) if why.contains('/')) {
                file.kind = DiffKind::Error("it couldn't be read".into());
            }
        }
        for (index, path) in paths.iter().enumerate() {
            if let Some(why) = unanswered(&repo, path, &model) {
                return Err(NoPatch::Path(index, why));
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

/// Why `model`, `repo`'s diff, has no answer for `path`, by the top.
///
/// No link is followed: what is behind one may be outside the map, and whether
/// it is there isn't told.
fn unanswered(repo: &Opened, path: &str, model: &DiffModel) -> Option<Unanswered> {
    if path == "." {
        return None;
    }
    let top = std::fs::canonicalize(repo.workdir()?).ok()?;
    let (mut at, mut inside) = (top.clone(), None);
    let mut parts = Path::new(path).components().peekable();
    let mut on_disk = true;
    while let Some(part) = parts.next() {
        if part.as_os_str().eq_ignore_ascii_case(".git") {
            return Some(Unanswered::Nothing);
        }
        at.push(part);
        // Nothing more is looked at past the first part that is no folder.
        let kind = at.symlink_metadata().map(|meta| meta.file_type());
        if !kind.as_ref().is_ok_and(std::fs::FileType::is_dir) {
            on_disk = kind.is_ok() && parts.peek().is_none();
            break;
        }
        if is_git_folder(&at) {
            return Some(Unanswered::Nothing);
        }
        if at.join(".git").symlink_metadata().is_ok() {
            inside = Some(at.clone());
        }
    }
    let one = [path.to_string()];
    let changed = |name: &Option<String>| {
        (name.as_deref()).is_some_and(|name| diff_model::path_selected(name, &one))
    };
    let known = (model.files.iter()).any(|f| changed(&f.old_path) || changed(&f.new_path))
        || tracks(repo, path);
    if let Some(inside) = inside.filter(|inside| *inside != at || !known) {
        let inside = inside.strip_prefix(&top).ok()?;
        return Some(Unanswered::Inside(inside.to_string_lossy().into_owned()));
    }
    // A disk that takes a name in either case has it in one, as git does. Only
    // a link's own name isn't compared, as asking for it follows the link.
    let as_named = || at.is_symlink() || std::fs::canonicalize(&at).is_ok_and(|real| real == at);
    let answered = known || model.truncated || (on_disk && as_named());
    (!answered).then_some(Unanswered::Nothing)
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

#[cfg(test)]
mod tests {
    use super::names_a_place;

    /// A reason goes to another machine unless it says where something is here.
    #[test]
    fn a_reason_with_a_path_of_this_machine_is_kept_back() {
        for kept in [
            "opening /Users/ada/app/.git/index",
            "/srv",
            "at \"/srv/app\"",
            "in ../elsewhere",
        ] {
            assert!(names_a_place(kept), "{kept}");
        }
        for said in [
            "base `origin/gone` names no commit",
            "reading src/a.rs: Permission denied",
            "reading the tree 0badc0de",
        ] {
            assert!(!names_a_place(said), "{said}");
        }
    }
}
