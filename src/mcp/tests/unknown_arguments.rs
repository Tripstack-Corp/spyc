//! An argument a tool doesn't take is refused with the names it does: left
//! out in silence, it lets an agent believe the answer kept to it.

use serde_json::{Value, json};

use super::git_below_top::call;

/// The names an answer gives in code spans, in order.
fn named(text: &str) -> Vec<&str> {
    text.split('`').skip(1).step_by(2).collect()
}

/// Each tool, with an argument that isn't its own, names it and then every
/// argument it does take.
#[test]
fn a_name_the_tool_doesnt_take_is_refused_with_those_it_does() {
    let tmp = tempfile::tempdir().unwrap();
    let ctx = tmp.path().join("ctx.json");
    let catalogue = crate::mcp::tool_schemas::tools();
    let tools = catalogue["tools"].as_array().unwrap();
    assert!(tools.len() > 20, "premise");
    let mut faults = Vec::new();
    for tool in tools {
        let name = tool["name"].as_str().unwrap();
        // With no tab of its own a caller of it is a status hook.
        if name == "report_status" {
            continue;
        }
        let none = serde_json::Map::new();
        let takes = tool["inputSchema"]["properties"]
            .as_object()
            .unwrap_or(&none);
        let said = call(&ctx, name, &json!({"no_such_name": "x"}));
        let Err(why) = &said else {
            faults.push(format!("{name}: {said:?}"));
            continue;
        };
        let given = named(why);
        if !given.contains(&"no_such_name") || takes.keys().any(|k| !given.contains(&k.as_str())) {
            faults.push(format!("{name}: {why}"));
        }
    }
    assert!(faults.is_empty(), "{}", faults.join("\n"));
}

/// The name most like the one given comes first of those the tool takes.
#[test]
fn the_closest_name_comes_first() {
    let tmp = tempfile::tempdir().unwrap();
    let ctx = tmp.path().join("ctx.json");
    for (tool, given, closest) in [
        ("git_diff", "path", "paths"),
        ("git_diff", "staged", "unstaged"),
        ("git_log", "Limit", "limit"),
        ("search_content", "patern", "pattern"),
        ("get_file_content", "file_path", "path"),
        ("create_worktree", "branch_name", "branch"),
    ] {
        let said = call(&ctx, tool, &json!({given: "x"})).expect_err(given);
        let after: Vec<&str> = named(&said)
            .into_iter()
            .skip_while(|name| *name != given)
            .collect();
        assert_eq!(after.get(1), Some(&closest), "{tool} {given}: {said}");
    }
}

/// What a client adds of its own isn't the agent's mistake: a name that
/// starts with `_`, and the label Antigravity has its model write.
#[test]
fn what_a_client_adds_is_let_by() {
    let tmp = tempfile::tempdir().unwrap();
    let ctx = tmp.path().join("ctx.json");
    for added in ["_meta", "_anything", "toolSummary", "toolAction"] {
        let said: Result<String, String> = call(&ctx, "get_spyc_context", &json!({added: "x"}));
        assert!(said.is_ok(), "{added}: {said:?}");
    }
    let said = call(&ctx, "get_spyc_context", &Value::Null);
    assert!(said.is_ok(), "no arguments: {said:?}");
}

/// A true-or-false argument given as anything else is refused by name: read as
/// left out, it gives another answer than the one asked for. `null` is left out.
///
/// A call that is let by runs its tool, so each has the test's own repository
/// as its project and its `root`: never the checkout the tests are built from.
#[test]
fn a_yes_or_no_argument_of_another_kind_is_refused() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let root = std::fs::canonicalize(tmp.path()).unwrap();
        let repo = crate::git::test_support::branch_repo(&root);
        let ctx = super::git_roots::context_at(&repo);
        let catalogue = crate::mcp::tool_schemas::tools();
        let mut found = 0;
        let mut faults = Vec::new();
        for tool in catalogue["tools"].as_array().unwrap() {
            let name = tool["name"].as_str().unwrap();
            let Some(properties) = tool["inputSchema"]["properties"].as_object() else {
                continue;
            };
            let with = |argument: &str, given: &Value| {
                let mut args = json!({argument: given});
                if properties.contains_key("root") {
                    args["root"] = json!(repo);
                }
                call(&ctx, name, &args)
            };
            for (argument, _) in properties.iter().filter(|(_, p)| p["type"] == "boolean") {
                found += 1;
                for wrong in [json!("true"), json!("false"), json!(1), json!([true])] {
                    let said = with(argument, &wrong);
                    let write = format!("`{argument}: true`");
                    if !said.as_ref().is_err_and(|why| why.contains(&write)) {
                        faults.push(format!("{name} {argument} {wrong}: {said:?}"));
                    }
                }
                for right in [json!(true), json!(false), Value::Null] {
                    let said = with(argument, &right);
                    if said.is_err_and(|why| why.contains(&format!("`{argument}: true`"))) {
                        faults.push(format!("{name} {argument} {right} is refused"));
                    }
                }
            }
        }
        assert!(found >= 4, "found only {found}: the reader is broken");
        assert!(faults.is_empty(), "{}", faults.join("\n"));
    });
}
