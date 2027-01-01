//! Tests for the MCP server (dispatch, socket transport, client config).
//! Split out of mcp.rs during the 800-LoC decomposition; kept as one file
//! (the suite is ~660 lines, under the limit).

#![allow(clippy::wildcard_imports)]

use std::io::{self, Cursor};
use std::os::unix::net::UnixListener;

use serde_json::{Value, json};

use crate::mcp_cmd::McpCommand;

use super::framing::{read_lsp_message, send_message};
use super::protocol::dispatch;
use super::server::{
    discover_live_socket, handle_connection_of, handle_socket_connection, project_levels_in,
};
use super::*;

mod attribution;
mod claims;
mod coexistence;
mod control;
mod cut_short;
mod discovery;
mod git_below_top;
mod git_diff_base;
mod git_roots;
mod git_unread;
mod handed_back;
mod held_calls;
mod later_server;
mod moved_pane;
mod not_here;
mod parked_calls;
mod peer_closed;
mod private_state;
mod search_lines;
mod slow_replies;
mod status_events;
mod unknown_arguments;
mod wrong_arguments;

fn make_request(id: u64, method: &str, params: Value) -> String {
    let body = json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": method,
        "params": params
    })
    .to_string();
    format!("Content-Length: {}\r\n\r\n{}", body.len(), body)
}

fn parse_response(raw: &[u8]) -> Value {
    let s = std::str::from_utf8(raw).unwrap();
    let body_start = s.find("\r\n\r\n").unwrap() + 4;
    serde_json::from_str(&s[body_start..]).unwrap()
}

#[test]
fn initialize_response() {
    let input = make_request(1, "initialize", json!({}));
    let mut reader = Cursor::new(input.as_bytes().to_vec());
    let msg = read_lsp_message(&mut reader).unwrap();

    let mut output = Vec::new();
    dispatch(&mut output, &msg, Path::new("/tmp"), None).unwrap();
    let resp = parse_response(&output);
    assert_eq!(resp["result"]["protocolVersion"], PROTOCOL_VERSION);
    assert_eq!(resp["result"]["serverInfo"]["name"], "spyc");
    // The `instructions` field steers a launched agent toward spyc's tools.
    let instructions = resp["result"]["instructions"].as_str().unwrap();
    // Clients can repeat this field on every tool; workflows belong in the skill.
    assert!(
        instructions.len() <= 800,
        "shared instructions exceed the 800-byte context budget: {} bytes",
        instructions.len()
    );
    assert!(
        instructions.contains("search_content"),
        "names the search tool"
    );
    assert!(
        instructions.contains("get_spyc_context"),
        "tells it to ground first"
    );
    assert!(
        instructions.contains("spyc"),
        "frames the agent as running inside spyc"
    );
    assert!(
        instructions.contains("clean_worktree"),
        "names the full worktree lifecycle, not just create/remove"
    );
}

