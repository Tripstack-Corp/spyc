//! An argument of the wrong type is refused by name: read as absent, the call
//! would do what it does by default, as if the agent had asked for that.

use serde_json::{Value, json};

use super::super::protocol::dispatch;
use super::parse_response;

/// What `tool` answers `args` with over no spyc, and whether it is an error.
fn said(tool: &str, args: &Value, ctx_path: &std::path::Path) -> (String, bool) {
    let mut output = Vec::new();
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
    (text.to_string(), resp["result"]["isError"] == json!(true))
}

/// The error `tool` answers `args` with.
fn refused(tool: &str, args: &Value) -> String {
    let tmp = tempfile::tempdir().unwrap();
    let (said, error) = said(tool, args, &tmp.path().join("context.json"));
    assert!(error, "{tool} {args}: {said}");
    said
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
            "true or false. Write `open: true` or `open: false`, with no quotes",
        ),
        ("git_status", json!({"root": ["/tmp"]}), "root", "a string"),
        (
            "git_log",
            json!({"limit": "5"}),
            "limit",
            "a whole number, 0 or more",
        ),
        (
            "git_log",
            json!({"limit": 1.5}),
            "limit",
            "a whole number, 0 or more",
        ),
        (
            "git_log",
            json!({"limit": -1}),
            "limit",
            "a whole number, 0 or more",
        ),
        (
            "pick_files",
            json!({"patterns": "src"}),
            "patterns",
            "a list of strings",
        ),
        (
            "pick_files",
            json!({"patterns": ["src", 5]}),
            "patterns",
            "a list of strings",
        ),
        (
            "git_diff",
            json!({"cached": 1}),
            "cached",
            "true or false. Write `cached: true` or `cached: false`, with no quotes",
        ),
        ("set_filter", json!({"pattern": 5}), "pattern", "a string"),
        (
            "get_pane_info",
            json!({"all": "yes"}),
            "all",
            "true or false. Write `all: true` or `all: false`, with no quotes",
        ),
        (
            "wait_for_scope_clear",
            json!({"paths": ["a"], "timeout_ms": "9"}),
            "timeout_ms",
            "a whole number, 0 or more",
        ),
    ] {
        let said = refused(tool, &args);
        assert_eq!(said, format!("{tool}: `{name}` must be {wants}"), "{args}");
    }
    assert_eq!(
        refused("git_diff", &json!({"paths": ["src", 5]})),
        "git_diff: `paths` is a list of paths. Write it as `[\"src\", \"a.txt\"]`"
    );
}

/// `null` is an argument left out, as `set_filter`'s to clear the filter is.
#[test]
fn a_null_argument_is_one_left_out() {
    let said = refused("set_filter", &json!({"pattern": null}));
    assert!(!said.contains("must be"), "{said}");
}

/// To JSON Schema `1.0` is an integer, so a client that checks a call by the
/// schema lets it by: it is read as the number it is.
#[test]
fn a_whole_number_written_as_a_float_is_read_as_one() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let root = std::fs::canonicalize(tmp.path()).unwrap();
        let repo = crate::git::test_support::branch_repo(&root);
        let ctx_path = super::git_roots::context_at(&repo);
        for (limit, commits) in [(json!(1), 1), (json!(1.0), 1), (json!(2e0), 2)] {
            let said = said("git_log", &json!({"limit": limit}), &ctx_path).0;
            let log: Value = serde_json::from_str(&said).unwrap_or_default();
            assert_eq!(
                log.as_array().map(Vec::len),
                Some(commits),
                "{limit}: {said}"
            );
        }
    });
}

/// `arguments` that isn't an object holds nothing by name: read as none given,
/// the call would answer with its defaults.
#[test]
fn arguments_that_are_no_object_are_refused() {
    for args in [json!("{\"limit\":5}"), json!([5]), json!([]), json!(5)] {
        assert_eq!(
            refused("git_log", &args),
            "git_log: `arguments` must be an object of arguments by name",
            "{args}"
        );
    }
}
