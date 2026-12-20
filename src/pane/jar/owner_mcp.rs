//! R30a: the MCP socket of the spyc that owns a jar, as the jar says: what
//! a pane's MCP proxy and hooks follow to that spyc after a crash, a
//! handover or an upgrade.

use std::path::{Path, PathBuf};

/// The jar's key for its owner's MCP socket (R30a).
pub(super) const OWNER_MCP: &str = "owner_mcp";

/// R30a: the MCP socket of the spyc that owns the jar at `socket`, as the jar
/// says; `None` while no spyc owns it, or when it doesn't answer. Asked as a
/// lookup, which needs no token, of a socket of this user's in a directory
/// that is this user's alone (finding 14, the 3.0 review's E2).
pub fn owner_mcp(socket: &Path) -> Option<PathBuf> {
    owner_mcp_answered(socket).ok().flatten()
}

/// [`owner_mcp`], or why the jar didn't answer, in which a proxy reads the
/// client rule's verdict.
pub fn owner_mcp_answered(socket: &Path) -> anyhow::Result<Option<PathBuf>> {
    Ok(super::place::describe(socket)?
        .into_iter()
        .find(|(k, v)| k == OWNER_MCP && !v.is_empty())
        .map(|(_, v)| PathBuf::from(v)))
}