/// #1440: a spyc asked for 2024-11-05 answers 2024-11-05, for as long as a 3.0
/// proxy may run, and carries its reply budgets in the result's `_meta`: a
/// `default`, and the budget of each tool whose budget doesn't depend on its
/// arguments. A proxy that outlives this spyc waits on them.
#[test]
fn initialize_asked_for_2024_11_05_answers_it_with_the_reply_budgets() {
    let input = make_request(1, "initialize", json!({"protocolVersion": "2024-11-05"}));
    let mut reader = Cursor::new(input.into_bytes());
    let msg = read_lsp_message(&mut reader).unwrap();
    let mut output = Vec::new();
    dispatch(&mut output, &msg, Path::new("/tmp"), None).unwrap();
    let result = &parse_response(&output)["result"];
    assert_eq!(result["protocolVersion"], "2024-11-05", "{result}");
    let budgets = &result["_meta"]["io.github.tripstack-corp.spyc/replyBudgetsMs"];
    let ms = |d: std::time::Duration| u64::try_from(d.as_millis()).unwrap();
    let fallback = ms(super::deadline::reply_budget("no_such_tool", &Value::Null));
    assert_eq!(budgets["default"], fallback, "{result}");
    let tools = super::tool_schemas::tools();
    let names = tools["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t["name"].as_str());
    for name in names {
        if name == "wait_for_scope_clear" {
            // Its budget is the wait it asks for: the proxy reckons it.
            assert!(budgets.get(name).is_none(), "{name}: {budgets}");
            continue;
        }
        let own = ms(super::deadline::reply_budget(name, &Value::Null));
        assert_eq!(budgets[name], own, "{name}: {budgets}");
    }
}

#[test]
fn resources_list_response() {
    let mut output = Vec::new();
    dispatch(
        &mut output,
        &json!({"jsonrpc":"2.0","id":2,"method":"resources/list"}).to_string(),
        Path::new("/tmp"),
        None,
    )
    .unwrap();
    let resp = parse_response(&output);
    let resources = resp["result"]["resources"].as_array().unwrap();
    assert_eq!(resources.len(), 1);
    assert_eq!(resources[0]["uri"], CONTEXT_URI);
}

#[test]
fn resources_read_with_context_file() {
    let tmp = tempfile::tempdir().unwrap();
    let ctx = context::SpycContext {
        root: tmp.path().to_path_buf(),
        cwd: PathBuf::from("/home/user/project"),
        cursor_file: Some("main.rs".into()),
        picks: vec![],
        inventory: vec![],
        filter: None,
        git_branch: Some("develop".into()),
        project_home: None,
        search_root: None,
        on_another_host: None,
        session_name: String::new(),
        pid: 0,
        version: String::new(),
        archive_mounts: Vec::new(),
    };
    let ctx_path = context::context_path(tmp.path());
    context::write_context_file(&ctx_path, &ctx).unwrap();

    let mut output = Vec::new();
    dispatch(
        &mut output,
        &json!({"jsonrpc":"2.0","id":3,"method":"resources/read","params":{"uri":CONTEXT_URI}})
            .to_string(),
        &ctx_path,
        None,
    )
    .unwrap();
    let resp = parse_response(&output);
    let text = resp["result"]["contents"][0]["text"].as_str().unwrap();
    let inner: Value = serde_json::from_str(text).unwrap();
    assert_eq!(inner["cwd"], "/home/user/project");
    assert_eq!(inner["git_branch"], "develop");
}

#[test]
fn tools_list_response() {
    let mut output = Vec::new();
    dispatch(
        &mut output,
        &json!({"jsonrpc":"2.0","id":4,"method":"tools/list"}).to_string(),
        Path::new("/tmp"),
        None,
    )
    .unwrap();
    let resp = parse_response(&output);
    let tools = resp["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 28);
    assert_eq!(tools[0]["name"], "get_spyc_context");
    assert_eq!(tools[1]["name"], "report_status");
    assert_eq!(tools[2]["name"], "register_scope");
    assert_eq!(tools[3]["name"], "list_scopes");
    assert_eq!(tools[4]["name"], "release_scope");
    assert_eq!(tools[5]["name"], "wait_for_scope_clear");
    assert_eq!(tools[6]["name"], "navigate_to");
    assert_eq!(tools[7]["name"], "set_filter");
    assert_eq!(tools[8]["name"], "pick_files");
    assert_eq!(tools[9]["name"], "clear_picks");
    assert_eq!(tools[10]["name"], "create_worktree");
    assert_eq!(tools[11]["name"], "remove_worktree");
    assert_eq!(tools[12]["name"], "clean_worktree");
    assert_eq!(tools[13]["name"], "open_worktree");
    assert_eq!(tools[14]["name"], "get_file_content");
    assert_eq!(tools[15]["name"], "search_paths");
    assert_eq!(tools[16]["name"], "search_content");
    assert_eq!(tools[17]["name"], "search_picks");
    assert_eq!(tools[18]["name"], "search_inventory");
    assert_eq!(tools[19]["name"], "list_worktrees");
    assert_eq!(tools[20]["name"], "claim_worktree");
    assert_eq!(tools[21]["name"], "release_worktree");
    assert_eq!(tools[22]["name"], "git_status");
    assert_eq!(tools[23]["name"], "git_log");
    assert_eq!(tools[24]["name"], "git_diff");
    assert_eq!(tools[25]["name"], "get_pane_info");
    assert_eq!(tools[26]["name"], "post_to_board");
    assert_eq!(tools[27]["name"], "read_board");
}

#[test]
fn tools_call_returns_context() {
    let tmp = tempfile::tempdir().unwrap();
    let ctx = context::SpycContext {
        root: tmp.path().to_path_buf(),
        cwd: PathBuf::from("/projects/spyc"),
        cursor_file: Some("Cargo.toml".into()),
        picks: vec![PathBuf::from("src/main.rs")],
        inventory: vec![],
        filter: Some("*.rs".into()),
        git_branch: Some("feature".into()),
        project_home: None,
        search_root: None,
        on_another_host: None,
        session_name: String::new(),
        pid: 0,
        version: String::new(),
        archive_mounts: Vec::new(),
    };
    let ctx_path = context::context_path(tmp.path());
    context::write_context_file(&ctx_path, &ctx).unwrap();

    let mut output = Vec::new();
    dispatch(
            &mut output,
            &json!({"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"get_spyc_context","arguments":{}}}).to_string(),
            &ctx_path,
            None,
        )
        .unwrap();
    let resp = parse_response(&output);
    let text = resp["result"]["content"][0]["text"].as_str().unwrap();
    let inner: Value = serde_json::from_str(text).unwrap();
    assert_eq!(inner["cursor_file"], "Cargo.toml");
    assert_eq!(inner["filter"], "*.rs");
}

/// Every `tools/call` forwards a fire-and-forget `ToolCalled{name}` down the
/// command channel (when a live spyc is connected) so the `A` overlay can tally
/// per-tool usage — even for read tools the socket thread serves inline.
#[test]
fn tools_call_forwards_tool_called_telemetry() {
    let (tx, rx) = std::sync::mpsc::channel();
    let mut output = Vec::new();
    dispatch(
        &mut output,
        &json!({"jsonrpc":"2.0","id":9,"method":"tools/call","params":{"name":"get_spyc_context","arguments":{}}}).to_string(),
        Path::new("/tmp"),
        Some(&tx),
    )
    .unwrap();
    let req = rx.try_recv().expect("a ToolCalled was forwarded");
    match req.command {
        McpCommand::ToolCalled { name, .. } => assert_eq!(name, "get_spyc_context"),
        other => panic!("expected ToolCalled, got {other:?}"),
    }
}

#[test]
fn unknown_resource_returns_error() {
    let mut output = Vec::new();
    dispatch(
        &mut output,
        &json!({"jsonrpc":"2.0","id":6,"method":"resources/read","params":{"uri":"spyc://bogus"}})
            .to_string(),
        Path::new("/tmp"),
        None,
    )
    .unwrap();
    let resp = parse_response(&output);
    assert!(
        resp["error"]["message"]
            .as_str()
            .unwrap()
            .contains("Unknown resource")
    );
}

#[test]
fn notification_is_silent() {
    let mut output = Vec::new();
    dispatch(
        &mut output,
        &json!({"jsonrpc":"2.0","method":"notifications/initialized"}).to_string(),
        Path::new("/tmp"),
        None,
    )
    .unwrap();
    assert_eq!(output, [] as [u8; 0]);
}

/// JSON-RPC answers only requests: a response the agent sends, with a null
/// id or its own, gets nothing back (#2128).
#[test]
fn a_response_from_the_agent_gets_no_answer() {
    for response in [
        json!({"jsonrpc": "2.0", "id": null, "result": {}}),
        json!({"jsonrpc": "2.0", "id": 4, "result": {}}),
        json!({"jsonrpc": "2.0", "id": 5, "error": {"code": -32601, "message": "no such method"}}),
    ] {
        let mut output = Vec::new();
        dispatch(&mut output, &response.to_string(), Path::new("/tmp"), None).unwrap();
        assert_eq!(
            String::from_utf8_lossy(&output),
            "",
            "{response} was answered"
        );
    }
}

#[test]
fn search_paths_tool_walks_root() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    std::fs::create_dir_all(root.join(".git")).unwrap();
    std::fs::write(root.join("alpha.rs"), "").unwrap();
    std::fs::write(root.join("beta.rs"), "").unwrap();
    std::fs::write(root.join("gamma.txt"), "").unwrap();
    let ctx = context::SpycContext {
        root: tmp.path().to_path_buf(),
        cwd: root.to_path_buf(),
        cursor_file: None,
        picks: vec![],
        inventory: vec![],
        filter: None,
        git_branch: None,
        project_home: Some(root.to_path_buf()),
        search_root: Some(root.to_path_buf()),
        on_another_host: None,
        session_name: String::new(),
        pid: 0,
        version: String::new(),
        archive_mounts: Vec::new(),
    };
    let ctx_path = context::context_path(tmp.path());
    context::write_context_file(&ctx_path, &ctx).unwrap();

    let mut output = Vec::new();
    dispatch(
        &mut output,
        &json!({"jsonrpc":"2.0","id":7,"method":"tools/call",
                "params":{"name":"search_paths","arguments":{"query":"alpha"}}})
        .to_string(),
        &ctx_path,
        None,
    )
    .unwrap();
    let resp = parse_response(&output);
    let text = resp["result"]["content"][0]["text"].as_str().unwrap();
    let arr: Value = serde_json::from_str(text).unwrap();
    let paths: Vec<&str> = arr
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|v| v.as_str())
        .collect();
    assert!(paths.contains(&"alpha.rs"));
    assert!(!paths.contains(&"gamma.txt"));
}

/// `search_root` (the focused column's worktree root) takes precedence over
/// `project_home`. With a context whose `project_home` points at one tree but
/// `search_root` at a separate worktree, the walk scopes to `search_root` —
/// this is what makes MCP search follow the focused worktree (column `b` in a
/// different worktree searches its own tree, not the overall project anchor).
#[test]
fn search_root_overrides_project_home() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("main"); // PROJECT_HOME (column a)
    let worktree = tmp.path().join("wt"); // focused column b's worktree
    std::fs::create_dir_all(&home).unwrap();
    std::fs::create_dir_all(&worktree).unwrap();
    std::fs::write(home.join("in_home.rs"), "").unwrap();
    std::fs::write(worktree.join("in_worktree.rs"), "").unwrap();
    let ctx = context::SpycContext {
        root: tmp.path().to_path_buf(),
        cwd: worktree.clone(),
        cursor_file: None,
        picks: vec![],
        inventory: vec![],
        filter: None,
        git_branch: None,
        project_home: Some(home),
        search_root: Some(worktree),
        on_another_host: None,
        session_name: String::new(),
        pid: 0,
        version: String::new(),
        archive_mounts: Vec::new(),
    };
    let ctx_path = context::context_path(tmp.path());
    context::write_context_file(&ctx_path, &ctx).unwrap();

    let mut output = Vec::new();
    dispatch(
        &mut output,
        &json!({"jsonrpc":"2.0","id":17,"method":"tools/call",
                "params":{"name":"search_paths","arguments":{"query":"in_"}}})
        .to_string(),
        &ctx_path,
        None,
    )
    .unwrap();
    let resp = parse_response(&output);
    let text = resp["result"]["content"][0]["text"].as_str().unwrap();
    let arr: Value = serde_json::from_str(text).unwrap();
    let paths: Vec<&str> = arr
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|v| v.as_str())
        .collect();
    assert!(paths.contains(&"in_worktree.rs"), "walks search_root");
    assert!(!paths.contains(&"in_home.rs"), "ignores project_home");
}

