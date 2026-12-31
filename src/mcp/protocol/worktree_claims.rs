//! `claim_worktree` and `release_worktree`, for a call a spyc is there to take.

use std::io::{self, Write};
use std::path::Path;

use serde_json::Value;

use super::super::framing::{send_tool_error, send_tool_result};
use super::super::readers::{claim_worktree_result, release_worktree_result};
use super::Caller;

/// Answer whichever of the two `tool` is.
pub(super) fn answer(
    w: &mut impl Write,
    id: &Value,
    tool: &str,
    args: &Value,
    ctx_path: &Path,
    caller: &Caller,
) -> io::Result<()> {
    let path = args["path"].as_str().unwrap_or("");
    if path.trim().is_empty() {
        return send_tool_error(w, id, "missing required parameter: path");
    }
    let holder = caller.owner.as_deref().map(crate::git::claim::holder);
    let done = if tool == "claim_worktree" {
        let reason = args["reason"].as_str().unwrap_or("");
        claim_worktree_result(ctx_path, path, reason, holder.as_deref())
    } else {
        release_worktree_result(ctx_path, path, holder.as_deref())
    };
    match done {
        Ok(msg) => send_tool_result(w, id, &msg),
        Err(e) => send_tool_error(w, id, &e),
    }
}
