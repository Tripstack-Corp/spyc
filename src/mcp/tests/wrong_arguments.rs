//! An argument of the wrong type is refused by name: read as absent, the call
//! would do what it does by default, as if the agent had asked for that.

use serde_json::{Value, json};

use super::super::protocol::dispatch;
use super::parse_response;

/// The error `tool` answers `args` with, over no spyc.
fn refused(tool: &str, args: &Value) -> String {
    let tmp = tempfile::tempdir().unwrap();
    let mut output = Vec::new();
    dispatch(
        &mut output,
        &json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
                "params": {"name": tool, "arguments": args}})
        .to_string(),
        &tmp.path().join("context.json"),
        None,
    )
    .unwrap();
    let resp = parse_response(&output);
    assert_eq!(resp["result"]["isError"], json!(true), "{tool} {args}");
    resp["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or_else(|| panic!("a text reply: {resp}"))
        .to_string()
}

#[test]
fn an_argument_of_the_wrong_type_is_refused_by_name() {
    for (tool, args, name, wants) in [
        (
            "create_worktree",
            json!({"branch": "x", "base": 5}),
            "base",
            "a string",
        ),
        (
            "create_worktree",
            json!({"branch": "x", "open": "true"}),
            "open",
            "true or false",
        ),
        ("git_status", json!({"root": ["/tmp"]}), "root", "a string"),
        ("git_log", json!({"limit": "5"}), "limit", "a whole number"),
        ("git_log", json!({"limit": -1}), "limit", "a whole number"),
        ("git_log", json!({"limit": 2.0}), "limit", "a whole number"),
        (
            "git_diff",
            json!({"paths": "src"}),
            "paths",
            "a list of strings",
        ),
        (
            "git_diff",
            json!({"paths": ["src", 5]}),
            "paths",
            "a list of strings",
        ),
        ("git_diff", json!({"cached": 1}), "cached", "true or false"),
        ("set_filter", json!({"pattern": 5}), "pattern", "a string"),
        (
            "get_pane_info",
            json!({"all": "yes"}),
            "all",
            "true or false",
        ),
        (
            "wait_for_scope_clear",
            json!({"paths": ["a"], "timeout_ms": "9"}),
            "timeout_ms",
            "a whole number",
        ),
    ] {
        let said = refused(tool, &args);
        assert_eq!(said, format!("{tool}: `{name}` must be {wants}"), "{args}");
    }
}

/// `null` is an argument left out, as `set_filter`'s to clear the filter is.
#[test]
fn a_null_argument_is_one_left_out() {
    let said = refused("set_filter", &json!({"pattern": null}));
    assert!(!said.contains("must be"), "{said}");
}