/// The `root` argument overrides the focused column's search_root for the git
/// read tools — the unlock for an agent working in a *different* worktree than
/// the user's view. The context points at an empty non-repo dir; a `git_diff`
/// call with `root` set to a scratch repo (with an unstaged change) reflects
/// THAT repo, and a non-existent `root` is a clear tool error.
#[test]
fn git_diff_tool_honors_explicit_root_arg() {
    let tmp = tempfile::tempdir().unwrap();
    // The focused column points at an empty (non-repo) dir.
    let focused = tmp.path().join("focused");
    std::fs::create_dir_all(&focused).unwrap();
    // A separate scratch repo the agent is "working in", with an unstaged change.
    let repo = std::fs::canonicalize(tmp.path()).unwrap().join("repo");
    std::fs::create_dir(&repo).unwrap();
    crate::git::test_support::run_git(&repo, &["init", "-q", "--initial-branch=main"]);
    std::fs::write(repo.join("f.txt"), "v1\n").unwrap();
    crate::git::test_support::run_git(&repo, &["add", "."]);
    crate::git::test_support::run_git(&repo, &["commit", "-q", "-m", "first"]);
    std::fs::write(repo.join("f.txt"), "v2\n").unwrap();

    let ctx = context::SpycContext {
        root: tmp.path().to_path_buf(),
        cwd: focused.clone(),
        cursor_file: None,
        picks: vec![],
        inventory: vec![],
        filter: None,
        git_branch: None,
        project_home: Some(focused.clone()),
        search_root: Some(focused),
        on_another_host: None,
        session_name: String::new(),
        pid: 0,
        version: String::new(),
        archive_mounts: Vec::new(),
    };
    let ctx_path = context::context_path(tmp.path());
    context::write_context_file(&ctx_path, &ctx).unwrap();

    // git_diff with an explicit root → the scratch repo's diff (the empty
    // focused column would yield nothing).
    let mut output = Vec::new();
    dispatch(
        &mut output,
        &json!({"jsonrpc":"2.0","id":31,"method":"tools/call",
                "params":{"name":"git_diff","arguments":{"root": repo.display().to_string()}}})
        .to_string(),
        &ctx_path,
        None,
    )
    .unwrap();
    let resp = parse_response(&output);
    let text = resp["result"]["content"][0]["text"].as_str().unwrap();
    assert!(
        text.contains("diff --git a/f.txt b/f.txt"),
        "root-scoped diff:\n{text}"
    );
    assert!(
        text.contains("-v1") && text.contains("+v2"),
        "diff body:\n{text}"
    );

    // `unstaged:true` (index↔worktree) sees the same v1→v2 edit while it's
    // unstaged…
    let mut out_u = Vec::new();
    dispatch(
        &mut out_u,
        &json!({"jsonrpc":"2.0","id":33,"method":"tools/call",
                "params":{"name":"git_diff","arguments":{"root": repo.display().to_string(), "unstaged": true}}})
        .to_string(),
        &ctx_path,
        None,
    )
    .unwrap();
    let u_text = parse_response(&out_u)["result"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(
        u_text.contains("-v1") && u_text.contains("+v2"),
        "unstaged diff body:\n{u_text}"
    );
    // …but once staged, plain `git diff` (unstaged) is empty.
    crate::git::test_support::run_git(&repo, &["add", "f.txt"]);
    let mut out_u2 = Vec::new();
    dispatch(
        &mut out_u2,
        &json!({"jsonrpc":"2.0","id":34,"method":"tools/call",
                "params":{"name":"git_diff","arguments":{"root": repo.display().to_string(), "unstaged": true}}})
        .to_string(),
        &ctx_path,
        None,
    )
    .unwrap();
    let u2_text = parse_response(&out_u2)["result"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(u2_text, "", "unstaged diff empty once staged:\n{u2_text}");

    // A non-existent root is a clear tool error, not a silent fallback.
    let mut out_err = Vec::new();
    dispatch(
        &mut out_err,
        &json!({"jsonrpc":"2.0","id":32,"method":"tools/call",
                "params":{"name":"git_status","arguments":{"root": "/no/such/dir/xyz"}}})
        .to_string(),
        &ctx_path,
        None,
    )
    .unwrap();
    let body = parse_response(&out_err).to_string();
    assert!(body.contains("not a directory"), "bad root errors: {body}");
}

#[test]
fn search_content_tool_returns_matches() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    std::fs::create_dir_all(root.join(".git")).unwrap();
    std::fs::write(root.join("a.txt"), "hello world\n").unwrap();
    let ctx = context::SpycContext {
        root: tmp.path().to_path_buf(),
        cwd: root.to_path_buf(),
        cursor_file: None,
        picks: vec![],
        inventory: vec![],
        filter: None,
        git_branch: None,
        project_home: Some(root.to_path_buf()),
        search_root: Some(root.to_path_buf()),
        on_another_host: None,
        session_name: String::new(),
        pid: 0,
        version: String::new(),
        archive_mounts: Vec::new(),
    };
    let ctx_path = context::context_path(tmp.path());
    context::write_context_file(&ctx_path, &ctx).unwrap();

    let mut output = Vec::new();
    dispatch(
        &mut output,
        &json!({"jsonrpc":"2.0","id":8,"method":"tools/call",
                "params":{"name":"search_content","arguments":{"pattern":"hello"}}})
        .to_string(),
        &ctx_path,
        None,
    )
    .unwrap();
    let resp = parse_response(&output);
    let text = resp["result"]["content"][0]["text"].as_str().unwrap();
    let arr: Value = serde_json::from_str(text).unwrap();
    assert_eq!(arr.as_array().unwrap().len(), 1);
    assert_eq!(arr[0]["path"], "a.txt");
    assert_eq!(arr[0]["line"], 1);
}

/// #1977: a search hit's `text` is a preview of up to 400 characters, and the
/// answer says when the line was cut: `cut` is true for a line past 400 and
/// false for one of exactly 400 or fewer.
#[test]
fn a_search_hit_says_when_its_line_was_cut() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    std::fs::create_dir_all(root.join(".git")).unwrap();
    let long = format!("needle {}", "x".repeat(600));
    let full = format!("needle {}", "y".repeat(393));
    std::fs::write(
        root.join("a.txt"),
        format!("{long}\n{full}\nneedle short\n"),
    )
    .unwrap();
    let ctx_path = context::context_path(root);
    context::write_context_file(
        &ctx_path,
        &context::SpycContext {
            root: root.to_path_buf(),
            cwd: root.to_path_buf(),
            cursor_file: None,
            picks: vec![],
            inventory: vec![],
            filter: None,
            git_branch: None,
            project_home: Some(root.to_path_buf()),
            search_root: Some(root.to_path_buf()),
            on_another_host: None,
            session_name: String::new(),
            pid: 0,
            version: String::new(),
            archive_mounts: Vec::new(),
        },
    )
    .unwrap();
    let mut output = Vec::new();
    dispatch(
        &mut output,
        &json!({"jsonrpc":"2.0","id":8,"method":"tools/call",
                "params":{"name":"search_content","arguments":{"pattern":"needle"}}})
        .to_string(),
        &ctx_path,
        None,
    )
    .unwrap();
    let resp = parse_response(&output);
    let hits: Value =
        serde_json::from_str(resp["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    let hit = |line: u64| {
        hits.as_array()
            .and_then(|all| all.iter().find(|h| h["line"] == line))
            .unwrap_or_else(|| panic!("no hit on line {line}: {hits}"))
    };
    assert_eq!(full.chars().count(), 400, "premise");
    let cut = hit(1);
    let text = cut["text"].as_str().unwrap();
    assert_eq!(cut["cut"], true, "a line of 607 is cut: {cut}");
    assert_eq!(text.chars().count(), 401, "400 and the ellipsis: {text}");
    assert!(text.ends_with('…'), "{text}");
    assert_eq!(
        hit(2)["cut"],
        false,
        "a line of exactly 400 isn't: {}",
        hit(2)
    );
    assert_eq!(hit(2)["text"], full.as_str());
    assert_eq!(hit(3)["cut"], false, "{}", hit(3));
}

/// #1977, #2003: each content search tool's description says its hits' `text`
/// is the line as the file has it, tabs included, cut at 400 characters (`cut`
/// says so), control characters escaped, and that `get_file_content` returns
/// the bytes.
#[test]
fn a_search_hits_line_is_described_as_it_comes() {
    let mut output = Vec::new();
    dispatch(
        &mut output,
        &json!({"jsonrpc":"2.0","id":4,"method":"tools/list"}).to_string(),
        Path::new("/tmp"),
        None,
    )
    .unwrap();
    let resp = parse_response(&output);
    let tools = resp["result"]["tools"].as_array().unwrap();
    for name in ["search_content", "search_picks", "search_inventory"] {
        let tool = tools.iter().find(|t| t["name"] == name).unwrap();
        let text = tool["description"].as_str().unwrap();
        for want in [
            "the line as the file has it",
            "tabs included",
            "400 characters",
            "`cut`",
            r"escaped (`\u{202e}`)",
            "`get_file_content` returns the bytes",
        ] {
            assert!(
                text.contains(want),
                "{name}'s description lacks {want:?}: {text}"
            );
        }
    }
}

#[test]
fn search_picks_tool_only_picked_files() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    std::fs::write(root.join("picked.txt"), "TARGET in picked\n").unwrap();
    std::fs::write(root.join("unpicked.txt"), "TARGET in unpicked\n").unwrap();
    let ctx = context::SpycContext {
        root: tmp.path().to_path_buf(),
        cwd: root.to_path_buf(),
        cursor_file: None,
        // Picks stored as relative paths in spyc's UI; resolved
        // against cwd by the tool.
        picks: vec![PathBuf::from("picked.txt")],
        inventory: vec![],
        filter: None,
        git_branch: None,
        project_home: Some(root.to_path_buf()),
        search_root: Some(root.to_path_buf()),
        on_another_host: None,
        session_name: String::new(),
        pid: 0,
        version: String::new(),
        archive_mounts: Vec::new(),
    };
    let ctx_path = context::context_path(tmp.path());
    context::write_context_file(&ctx_path, &ctx).unwrap();

    let mut output = Vec::new();
    dispatch(
        &mut output,
        &json!({"jsonrpc":"2.0","id":9,"method":"tools/call",
                "params":{"name":"search_picks","arguments":{"pattern":"TARGET"}}})
        .to_string(),
        &ctx_path,
        None,
    )
    .unwrap();
    let resp = parse_response(&output);
    let text = resp["result"]["content"][0]["text"].as_str().unwrap();
    let arr: Value = serde_json::from_str(text).unwrap();
    let paths: Vec<&str> = arr
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|v| v["path"].as_str())
        .collect();
    assert!(paths.contains(&"picked.txt"));
    assert!(
        !paths.iter().any(|p| p.contains("unpicked")),
        "unpicked file leaked into results: {paths:?}"
    );
}

#[test]
fn read_lsp_message_parses() {
    let body = r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#;
    let framed = format!("Content-Length: {}\r\n\r\n{}", body.len(), body);
    let mut reader = Cursor::new(framed.as_bytes().to_vec());
    let msg = read_lsp_message(&mut reader).unwrap();
    assert_eq!(msg, body);
}

