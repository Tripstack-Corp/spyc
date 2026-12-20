//! A connection whose tab runs on another host (#2182, owner ruling 63):
//! its worktree tools are refused, its search and git tools answer only
//! through the host's path map, and with none they are refused naming it.

use std::sync::mpsc::{self, Sender};

use super::*;
use crate::mcp::test_support::Conn;
use crate::mcp_cmd::{McpRequest, McpResponse};

const PROJECT: &str = "0192f0e4-7c3a-7b2e-9a51-3c1d2e4f5a6b";

/// A loop that binds every connection to a tab on `buildbox` whose cwd there
/// is `/far/src`, with `map` as its path map.
fn remote_loop(map: Value) -> Sender<McpRequest> {
    let (tx, rx) = mpsc::channel::<McpRequest>();
    std::thread::spawn(move || {
        for McpRequest { command, reply, .. } in rx {
            let message = match &command {
                McpCommand::Bind { .. } => json!({
                    "pane": true,
                    "project": PROJECT,
                    "remote": {"host": "buildbox", "map": map},
                })
                .to_string(),
                McpCommand::CallerContext { pane_id, .. } => {
                    json!({"pane": {"id": pane_id, "host": "buildbox", "cwd": "/far/src"}})
                        .to_string()
                }
                _ => "ok".into(),
            };
            let _ = reply.send(McpResponse::Ok { message });
        }
    });
    tx
}

/// A connection from a remote tab, its context file's root `tmp`.
fn remote_conn(tmp: &tempfile::TempDir, map: Value) -> Conn {
    let ctx = context::SpycContext {
        root: tmp.path().to_path_buf(),
        cwd: tmp.path().to_path_buf(),
        cursor_file: None,
        picks: vec![],
        inventory: vec![],
        filter: None,
        git_branch: None,
        project_home: None,
        search_root: None,
        session_name: String::new(),
        pid: 0,
        version: String::new(),
        archive_mounts: Vec::new(),
    };
    let ctx_path = context::context_path(tmp.path());
    context::write_context_file(&ctx_path, &ctx).unwrap();
    let mut conn = Conn::open(ctx_path, remote_loop(map));
    conn.initialize(Some("remote-tab"));
    conn
}

/// Through the map, a remote agent's search reads the checkout here for its
/// cwd there, and a worktree tool is refused saying where the tab runs.
#[test]
fn a_remote_tab_searches_through_its_map_and_is_refused_worktrees() {
    let tmp = tempfile::tempdir().unwrap();
    let src = std::fs::canonicalize(tmp.path()).unwrap().join("src");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(src.join("needle.txt"), "a needle here\n").unwrap();
    let mut conn = remote_conn(&tmp, json!([["/far/src", src]]));
    let found = conn.tool("search_paths", json!({"query": "needle"}));
    assert!(found.to_string().contains("needle.txt"), "{found}");
    let hits = conn.tool(
        "search_content",
        json!({"pattern": "needle", "root": "/far/src"}),
    );
    assert!(hits.to_string().contains("a needle here"), "{hits}");
    for name in ["create_worktree", "claim_worktree", "list_worktrees"] {
        let said = conn.tool(name, json!({"branch": "b", "path": "/far/src"}));
        let said = said.as_str().unwrap_or_default().to_string();
        assert!(
            said.contains("another host") && said.contains("buildbox"),
            "{name}: {said}"
        );
    }
}

/// With no map, a remote agent's search is refused naming the map, and
/// nothing of this machine's is read for it.
#[test]
fn a_remote_tab_with_no_map_is_refused_naming_it() {
    let tmp = tempfile::tempdir().unwrap();
    std::fs::write(tmp.path().join("needle.txt"), "a needle here\n").unwrap();
    let mut conn = remote_conn(&tmp, json!([]));
    for (name, args) in [
        ("search_content", json!({"pattern": "needle"})),
        ("search_paths", json!({"query": "needle"})),
        ("git_status", json!({})),
    ] {
        let said = conn.tool(name, args);
        let said = said.as_str().unwrap_or_default().to_string();
        assert!(
            said.contains("[remote.hosts.buildbox] has no map"),
            "{name}: {said}"
        );
        assert!(
            !said.contains("needle.txt"),
            "{name} read this machine: {said}"
        );
    }
}
