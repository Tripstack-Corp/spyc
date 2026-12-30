//! The folders a column's tools and bookmarks belong to: the repository or
//! worktree it stands in, else the project's own.

use std::path::Path;

use super::{AppState, Side};

impl AppState {
    /// The root that *project-scoped search tools* (grep `F`, find, MCP search)
    /// walk for a given column — the column's own **worktree root** when it's
    /// inside a repo, else `PROJECT_HOME`, else its listing dir. This is what
    /// makes those tools *follow the focused worktree*: column `b` sitting in a
    /// separate worktree scopes its tools to that worktree rather than the
    /// overall project anchor. In the common case (launched at the repo root,
    /// `PROJECT_HOME == repo root == worktree root`) all three agree.
    /// Always returns *some* dir (search of the current dir is always sensible);
    /// harpoon, which needs a stable
    /// anchor, uses the fallible [`Self::harpoon_root`] instead.
    pub fn tool_root(&self, side: Side) -> std::path::PathBuf {
        self.col(side)
            .git_cache
            .current_repo_root
            .clone()
            .or_else(|| self.active_project().home.clone())
            .unwrap_or_else(|| self.col(side).local_dir().to_path_buf())
    }

    /// The anchor a column's **harpoon** list keys off: its worktree root when
    /// in a repo, else `PROJECT_HOME`. Unlike [`Self::tool_root`] there is *no*
    /// listing-dir fallback — harpoon stays disabled (`None`) outside a repo
    /// with no project, rather than spawning a bookmark file per random dir.
    /// `b` in a separate worktree keys off that worktree, so its absolute-path
    /// bookmarks never jump into `a`'s copy of a file.
    pub fn harpoon_root(&self, side: Side) -> Option<std::path::PathBuf> {
        self.col(side)
            .git_cache
            .current_repo_root
            .clone()
            .or_else(|| self.active_project().home.clone())
    }
}

/// Walk up from `start` looking for an enclosing `.git` (dir or
/// gitfile). Returns the directory containing the `.git/`, or
/// `None` if we hit the filesystem root without finding one.
/// Used by `AppState::update_repo_root` to cache the current repo
/// root, so every chdir within a project reuses the same root
/// without re-walking, and the git-status cache is invalidated only
/// when the root actually changes.
///
/// Filesystem-only (no `git rev-parse` subprocess) — a few `lstat`
/// calls per ancestor.
pub(in crate::app) fn find_repo_root(start: &Path) -> Option<std::path::PathBuf> {
    // A `/.git` here is no repository of a folder on another host.
    if crate::remote::far_path::is_far(start) {
        return None;
    }
    for ancestor in start.ancestors() {
        // Both `.git` directories (normal repo) and `.git` files
        // (worktrees, submodules, gitlink) count.
        if ancestor.join(".git").exists() {
            return Some(ancestor.to_path_buf());
        }
    }
    None
}