#[test]
fn socket_server_responds() {
    let tmp = tempfile::tempdir().unwrap();
    let ctx = context::SpycContext {
        root: tmp.path().to_path_buf(),
        cwd: PathBuf::from("/test"),
        cursor_file: None,
        picks: vec![],
        inventory: vec![],
        filter: None,
        git_branch: None,
        project_home: None,
        search_root: None,
        on_another_host: None,
        session_name: String::new(),
        pid: 0,
        version: String::new(),
        archive_mounts: Vec::new(),
    };
    let ctx_path = context::context_path(tmp.path());
    context::write_context_file(&ctx_path, &ctx).unwrap();

    // Use a temp socket path to avoid interfering with a running instance.
    let sock_path = tmp.path().join("test-mcp.sock");
    let listener = bind_test_socket(&sock_path);

    let (cmd_tx, _cmd_rx) = std::sync::mpsc::channel();
    let ctx_for_thread = ctx_path;
    std::thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        handle_socket_connection(stream, &ctx_for_thread, &cmd_tx).unwrap_or(());
    });

    // The listener is bound (and listening) before the accept thread spawns, so
    // the client connects into the backlog immediately — no readiness wait.
    let stream = UnixStream::connect(&sock_path).unwrap();
    let mut reader = io::BufReader::new(stream.try_clone().unwrap());
    let mut writer = stream;

    let body = json!({"jsonrpc":"2.0","id":1,"method":"tools/list","params":{}}).to_string();
    send_message(&mut writer, &body).unwrap();

    let response = read_lsp_message(&mut reader).unwrap();
    assert!(response.contains("get_spyc_context"));
}

#[test]
fn disconnect_notification_routes_through_channel() {
    let tmp = tempfile::tempdir().unwrap();
    let ctx = context::SpycContext {
        root: tmp.path().to_path_buf(),
        cwd: PathBuf::from("/test"),
        cursor_file: None,
        picks: vec![],
        inventory: vec![],
        filter: None,
        git_branch: None,
        project_home: None,
        search_root: None,
        on_another_host: None,
        session_name: String::new(),
        pid: 0,
        version: String::new(),
        archive_mounts: Vec::new(),
    };
    let ctx_path = context::context_path(tmp.path());
    context::write_context_file(&ctx_path, &ctx).unwrap();

    let sock_path = tmp.path().join("test-disconnect.sock");
    let listener = bind_test_socket(&sock_path);

    let (cmd_tx, cmd_rx) = std::sync::mpsc::channel();
    let ctx_for_thread = ctx_path;
    std::thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        handle_socket_connection(stream, &ctx_for_thread, &cmd_tx).unwrap_or(());
    });

    // Listener is bound before the accept thread spawns; connect immediately.
    let mut stream = UnixStream::connect(&sock_path).unwrap();
    let notification = json!({
        "jsonrpc": "2.0",
        "method": "spyc/disconnected",
        "params": { "new_pid": 99999 }
    });
    send_message(&mut stream, &notification.to_string()).unwrap();
    drop(stream); // close connection so handler exits

    let req = cmd_rx
        .recv_timeout(std::time::Duration::from_secs(2))
        .unwrap();
    match req.command {
        McpCommand::Disconnected { new_pid } => assert_eq!(new_pid, 99999),
        other => panic!("expected Disconnected, got {other:?}"),
    }
}

#[test]
fn socket_path_contains_pid() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let path = socket_path().expect("override is Some");
        let pid = std::process::id();
        assert!(path.to_string_lossy().contains(&format!("mcp-{pid}.sock")));
    });
}

#[test]
fn mcp_state_dir_is_the_one_state_root() {
    // The defect: `mcp::state_dir` read $HOME directly and ignored
    // $XDG_STATE_HOME, so with XDG set the socket and trusted-root sidecar
    // landed in ~/.local/state/spyc while marks/harpoon/frecency went to
    // $XDG_STATE_HOME/spyc — state split across two directories, and the
    // sidecar's trust argument made about a path nothing else used.
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let mcp_dir = crate::mcp::state_dir().expect("override is Some");
        assert_eq!(mcp_dir, tmp.path());

        // The socket and the sidecar follow it, so everything shares one root.
        let sock = socket_path().expect("override is Some");
        assert!(
            sock.starts_with(tmp.path()),
            "socket {sock:?} escaped the state root"
        );
        let marker = crate::mcp::root_marker_path_in(&mcp_dir, std::process::id());
        assert!(marker.starts_with(tmp.path()));
    });
}

#[test]
fn no_state_dir_yields_no_socket_path() {
    // With neither $XDG_STATE_HOME nor $HOME set there is nowhere trustworthy
    // to put the socket. The pre-unification code fell back to a
    // world-readable bare `/tmp`, where a predictable `mcp-<pid>.sock` name
    // invites squatting; callers now decline the feature instead.
    //
    // Injected rather than env-mutated: `std::env::set_var` is unsafe in
    // edition 2024, and the house rule is to avoid unsafe.
    assert_eq!(super::socket_path_in(None, 1234), None);
    let dir = std::path::PathBuf::from("/some/state/root");
    assert_eq!(
        super::socket_path_in(Some(dir.clone()), 1234),
        Some(dir.join("mcp-1234.sock"))
    );
}

// ── Project-scoped discovery ──────────────────────────────
//
// A running spyc records its root in an owner-private sidecar,
// `<state>/mcp-<pid>.root`. Discovery reads those and nothing in the caller's
// tree, so no file a repository ships can steer it.

fn touch_context(dir: &Path, pid: u32) {
    std::fs::write(dir.join(format!(".spyc-context-{pid}.json")), b"{}").unwrap();
}

/// Write the sidecar recording that `pid` is rooted at `root`, as a live spyc
/// does next to its socket.
fn touch_root_marker(state_dir: &Path, pid: u32, root: &Path) {
    std::fs::create_dir_all(state_dir).unwrap();
    let canon = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    std::fs::write(
        state_dir.join(format!("mcp-{pid}.root")),
        canon.to_string_lossy().as_bytes(),
    )
    .unwrap();
}

/// The spycs `state_dir` records as rooted nearest above `start`.
fn collect_project_pids_in(start: &Path, state_dir: &Path) -> Vec<u32> {
    project_levels_in(start, state_dir)
        .into_iter()
        .next()
        .unwrap_or_default()
}

/// Leave a socket file at `sock`, in place of any there, that refuses every
/// connect, as a gone spyc's does.
fn refusing(sock: &Path) {
    let _ = std::fs::remove_file(sock);
    crate::pane::jar::test_dir::dead_socket(sock);
}

#[test]
fn collect_pids_finds_a_spyc_rooted_at_the_callers_dir() {
    let tmp = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    touch_root_marker(state.path(), 42, tmp.path());
    assert_eq!(collect_project_pids_in(tmp.path(), state.path()), vec![42]);
}

#[test]
fn collect_pids_finds_a_spyc_rooted_above_the_caller() {
    // spyc rooted at /tmp/.../proj; claude in /tmp/.../proj/src/sub.
    let tmp = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let proj = tmp.path().join("proj");
    let sub = proj.join("src").join("sub");
    std::fs::create_dir_all(&sub).unwrap();
    touch_root_marker(state.path(), 7, &proj);
    assert_eq!(collect_project_pids_in(&sub, state.path()), vec![7]);
}

#[test]
fn collect_pids_prefers_the_nearest_root() {
    // A spyc at /proj and another at /proj/inner. Caller in
    // /proj/inner should NOT see /proj's spyc — locality
    // beats inheritance.
    let tmp = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let proj = tmp.path().join("proj");
    let inner = proj.join("inner");
    std::fs::create_dir_all(&inner).unwrap();
    touch_root_marker(state.path(), 1, &proj);
    touch_root_marker(state.path(), 2, &inner);
    assert_eq!(collect_project_pids_in(&inner, state.path()), vec![2]);
    assert_eq!(collect_project_pids_in(&proj, state.path()), vec![1]);
}

/// #99: a spyc with several projects open lists one root per line. An agent
/// under any of them finds it, and the nearest root wins across every line of
/// every sidecar.
#[test]
fn collect_pids_matches_any_root_a_sidecar_lists() {
    let tmp = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let base = std::fs::canonicalize(tmp.path()).unwrap();
    let (a, b, inner) = (base.join("a"), base.join("b"), base.join("b/inner"));
    std::fs::create_dir_all(&a).unwrap();
    std::fs::create_dir_all(&inner).unwrap();
    std::fs::write(
        state.path().join("mcp-42.root"),
        format!("{}\n{}", a.display(), b.display()),
    )
    .unwrap();
    touch_root_marker(state.path(), 7, &inner);
    assert_eq!(collect_project_pids_in(&a, state.path()), vec![42]);
    assert_eq!(collect_project_pids_in(&b, state.path()), vec![42]);
    assert_eq!(collect_project_pids_in(&inner, state.path()), vec![7]);
}

#[test]
fn collect_pids_returns_all_pids_at_same_dir() {
    // Two spyc instances rooted at the same dir → both candidates.
    let tmp = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    touch_root_marker(state.path(), 100, tmp.path());
    touch_root_marker(state.path(), 200, tmp.path());
    let mut pids = collect_project_pids_in(tmp.path(), state.path());
    pids.sort_unstable();
    assert_eq!(pids, vec![100, 200]);
}

