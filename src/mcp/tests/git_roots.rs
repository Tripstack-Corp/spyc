//! The git tools with a `root` below a worktree's top: they answer for the
//! worktree it is in. One in no repository says so, where an empty list would
//! read as a clean tree.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use super::super::protocol::dispatch;
use super::parse_response;
use crate::context;
use crate::git::test_support::branch_repo;

/// A context file for the project at `root`.
fn context_at(root: &Path) -> PathBuf {
    let ctx = context::SpycContext {
        root: root.to_path_buf(),
        cwd: root.to_path_buf(),
        cursor_file: None,
        picks: vec![],
        inventory: vec![],
        filter: None,
        git_branch: None,
        project_home: Some(root.to_path_buf()),
        search_root: Some(root.to_path_buf()),
        session_name: String::new(),
        pid: 0,
        version: String::new(),
        archive_mounts: Vec::new(),
    };
    let ctx_path = context::context_path(root);
    context::write_context_file(&ctx_path, &ctx).unwrap();
    ctx_path
}

/// `tool`'s reply for `root`: its text, a JSON list's items sorted as a status
/// comes in no fixed order, and whether it is an error.
fn asked(ctx_path: &Path, tool: &str, root: &Path) -> (String, bool) {
    let mut output = Vec::new();
    let args: Value = json!({"root": root.display().to_string()});
    dispatch(
        &mut output,
        &json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
                "params": {"name": tool, "arguments": args}})
        .to_string(),
        ctx_path,
        None,
    )
    .unwrap();
    let resp = parse_response(&output);
    let text = resp["result"]["content"][0]["text"].as_str();
    let text = text.unwrap_or_else(|| panic!("a text reply: {resp}"));
    let text = serde_json::from_str::<Vec<Value>>(text).map_or_else(
        |_| text.to_string(),
        |mut items| {
            items.sort_by_key(Value::to_string);
            Value::Array(items).to_string()
        },
    );
    (text, resp["result"]["isError"] == json!(true))
}

const TOOLS: [&str; 3] = ["git_status", "git_log", "git_diff"];

#[test]
fn a_root_below_the_top_answers_for_its_worktree() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let root = std::fs::canonicalize(tmp.path()).unwrap();
        let repo = branch_repo(&root);
        std::fs::write(repo.join("other/keep.txt"), "changed\n").unwrap();
        let ctx_path = context_at(&root);
        for tool in TOOLS {
            let top = asked(&ctx_path, tool, &repo);
            assert!(!top.1 && top.0.len() > 2, "premise: {tool}: {top:?}");
            assert_eq!(asked(&ctx_path, tool, &repo.join("proj")), top, "{tool}");
        }
    });
}

#[test]
fn a_root_in_no_repository_is_said_to_be_in_none() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let root = std::fs::canonicalize(tmp.path()).unwrap();
        let ctx_path = context_at(&root);
        for tool in TOOLS {
            let (said, error) = asked(&ctx_path, tool, &root);
            assert!(error, "{tool}: {said}");
            assert_eq!(
                said,
                format!("{tool}: {} is in no git repository", root.display())
            );
        }
    });
}
