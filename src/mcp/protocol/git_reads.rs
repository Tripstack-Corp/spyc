//! `git_status` and `git_log`, and the worktree the git tools read: the one
//! their `root` is in, at its top or below it.

use std::io::{self, Write};
use std::path::{Path, PathBuf};

use serde_json::Value;

use super::super::deadline::READ_TOOL_TIMEOUT;
use super::super::framing::{send_tool_error, send_tool_result};
use super::super::readers::{git_log_json, git_status_reply};
use super::read_at_root;

/// The top of the worktree `root` is in, for `tool` to read. A root in no
/// repository is refused: an empty answer would read as a clean tree, or one
/// with no history.
pub(super) fn worktree_top(tool: &str, root: &Path) -> Result<PathBuf, String> {
    crate::git::worktree::top_of(root)
        .ok_or_else(|| format!("{tool}: {} is in no git repository", root.display()))
}

/// Answer `git_status` or `git_log`, whichever `tool` is.
pub(super) fn answer(
    w: &mut impl Write,
    id: &Value,
    tool: &str,
    args: &Value,
    ctx_path: &Path,
) -> io::Result<()> {
    let limit = args["limit"].as_u64().map_or(20, |n| n.min(500) as usize);
    let found = if tool == "git_log" {
        read_at_root(READ_TOOL_TIMEOUT, tool, args, ctx_path, move |root| {
            Ok(git_log_json(&worktree_top("git_log", &root)?, limit))
        })
    } else {
        read_at_root(READ_TOOL_TIMEOUT, tool, args, ctx_path, |root| {
            git_status_reply(&worktree_top("git_status", &root)?)
                .map_err(|e| format!("git_status: {e}"))
        })
    };
    match found {
        Ok(text) => send_tool_result(w, id, &text),
        Err(e) => send_tool_error(w, id, &e),
    }
}