#[test]
fn collect_pids_never_sees_a_sibling_project() {
    let tmp = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let project_a = tmp.path().join("a");
    let project_b = tmp.path().join("b");
    std::fs::create_dir_all(&project_a).unwrap();
    std::fs::create_dir_all(&project_b).unwrap();
    touch_root_marker(state.path(), 99, &project_b);
    assert_eq!(
        collect_project_pids_in(&project_a, state.path()),
        [] as [u32; 0]
    );
}

/// The attack the in-tree marker invited: a cloned repo ships
/// `.spyc-context-<pid>.json` naming a victim spyc rooted elsewhere. The tree
/// isn't consulted at all now, so the planted file changes nothing.
#[test]
fn collect_pids_ignores_a_marker_planted_in_the_tree() {
    let clone = tempfile::tempdir().unwrap();
    let real = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    touch_context(clone.path(), 4242);
    touch_root_marker(state.path(), 4242, real.path());
    assert_eq!(
        collect_project_pids_in(clone.path(), state.path()),
        [] as [u32; 0]
    );
}

/// No sidecar, no spyc: a marker in the tree on its own isn't evidence of one.
#[test]
fn collect_pids_requires_a_root_sidecar() {
    let tmp = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    touch_context(tmp.path(), 55);
    assert_eq!(
        collect_project_pids_in(tmp.path(), state.path()),
        [] as [u32; 0]
    );
}

/// A sidecar is the root's only record, so when a spyc's root moves (a
/// `spyc -r` restoring a project elsewhere) discovery follows it.
#[test]
fn collect_pids_follows_a_rewritten_root() {
    let tmp = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let launch = tmp.path().join("launch");
    let restored = tmp.path().join("restored");
    std::fs::create_dir_all(&launch).unwrap();
    std::fs::create_dir_all(&restored).unwrap();
    touch_root_marker(state.path(), 9, &launch);
    touch_root_marker(state.path(), 9, &restored);
    assert_eq!(collect_project_pids_in(&restored, state.path()), vec![9]);
    assert_eq!(
        collect_project_pids_in(&launch, state.path()),
        [] as [u32; 0]
    );
}

/// #2675: a root is recorded as it was given, with no look at its disk, which
/// may not answer. One given through a link is found all the same.
#[test]
fn a_root_is_recorded_without_a_look_at_it() {
    let tmp = tempfile::tempdir().unwrap();
    let (real, link) = (tmp.path().join("real"), tmp.path().join("link"));
    std::fs::create_dir(&real).unwrap();
    std::os::unix::fs::symlink(&real, &link).unwrap();
    let state = tmp.path().join("state");
    std::fs::create_dir(&state).unwrap();
    crate::state::with_state_root(&state, || crate::mcp::record_roots(&[link.as_path()]));
    let ours = std::process::id();
    let recorded = std::fs::read_to_string(state.join(format!("mcp-{ours}.root"))).unwrap();
    assert_eq!(recorded, link.to_str().unwrap(), "its disk was asked");
    assert_eq!(collect_project_pids_in(&real, &state), vec![ours]);
}

/// A spyc that died without tearing down leaves its sidecar and socket, and
/// one that died as it restarted the word that it does (#2273). They are
/// swept at the next start, and a live one's never are.
#[test]
fn orphan_root_markers_are_swept_and_live_ones_kept() {
    let state = tempfile::tempdir().unwrap();
    let ours = std::process::id();
    let dead = 999_999_999;
    // pid 1 (init / launchd) is always alive and never ours.
    for name in [
        "mcp-1.root".to_string(),
        format!("mcp-{ours}.root"),
        format!("mcp-{ours}.sock"),
        format!("mcp-{dead}.root"),
        format!("mcp-{dead}.sock"),
        format!("mcp-{dead}.restarting"),
        format!("mcp-{ours}.token"),
        format!("mcp-{dead}.token"),
        "mcp-owners.json".to_string(),
    ] {
        std::fs::write(state.path().join(name), b"x").unwrap();
    }
    assert_eq!(sweep_orphan_root_markers(state.path(), ours), 4);
    let mut left: Vec<String> = std::fs::read_dir(state.path())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    left.sort();
    let mut want = vec![
        "mcp-1.root".to_string(),
        "mcp-owners.json".to_string(),
        format!("mcp-{ours}.root"),
        format!("mcp-{ours}.sock"),
        format!("mcp-{ours}.token"),
    ];
    want.sort();
    assert_eq!(left, want);
}

/// A status hook whose launching spyc restarted reaches the live spyc rooted
/// above it, as the proxy does. Without a pane id it would land on the focused
/// tab, and without a named socket spyc never launched the agent: neither
/// reports anywhere.
#[test]
fn a_status_report_finds_a_restarted_spyc() {
    let state = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    crate::state::with_state_root(state.path(), || {
        let dir = state_dir().unwrap();
        touch_root_marker(&dir, std::process::id(), project.path());
        let _live = UnixListener::bind(socket_path_for(std::process::id()).unwrap()).unwrap();
        let dead = dir.join("mcp-999999999.sock");
        let dead = dead.to_str().unwrap();

        assert!(report_stream(dead, Some("pane"), project.path(), None).is_some());
        assert!(report_stream(dead, None, project.path(), None).is_none());
        assert!(report_stream("", Some("pane"), project.path(), None).is_none());
    });
}

#[test]
fn discover_live_socket_returns_none_with_no_spyc_rooted_above() {
    let tmp = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    crate::state::with_state_root(state.path(), || {
        assert!(discover_live_socket(tmp.path()).is_none());
    });
}

/// A live spyc whose socket refuses a connect keeps its socket (#2052). macOS
/// refuses a connect past a full listen queue, so a busy spyc refuses while it
/// runs; here its listener has closed, which refuses on Linux too, under a pid
/// that lives: this test's. A status hook whose own connect is refused goes on
/// to discovery, as the proxy does, and neither may take the socket away.
#[test]
fn a_refused_connect_never_removes_a_live_spycs_socket() {
    let state = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    crate::state::with_state_root(state.path(), || {
        let live = std::process::id();
        touch_root_marker(&state_dir().unwrap(), live, project.path());
        let sock = socket_path_for(live).unwrap();
        refusing(&sock);
        let refused = std::os::unix::net::UnixStream::connect(&sock).unwrap_err();
        assert_eq!(
            refused.kind(),
            io::ErrorKind::ConnectionRefused,
            "premise: the socket refuses"
        );

        let named = sock.to_str().unwrap();
        assert!(report_stream(named, Some("pane"), project.path(), None).is_none());
        assert!(
            sock.symlink_metadata().is_ok(),
            "a status hook removed a live spyc's socket on a refused connect"
        );
        assert!(discover_live_socket(project.path()).is_none());
        assert!(
            sock.symlink_metadata().is_ok(),
            "discovery removed a live spyc's socket on a refused connect"
        );
    });
}

/// A socket whose spyc has gone, its pid naming no process, is removed by the
/// discovery that finds it.
#[test]
fn discovery_removes_a_gone_spycs_socket() {
    let state = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    crate::state::with_state_root(state.path(), || {
        // Past the largest pid Linux or macOS gives.
        let gone = 999_999_999;
        assert!(
            !crate::sysinfo::pid_alive(gone),
            "premise: no process has the pid"
        );
        touch_root_marker(&state_dir().unwrap(), gone, project.path());
        let sock = socket_path_for(gone).unwrap();
        refusing(&sock);

        assert!(discover_live_socket(project.path()).is_none());
        assert!(
            sock.symlink_metadata().is_err(),
            "discovery kept the socket of a spyc that has gone"
        );
    });
}

#[test]
fn get_file_content_blocks_path_traversal() {
    let tmp = tempfile::tempdir().unwrap();
    let project = tmp.path().join("project");
    std::fs::create_dir_all(&project).unwrap();

    // Create a file outside the project directory.
    let secret = tmp.path().join("secret.txt");
    std::fs::write(&secret, "top secret").unwrap();

    // Create a file inside the project directory.
    std::fs::write(project.join("ok.txt"), "public").unwrap();

    // Set up context with cwd = project.
    let ctx = context::SpycContext {
        root: tmp.path().to_path_buf(),
        cwd: project,
        cursor_file: None,
        picks: vec![],
        inventory: vec![],
        filter: None,
        git_branch: None,
        project_home: None,
        search_root: None,
        on_another_host: None,
        session_name: String::new(),
        pid: 0,
        version: String::new(),
        archive_mounts: Vec::new(),
    };
    let ctx_path = context::context_path(tmp.path());
    context::write_context_file(&ctx_path, &ctx).unwrap();

    // Reading a file inside cwd should succeed.
    let mut output = Vec::new();
    dispatch(
        &mut output,
        &json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{
            "name":"get_file_content","arguments":{"path":"ok.txt"}
        }})
        .to_string(),
        &ctx_path,
        None,
    )
    .unwrap();
    let resp = parse_response(&output);
    assert!(
        resp["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("public")
    );

    // Traversal via ../secret.txt should be blocked.
    let mut output = Vec::new();
    dispatch(
        &mut output,
        &json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{
            "name":"get_file_content","arguments":{"path":"../secret.txt"}
        }})
        .to_string(),
        &ctx_path,
        None,
    )
    .unwrap();
    let resp = parse_response(&output);
    assert!(
        resp["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("outside the project root")
    );
}

