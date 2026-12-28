//! What `git_status`, `git_log` and `git_diff` answer for a folder, and Lua's
//! git reads with them: the repository the folder is in, whichever folder of
//! it that is (#2790). A call that can't be answered gives its reason, as an
//! empty answer reads as no change: a folder in no repository, a path outside
//! it or in another one inside it, or one that names nothing there. An empty
//! diff still says nothing of what the diff's builder leaves out: an ignored
//! file, a new link to a folder, what is behind a link and changes inside a
//! submodule that aren't committed there.

use std::path::{Component, Path, PathBuf};

use serde_json::Value;

use super::readers::{DiffMode, diff_at, diff_model_to_unified, log_json, status_json};
use crate::git::model::DiffModel;

/// The top of the repository `dir` is in, or why there is none.
fn top_of(dir: &Path) -> Result<PathBuf, String> {
    crate::git::discovery::top_of(dir)?.ok_or_else(|| {
        format!(
            "{} isn't in a git repository. Pass a folder in one as `root`",
            dir.display()
        )
    })
}

/// `git_status` for the repository `dir` is in.
pub(super) fn git_status(dir: &Path) -> Result<String, String> {
    status_json(&top_of(dir)?)
}

/// `git_log` for the repository `dir` is in.
pub(super) fn git_log(dir: &Path, limit: usize) -> Result<String, String> {
    Ok(log_json(&top_of(dir)?, limit))
}

/// `spyc.git_status()`: [`git_status`], with an empty list where there is no
/// repository, as a script can run in any folder.
pub fn lua_git_status(dir: &Path) -> Result<String, String> {
    crate::git::discovery::top_of(dir)?.map_or_else(|| Ok("[]".into()), |top| status_json(&top))
}

/// `spyc.git_log()`, as [`lua_git_status`].
pub fn lua_git_log(dir: &Path, limit: usize) -> Result<String, String> {
    let top = crate::git::discovery::top_of(dir)?;
    Ok(top.map_or_else(|| "[]".into(), |top| log_json(&top, limit)))
}

/// `git_diff`'s reply to `args` in the repository `dir` is in: the unified diff
/// at the scope they name, or why there is none. `base` diffs the branch since
/// it left that base (the repo's default base when empty) through
/// [`crate::git::diff_model::diff_since_base`], `gm`'s builder. It picks the
/// old side as `cached` and `unstaged` do, so it takes neither.
pub(super) fn git_diff(dir: &Path, args: &Value) -> Result<String, String> {
    let flag = |name: &str| args[name].as_bool().unwrap_or(false);
    let top = top_of(dir)?;
    // With no `root` given the paths are the repository's own.
    let named = args["root"].as_str().is_some_and(|root| !root.is_empty());
    let from = named.then(|| std::fs::canonicalize(dir).ok()).flatten();
    let from = from.unwrap_or_else(|| top.clone());
    let paths = Asked::all(&args["paths"], &from, &top)?;
    let by_top: Vec<String> = paths.iter().map(|path| path.by_top.clone()).collect();
    let model = if let Some(base) = args["base"].as_str() {
        if let Some(scope) = ["cached", "unstaged"].into_iter().find(|s| flag(s)) {
            return Err(format!(
                "git_diff: `base` and `{scope}` each pick what to diff against; pass one"
            ));
        }
        let base = Some(base.trim()).filter(|b| !b.is_empty());
        crate::git::diff_model::diff_since_base(&top, base, &by_top)
            .map_err(|e| format!("git_diff: {e:#}"))?
            .model
    } else {
        // `unstaged` (index↔worktree) wins over `cached` (index↔HEAD); with
        // neither set it's the working tree vs HEAD.
        let mode = if flag("unstaged") {
            DiffMode::Unstaged
        } else if flag("cached") {
            DiffMode::Cached
        } else {
            DiffMode::HeadToWorktree
        };
        diff_at(&top, mode, &by_top).ok_or_else(|| {
            format!(
                "git_diff: the repository at {} can't be read, or has no working tree",
                top.display()
            )
        })?
    };
    if let Some(why) = (paths.iter()).find_map(|path| path.refusal(&from, &top, &model)) {
        return Err(why);
    }
    Ok(diff_model_to_unified(&model))
}

/// One of `git_diff`'s `paths`.
struct Asked {
    /// As the caller wrote it.
    given: String,
    /// By the repository's top, `.` for all of it.
    by_top: String,
}

impl Asked {
    /// Those `paths` names, one alone or a list, each written by `from` or
    /// whole.
    fn all(paths: &Value, from: &Path, top: &Path) -> Result<Vec<Self>, String> {
        super::arguments::paths("git_diff", paths)?
            .into_iter()
            .map(|path| {
                if path.is_empty() {
                    return Err(
                        "git_diff: `` in `paths` names nothing. Write `.` for all of the folder, or leave `paths` out for the repository"
                            .to_string(),
                    );
                }
                let by_top = by_top(&path, from, top).ok_or_else(|| {
                    format!(
                        "git_diff: `{path}` in `paths` is outside the repository at {}. \
                         Write a path inside it, or pass a folder of the other repository as `root`",
                        top.display()
                    )
                })?;
                Ok(Self {
                    given: path,
                    by_top,
                })
            })
            .collect()
    }

