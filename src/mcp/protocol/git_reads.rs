//! `git_status` and `git_log`, and the worktree the git tools read: the one
//! their `root` is in, at its top or below it.

use std::io::{self, Write};
use std::path::{Path, PathBuf};

use serde_json::Value;

use super::super::deadline::READ_TOOL_TIMEOUT;
use super::super::framing::{send_tool_error, send_tool_result};
use super::super::readers::{effective_root, git_log_json, git_status_reply};
use super::call_with_timeout;

/// The top of the worktree `tool` reads. A root in no repository is refused:
/// an empty answer would read as a clean tree, or one with no history.
pub(super) fn worktree_root(tool: &str, args: &Value, ctx_path: &Path) -> Result<PathBuf, String> {
    let root = effective_root(args, ctx_path)?;
    crate::git::worktree::top_of(&root)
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
    let root = match worktree_root(tool, args, ctx_path) {
        Ok(root) => root,
        Err(e) => return send_tool_error(w, id, &e),
    };
    let log = tool == "git_log";
    match call_with_timeout(READ_TOOL_TIMEOUT, move || {
        if log {
            Ok(git_log_json(&root, limit))
        } else {
            git_status_reply(&root)
        }
    }) {
        Ok(Ok(text)) => send_tool_result(w, id, &text),
        Ok(Err(e)) => send_tool_error(w, id, &format!("{tool}: {e}")),
        Err(msg) => send_tool_error(w, id, &format!("{tool} timed out: {msg}")),
    }
}