#[test]
fn get_file_content_resolves_relative_against_search_root() {
    // search_root (the repo root) differs from cwd (a subdir). A relative path
    // as `search_paths`/`search_content` return them (repo-root-relative) must
    // resolve against the search root, not cwd — so search results read back.
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("repo");
    let sub = root.join("sub");
    std::fs::create_dir_all(&sub).unwrap();
    std::fs::write(root.join("top.txt"), "from-root").unwrap();
    let ctx = context::SpycContext {
        root: tmp.path().to_path_buf(),
        cwd: sub,
        cursor_file: None,
        picks: vec![],
        inventory: vec![],
        filter: None,
        git_branch: None,
        project_home: None,
        search_root: Some(root),
        on_another_host: None,
        session_name: String::new(),
        pid: 0,
        version: String::new(),
        archive_mounts: Vec::new(),
    };
    let ctx_path = context::context_path(tmp.path());
    context::write_context_file(&ctx_path, &ctx).unwrap();
    let mut output = Vec::new();
    dispatch(
        &mut output,
        &json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{
            "name":"get_file_content","arguments":{"path":"top.txt"}
        }})
        .to_string(),
        &ctx_path,
        None,
    )
    .unwrap();
    let resp = parse_response(&output);
    assert!(
        resp["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("from-root"),
        "search-root-relative path should resolve against search_root, not cwd"
    );
}

/// Bind a Unix socket for a roundtrip test, panicking with a clear message
/// (not a bare OS error) if a restricted sandbox refuses the bind.
fn bind_test_socket(path: &std::path::Path) -> UnixListener {
    UnixListener::bind(path).unwrap_or_else(|e| {
        panic!(
            "MCP socket test needs a real Unix socket; bind at {} failed ({e}). \
             If this is a restricted sandbox, rerun under normal permissions.",
            path.display()
        )
    })
}

/// A permission-denied bind is reported as a sandbox hint pointing at
/// rerunning under normal permissions, carrying the socket path.
#[test]
fn socket_bind_error_permission_denied_points_to_rerun() {
    let err = std::io::Error::from(std::io::ErrorKind::PermissionDenied);
    let msg =
        super::server::socket_bind_error(err, std::path::Path::new("/run/spyc-x.sock")).to_string();
    assert!(msg.contains("rerun under normal permissions"), "got: {msg}");
    assert!(msg.contains("/run/spyc-x.sock"), "got: {msg}");
}

/// A non-permission bind error keeps a plain path context (no misleading
/// sandbox hint).
#[test]
fn socket_bind_error_other_is_plain_context() {
    let err = std::io::Error::from(std::io::ErrorKind::AddrInUse);
    let msg =
        super::server::socket_bind_error(err, std::path::Path::new("/run/spyc-x.sock")).to_string();
    assert!(msg.contains("binding MCP socket"), "got: {msg}");
    assert!(
        !msg.contains("rerun under normal permissions"),
        "must not mislabel a non-permission error as a sandbox: {msg}"
    );
}

#[test]
fn idle_prompt_notification_downgrades_blocked_to_done() {
    use super::effective_report_state as eff;

    // The bug: Claude's ~60s "waiting for your input" idle nudge fires the
    // Notification hook (configured `blocked`) → both idle panes flipped to the
    // red "needs me" square. An idle_prompt is finished+waiting → `done`.
    let idle = r#"{"hook_event_name":"Notification","notification_type":"idle_prompt","message":"Claude is waiting for your input"}"#;
    assert_eq!(eff("blocked", idle), "done");

    // A real permission prompt stays blocked (both the Notification variant and
    // the PermissionRequest event — which fires for tool-permission prompts).
    let perm = r#"{"hook_event_name":"Notification","notification_type":"permission_prompt","message":"Claude needs your permission"}"#;
    assert_eq!(eff("blocked", perm), "blocked");
    let perm_req = r#"{"hook_event_name":"PermissionRequest","tool_name":"Bash"}"#;
    assert_eq!(eff("blocked", perm_req), "blocked");

    // Non-blocked states pass through untouched, and an empty / unparseable
    // payload leaves the configured state alone (never accidentally downgrade).
    assert_eq!(eff("working", idle), "working");
    assert_eq!(eff("done", idle), "done");
    assert_eq!(eff("blocked", ""), "blocked");
    assert_eq!(eff("blocked", "not json"), "blocked");
}

/// Claude Code's `Stop` lists the background work and scheduled wakeups that
/// will start another turn; a turn that ends with either pending is `waiting`,
/// not `done`. The raw payload goes through `read_payload` first, as the
/// reporter's does.
#[test]
fn stop_with_pending_background_work_reports_waiting() {
    let eff = |configured: &'static str, raw: &str| {
        let normalized =
            crate::agent::status_hook::read_payload(raw.as_bytes()).unwrap_or_default();
        super::effective_report_state(configured, &normalized)
    };
    let task = r#"{"id":"b1","type":"shell","status":"running","description":"CI","command":"gh run watch"}"#;
    let cron = r#"{"id":"c1","schedule":"*/5 * * * *","recurring":false,"prompt":"check CI"}"#;
    let stop = |tasks: &str, crons: &str| {
        format!(
            r#"{{"hook_event_name":"Stop","stop_hook_active":false,"last_assistant_message":"merged","background_tasks":[{tasks}],"session_crons":[{crons}]}}"#
        )
    };

    assert_eq!(eff("done", &stop(task, "")), "waiting", "a running shell");
    assert_eq!(
        eff("done", &stop("", cron)),
        "waiting",
        "a scheduled wakeup"
    );
    assert_eq!(eff("done", &stop("", "")), "done", "nothing will wake it");
    assert_eq!(
        eff(
            "done",
            r#"{"hook_event_name":"Stop","stop_hook_active":false}"#
        ),
        "done",
        "an agent whose Stop lists no work at all"
    );
    // Only the turn-ending `done` of a `Stop` becomes `waiting`.
    let prompt = format!(
        r#"{{"hook_event_name":"UserPromptSubmit","source":"system","background_tasks":[{task}]}}"#
    );
    assert_eq!(eff("working", &prompt), "working");
    assert_eq!(eff("blocked", &stop(task, "")), "blocked");
}

#[test]
fn agy_stop_remaps_pending_background_work_and_user_cancellation() {
    let eff = |configured: &'static str, raw: &str| {
        let normalized =
            crate::agent::status_hook::read_payload(raw.as_bytes()).unwrap_or_default();
        super::effective_report_state(configured, &normalized)
    };
    let stop = |reason: &str, fully_idle: bool| {
        format!(
            r#"{{"conversationId":"conv-1","executionNum":1,"terminationReason":"{reason}","error":"","fullyIdle":{fully_idle}}}"#
        )
    };

    assert_eq!(eff("done", &stop("NO_TOOL_CALL", true)), "done");
    assert_eq!(
        eff("done", &stop("NO_TOOL_CALL", false)),
        "waiting",
        "fullyIdle: false means background subagents or tasks are still running"
    );
    assert_eq!(
        eff("done", &stop("USER_CANCELED", true)),
        "idle",
        "a cancelled turn returns to idle without lighting the done square"
    );
    assert_eq!(
        eff("done", &stop("USER_CANCELED", false)),
        "waiting",
        "background work that outlives a cancelled turn keeps the tab waiting"
    );
    assert_eq!(eff("working", &stop("USER_CANCELED", true)), "working");
}