    /// Why `diff`, that of the worktree at `top`, has no answer for it.
    fn refusal(&self, from: &Path, top: &Path, diff: &DiffModel) -> Option<String> {
        let given = &self.given;
        if let Some(inside) = self.repository_inside(top, diff) {
            return Some(format!(
                "git_diff: `{given}` in `paths` is in another worktree or repository inside this one, \
                 whose changes this diff leaves out. Pass `{}` as `root`, and each path by it or whole",
                inside.display()
            ));
        }
        if self.is_known(top, diff) {
            return None;
        }
        let missing = format!(
            "git_diff: `{given}` in `paths` names nothing: {} isn't on disk, in the index or in HEAD",
            top.join(&self.by_top).display()
        );
        Some(match self.of_a_header(from, top, diff) {
            Some(meant) => format!(
                "{missing}. A diff's header names a file by the repository's top, after `a/` or `b/`: write `{meant}`"
            ),
            None => format!(
                "{missing}. Write each path by {}, or whole; a pattern such as `*.rs` isn't read as one",
                from.display()
            ),
        })
    }

    /// The top of the innermost repository or worktree it is in below `top`.
    /// `None` for a submodule itself, whose commit is a change of `top`'s, as
    /// is a folder that `diff` has.
    fn repository_inside(&self, top: &Path, diff: &DiffModel) -> Option<PathBuf> {
        let full = top.join(&self.by_top);
        let inside = (full.ancestors())
            .take_while(|at| *at != top && at.starts_with(top))
            .find(|at| at.join(".git").exists())?;
        let is_its_own = inside == full
            && (self.is_in(diff) || crate::git::discovery::is_tracked(top, &self.by_top));
        (!is_its_own).then(|| inside.to_path_buf())
    }

    /// What to write for a name copied from a diff's header, with its `a/` or
    /// `b/` or without, if that is one there is.
    fn of_a_header(&self, from: &Path, top: &Path, diff: &DiffModel) -> Option<String> {
        let given = self.given.as_str();
        [
            Some(given),
            given.strip_prefix("a/"),
            given.strip_prefix("b/"),
        ]
        .into_iter()
        .flatten()
        .filter(|name| !name.is_empty() && !Path::new(name).is_absolute())
        .find_map(|name| {
            let meant = Self {
                given: name.to_string(),
                by_top: by_top(name, top, top)?,
            };
            let write = if from == top {
                name.to_string()
            } else {
                top.join(&meant.by_top).display().to_string()
            };
            meant.is_known(top, diff).then_some(write)
        })
    }

    /// Whether `diff` has a change of it or under it.
    fn is_in(&self, diff: &DiffModel) -> bool {
        let one = std::slice::from_ref(&self.by_top);
        let in_diff = |path: &Option<String>| {
            path.as_deref()
                .is_some_and(|path| crate::git::diff_model::path_selected(path, one))
        };
        (diff.files.iter()).any(|f| in_diff(&f.old_path) || in_diff(&f.new_path))
    }

    /// Whether it names something, so that no change to it is an answer: a file
    /// or folder there is, that the index or `HEAD` has, or that `diff` does.
    /// A diff cut short may have held it.
    fn is_known(&self, top: &Path, diff: &DiffModel) -> bool {
        std::fs::symlink_metadata(top.join(&self.by_top)).is_ok()
            || diff.truncated
            || self.is_in(diff)
            || crate::git::discovery::is_tracked(top, &self.by_top)
    }
}

/// `path`, written by `from` or whole, by `top`: `.` for `top` itself, and
/// `None` outside it. `..` is taken off the text, as git does, and a whole path
/// may reach the repository by another name, as through a link.
fn by_top(path: &str, from: &Path, top: &Path) -> Option<String> {
    let mut full = PathBuf::new();
    for part in from.join(path).components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                full.pop();
            }
            part => full.push(part),
        }
    }
    let inside = full.strip_prefix(top).map(Path::to_path_buf).ok();
    let inside = inside.or_else(|| {
        let mut ways: Vec<&Path> = full.ancestors().collect();
        ways.reverse();
        ways.into_iter().find_map(|way| {
            let real = std::fs::canonicalize(way).ok()?;
            let rest = full.strip_prefix(way).ok()?;
            Some(real.strip_prefix(top).ok()?.join(rest))
        })
    })?;
    if inside.as_os_str().is_empty() {
        return Some(".".to_string());
    }
    Some(inside.to_string_lossy().into_owned())
}