#[test]
fn session_id_piggybacks_from_hook_payload() {
    use super::session_id_from_hook_payload as sid;

    // Claude includes `session_id` (+ transcript_path/cwd/hook_event_name) in
    // every hook payload; we lift just the id to pin the pane's conversation.
    let payload = r#"{"hook_event_name":"UserPromptSubmit","session_id":"abc-123","transcript_path":"/x/y.jsonl","cwd":"/proj"}"#;
    assert_eq!(sid(payload), Some("abc-123".to_string()));

    // Agy's payload is camelCase throughout (protojson), so its conversation id
    // is `conversationId` — a `session_id`-only lift silently never pinned an agy
    // tab, leaving it on the spawn-proximity guess.
    let agy = r#"{"conversationId":"ec33ebf9-0cba-4100-8142-c61503f6c587","workspacePaths":["/proj"],"transcriptPath":"/proj/.gemini/antigravity-cli/transcript.jsonl","modelName":"auto"}"#;
    assert_eq!(
        sid(agy),
        Some("ec33ebf9-0cba-4100-8142-c61503f6c587".to_string())
    );

    // Absent / empty / unparseable ⇒ None (the reporter then omits it; a direct
    // agent report_status call has no payload at all).
    assert_eq!(sid(r#"{"hook_event_name":"Stop"}"#), None);
    assert_eq!(sid(r#"{"session_id":""}"#), None);
    assert_eq!(sid(r#"{"conversationId":""}"#), None);
    // An empty `session_id` must not shadow a usable `conversationId`.
    assert_eq!(
        sid(r#"{"session_id":"","conversationId":"c-1"}"#),
        Some("c-1".to_string())
    );
    assert_eq!(sid(""), None);
    assert_eq!(sid("not json"), None);
}

// ── reading a member of a mounted archive ─────────────────────────────────

/// A zip holding one text member, plus a context file that says it's mounted.
fn mounted_zip(dir: &std::path::Path, staging: &std::path::Path) -> (PathBuf, PathBuf) {
    use std::io::Write as _;
    let archive = dir.join("pkg.zip");
    let file = std::fs::File::create(&archive).unwrap();
    let mut w = zip::ZipWriter::new(file);
    let opts = zip::write::SimpleFileOptions::default();
    w.start_file("README.md", opts).unwrap();
    w.write_all(b"# from inside the archive\n").unwrap();
    w.start_file("src/main.rs", opts).unwrap();
    w.write_all(b"fn main() {}\n").unwrap();
    w.finish().unwrap();

    let ctx = context::SpycContext {
        root: dir.to_path_buf(),
        // The user is standing inside the mount, which is what makes `cwd` a
        // path that is not a directory.
        cwd: archive.clone(),
        cursor_file: Some("README.md".into()),
        picks: vec![],
        inventory: vec![],
        filter: None,
        git_branch: None,
        project_home: Some(dir.to_path_buf()),
        search_root: Some(dir.to_path_buf()),
        on_another_host: None,
        session_name: String::new(),
        pid: 0,
        version: String::new(),
        archive_mounts: vec![context::ArchiveMountRef {
            root: archive.clone(),
            staging: staging.to_path_buf(),
            source: None,
            apart: Vec::new(),
        }],
    };
    let ctx_path = context::context_path(dir);
    context::write_context_file(&ctx_path, &ctx).unwrap();
    (archive, ctx_path)
}

fn call_get_file_content(ctx_path: &std::path::Path, path: &str) -> Value {
    let mut output = Vec::new();
    dispatch(
        &mut output,
        &json!({"jsonrpc":"2.0","id":1,"method":"tools/call",
                "params":{"name":"get_file_content","arguments":{"path":path}}})
        .to_string(),
        ctx_path,
        None,
    )
    .unwrap();
    parse_response(&output)
}

/// The point of the feature: a member's bytes come back even though nothing is on
/// disk at that path. `canonicalize` fails with ENOTDIR there, so this has to be
/// answered before the ordinary file path is tried at all.
#[test]
fn get_file_content_reads_a_member_of_a_mounted_archive() {
    let tmp = tempfile::tempdir().unwrap();
    let staging = tmp.path().join("staging");
    let (archive, ctx_path) = mounted_zip(tmp.path(), &staging);

    let resp = call_get_file_content(&ctx_path, &archive.join("README.md").display().to_string());
    assert_eq!(
        resp["result"]["content"][0]["text"].as_str(),
        Some("# from inside the archive\n"),
        "{resp}"
    );
}

/// An agent asking about "the file I'm looking at" sends a relative path, which
/// resolves against the user's cwd — inside the mount.
#[test]
fn get_file_content_resolves_a_relative_member_against_the_mount() {
    let tmp = tempfile::tempdir().unwrap();
    let staging = tmp.path().join("staging");
    let (_archive, ctx_path) = mounted_zip(tmp.path(), &staging);

    let resp = call_get_file_content(&ctx_path, "src/main.rs");
    assert_eq!(
        resp["result"]["content"][0]["text"].as_str(),
        Some("fn main() {}\n"),
        "{resp}"
    );
}

/// The staged copy wins: it's what the user is looking at, so an edit they
/// haven't written back yet is what the agent should see — not the stale bytes
/// still in the container.
#[test]
fn a_staged_member_is_read_from_staging_not_the_container() {
    let tmp = tempfile::tempdir().unwrap();
    let staging = tmp.path().join("staging");
    let (archive, ctx_path) = mounted_zip(tmp.path(), &staging);
    std::fs::create_dir_all(&staging).unwrap();
    std::fs::write(staging.join("README.md"), b"edited, not yet written back\n").unwrap();

    let resp = call_get_file_content(&ctx_path, &archive.join("README.md").display().to_string());
    assert_eq!(
        resp["result"]["content"][0]["text"].as_str(),
        Some("edited, not yet written back\n"),
        "{resp}"
    );
}

/// A member's copy isn't always at its own name in staging: another program may
/// know another member's by that.
#[test]
fn a_member_staged_apart_from_its_name_is_read_there_and_never_at_its_name() {
    let tmp = tempfile::tempdir().unwrap();
    let staging = tmp.path().join("staging");
    let (archive, ctx_path) = mounted_zip(tmp.path(), &staging);
    let text = std::fs::read_to_string(&ctx_path).unwrap();
    let mut ctx: Value = serde_json::from_str(&text).unwrap();
    let place = ".spyc/case-1/README.md";
    ctx["archive_mounts"][0]["apart"] = json!([["README.md", place]]);
    std::fs::write(&ctx_path, ctx.to_string()).unwrap();
    std::fs::create_dir_all(staging.join(".spyc/case-1")).unwrap();
    std::fs::write(staging.join("README.md"), b"another's\n").unwrap();
    let read = || {
        let path = archive.join("README.md").display().to_string();
        let resp = call_get_file_content(&ctx_path, &path);
        let text = resp["result"]["content"][0]["text"].as_str();
        text.map(ToString::to_string)
    };
    let stored = "# from inside the archive\n";
    assert_eq!(read().as_deref(), Some(stored), "not extracted");
    std::fs::write(staging.join(place), b"its own, edited\n").unwrap();
    assert_eq!(read().as_deref(), Some("its own, edited\n"));
}

#[test]
fn get_file_content_says_so_when_the_member_does_not_exist() {
    let tmp = tempfile::tempdir().unwrap();
    let staging = tmp.path().join("staging");
    let (archive, ctx_path) = mounted_zip(tmp.path(), &staging);

    let resp = call_get_file_content(&ctx_path, &archive.join("nope.txt").display().to_string());
    let err = resp["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or_default()
        .to_string()
        + resp["error"]["message"].as_str().unwrap_or_default();
    assert!(err.contains("no such member"), "{resp}");
}

/// A traversing path is not a member, so it never reaches the staging join.
///
/// `strip_prefix` is lexical: `pkg.zip/../x` strips to `../x`, which joined onto
/// the staging root would land outside the mount. The index's own normalization —
/// the one that defends against attacker-controlled names *inside* an archive —
/// rejects it here too, and the path falls through to the ordinary file rules
/// (canonicalize, then the root check), which is where it belongs.
#[test]
fn a_traversing_path_is_not_treated_as_a_member() {
    let tmp = tempfile::tempdir().unwrap();
    // Nested so `staging/../…` names somewhere a naive join could actually reach.
    let staging = tmp.path().join("staging/inner");
    let (archive, ctx_path) = mounted_zip(tmp.path(), &staging);
    std::fs::create_dir_all(&staging).unwrap();
    std::fs::write(staging.join("../leaked.txt"), b"outside the mount\n").unwrap();

    assert!(
        super::readers::read_member_content(&archive.join("../leaked.txt"), &ctx_path, tmp.path())
            .is_none(),
        "`..` must not resolve as a member"
    );
    assert!(
        super::readers::read_member_content(&archive.join("README.md"), &ctx_path, tmp.path())
            .is_some(),
        "while an ordinary member still does"
    );
}

/// Grep and the finder walk real directories. Pointed at a mount they'd walk one
/// binary file and report "no matches", which reads as an answer to the question
/// rather than the wrong question.
#[test]
fn searching_inside_a_mount_is_refused_rather_than_answered_emptily() {
    let tmp = tempfile::tempdir().unwrap();
    let staging = tmp.path().join("staging");
    let (archive, ctx_path) = mounted_zip(tmp.path(), &staging);

    // The tool's own scope is the mount: no `root` argument, and a context whose
    // search_root is where the user is standing. (An explicit `root` naming the
    // archive is rejected earlier for not being a directory, so it would prove
    // nothing about this guard.)
    let ctx: Value = serde_json::from_str(&std::fs::read_to_string(&ctx_path).unwrap()).unwrap();
    let mut ctx = ctx;
    ctx["search_root"] = Value::String(archive.display().to_string());
    ctx["project_home"] = Value::String(archive.display().to_string());
    std::fs::write(&ctx_path, ctx.to_string()).unwrap();

    for (tool, args) in [
        ("search_content", json!({"pattern": "inside"})),
        ("search_paths", json!({"query": "main"})),
    ] {
        let mut output = Vec::new();
        dispatch(
            &mut output,
            &json!({"jsonrpc":"2.0","id":1,"method":"tools/call",
                    "params":{"name":tool,"arguments":args}})
            .to_string(),
            &ctx_path,
            None,
        )
        .unwrap();
        let resp = parse_response(&output);
        let msg = resp["error"]["message"]
            .as_str()
            .or_else(|| resp["result"]["content"][0]["text"].as_str())
            .unwrap_or_default();
        // `isError` is the discriminating bit. Without it the assertion below
        // is satisfied by an empty *answer* whose message merely names the
        // archive path — which is the exact outcome this test's name exists to
        // exclude, so the test could not tell a refusal from the bug.
        assert_eq!(
            resp["result"]["isError"],
            json!(true),
            "{tool} answered instead of refusing: {resp}"
        );
        assert!(
            msg.contains("mounted archive") && msg.contains("get_file_content"),
            "{tool}'s refusal must say what to do instead: {resp}"
        );
    }
}

/// HIGH-2 at the layer that owns the ceiling.
///
/// `read_member_content` refuses a member over `MAX_READ_BYTES` by testing
/// `entry.size` — the archive's own claim. A zip understating it walks straight
/// through that check, and the crate then decompresses the real stream. This
/// pins the WIRING: the sibling test in `archive::read` covers
/// `member_bytes_within` itself, and the whole finding is that a bounded
/// function nobody calls bounds nothing.
#[test]
fn an_understated_member_size_does_not_defeat_the_mcp_read_cap() {
    use std::io::Write as _;
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("project");
    std::fs::create_dir_all(&dir).unwrap();
    let staging = tmp.path().join("staging");

    // A zip whose central directory claims 1 byte for a 300 KB member.
    let archive = dir.join("liar.zip");
    {
        let mut w = zip::ZipWriter::new(std::fs::File::create(&archive).unwrap());
        let opts = zip::write::SimpleFileOptions::default();
        w.start_file("big.txt", opts).unwrap();
        w.write_all(&vec![b'A'; 300_000]).unwrap();
        w.start_file("small.txt", opts).unwrap();
        w.write_all(b"honest\n").unwrap();
        w.finish().unwrap();
    }
    let mut raw = std::fs::read(&archive).unwrap();
    let cd = raw
        .windows(4)
        .position(|w| w == [0x50, 0x4b, 0x01, 0x02])
        .expect("central directory header");
    raw[cd + 24..cd + 28].copy_from_slice(&1u32.to_le_bytes());
    std::fs::write(&archive, &raw).unwrap();

    let ctx = context::SpycContext {
        root: dir.clone(),
        cwd: archive.clone(),
        cursor_file: None,
        picks: vec![],
        inventory: vec![],
        filter: None,
        git_branch: None,
        project_home: Some(dir.clone()),
        search_root: Some(dir.clone()),
        on_another_host: None,
        session_name: String::new(),
        pid: 0,
        version: String::new(),
        archive_mounts: vec![context::ArchiveMountRef {
            root: archive.clone(),
            staging,
            source: None,
            apart: Vec::new(),
        }],
    };
    let ctx_path = context::context_path(&dir);
    context::write_context_file(&ctx_path, &ctx).unwrap();

    let out = super::readers::read_member_content(&archive.join("big.txt"), &ctx_path, &dir)
        .expect("recognised as a member");
    let err = out.expect_err("300 KB must not come back under a 100 KB cap");
    // Since zip 9 the crate refuses the lie before the cap can.
    assert!(
        err.contains("read limit")
            || err.contains("too large")
            || err.contains("declared uncompressed size"),
        "the refusal must name the limit: {err}"
    );

    // The honest member in the same archive is unaffected — a ceiling, not a
    // new refusal.
    let ok = super::readers::read_member_content(&archive.join("small.txt"), &ctx_path, &dir)
        .expect("recognised")
        .expect("and served");
    assert!(ok.contains("honest"), "{ok:?}");
}

/// The archive branch of `get_file_content` used to answer before the root
/// check, so "spyc has this mounted" was the only bound on it — and a mount can
/// be anywhere. The member path can't be canonicalized (the mount root is a
/// file, so everything under it is ENOTDIR), but the container is an ordinary
/// file and that is what has to be inside the root.
#[test]
fn a_member_of_an_archive_outside_the_root_is_refused() {
    let tmp = tempfile::tempdir().unwrap();
    let elsewhere = tmp.path().join("elsewhere");
    let project = tmp.path().join("project");
    std::fs::create_dir_all(&elsewhere).unwrap();
    std::fs::create_dir_all(&project).unwrap();
    let staging = tmp.path().join("staging");
    let (archive, ctx_path) = mounted_zip(&elsewhere, &staging);

    let refused =
        super::readers::read_member_content(&archive.join("README.md"), &ctx_path, &project)
            .expect("the path is recognised as a member");
    let err = refused.expect_err("but reading it must be refused");
    assert!(
        err.contains("outside the project root"),
        "the refusal must name the reason: {err}"
    );

    // And the same member read against a root that does contain it still works.
    let allowed =
        super::readers::read_member_content(&archive.join("README.md"), &ctx_path, &elsewhere)
            .expect("recognised")
            .expect("and served");
    assert_ne!(allowed, "");
}

/// `spyc --status-trace` turns tracing on for every reporter while it runs, and
/// its own exit turns it off; another spyc's exit leaves it on.
#[test]
fn status_trace_lasts_as_long_as_the_spyc_that_started_it() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        assert!(!status_trace_requested());
        start_status_trace();
        assert!(status_trace_requested());
        assert_eq!(status_trace_pid(), Some(std::process::id()));

        let flag = state_dir().unwrap().join(STATUS_TRACE_FILE);
        std::fs::write(&flag, "1").unwrap();
        stop_status_trace();
        assert!(flag.exists(), "only the spyc that started tracing stops it");

        start_status_trace();
        stop_status_trace();
        assert!(!flag.exists());
        assert!(!status_trace_requested());
    });
}

/// Who `spyc --mcp` serves follows from the env spyc gives the panes it
/// launches; under codex's shared daemon that env is ignored, and the session
/// may or may not be one spyc launched.
#[test]
fn spyc_mcp_serves_by_who_launched_the_agent() {
    let launched = |sock: bool, pane: bool| PaneEnv {
        jar: None,
        sock: sock.then(|| PathBuf::from("/x/mcp-1.sock")),
        pane_id: pane.then(|| "tab-1".to_string()),
        context: None,
    };
    assert_eq!(route(&launched(true, true), false), Route::Launched);
    assert_eq!(route(&launched(true, false), false), Route::Launched);
    assert_eq!(route(&launched(false, true), false), Route::Launched);
    assert_eq!(route(&PaneEnv::default(), true), Route::SharedDaemon);
    assert_eq!(route(&PaneEnv::default(), false), Route::Outside);
}

/// The server an outside agent gets answers a well-formed `initialize` with no
/// instructions, lists no tools, and refuses anything else.
#[test]
fn the_inert_server_offers_nothing() {
    let reply = |msg: &str| super::server::inert_reply(msg);
    let init = reply(r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#).unwrap();
    assert_eq!(init["id"], 1);
    assert!(init["result"]["capabilities"]["tools"].is_object());
    assert!(init["result"].get("instructions").is_none(), "{init}");
    let list = reply(r#"{"jsonrpc":"2.0","id":"a","method":"tools/list"}"#).unwrap();
    assert_eq!(list["result"]["tools"], json!([]));
    assert_eq!(
        reply(r#"{"jsonrpc":"2.0","id":2,"method":"ping"}"#).unwrap()["result"],
        json!({})
    );
    let call = reply(r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{}}"#).unwrap();
    assert_eq!(call["error"]["code"], -32601);
    assert!(reply(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#).is_none());
    assert!(reply("not json").is_none());
}

/// #74: the socket serves only its own user's processes. A peer of another
/// user, here this process's own socket told to expect someone else, gets
/// nothing: the connection closes before a byte of it is read.
#[test]
fn a_connection_from_another_user_is_refused_unread() {
    let tmp = tempfile::tempdir().unwrap();
    let ctx_path = context::context_path(tmp.path());
    let me = rustix::process::geteuid().as_raw();
    for (expected, answered) in [(me, true), (me.wrapping_add(1), false)] {
        let (client, server) = UnixStream::pair().unwrap();
        // Before the server runs: macOS refuses a timeout on a socket whose
        // peer has closed, which the refused case does at once.
        client
            .set_read_timeout(Some(std::time::Duration::from_secs(10)))
            .unwrap();
        let (cmd_tx, _cmd_rx) = std::sync::mpsc::channel();
        let path = ctx_path.clone();
        let served = std::thread::spawn(move || {
            handle_connection_of(expected, server, &path, &cmd_tx).unwrap_or(());
        });
        let mut reader = io::BufReader::new(client.try_clone().unwrap());
        let mut writer = client;
        let body = json!({"jsonrpc":"2.0","id":1,"method":"tools/list","params":{}}).to_string();
        // A refused peer may find the connection gone before it writes.
        let _ = send_message(&mut writer, &body);
        let reply = read_lsp_message(&mut reader);
        assert_eq!(
            reply.as_ref().is_ok_and(|r| r.contains("get_spyc_context")),
            answered,
            "expecting user {expected}: {reply:?}"
        );
        drop(writer);
        drop(reader);
        served.join().unwrap();
    }
}
