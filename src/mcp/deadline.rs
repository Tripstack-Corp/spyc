//! How long each MCP call may take, on both sides of the socket. The server
//! answers a `tools/call` within [`reply_budget`], with its result or with its
//! own timed-out error; the stdio proxy waits [`proxy_wait`] for that answer,
//! which is always longer, so the server's answer reaches the agent first.
//! The server publishes its budgets in its `initialize` result
//! ([`published_budgets`]), and a proxy waits on those of the spyc it is
//! connected to, which may be a later build than the proxy's own.

use std::time::Duration;

use serde_json::{Map, Value};

use super::PROXY_IO_TIMEOUT;

/// Per-call ceiling for the read tools that walk the filesystem / git (search,
/// git status / log / diff, worktree listing). Kept a few seconds below
/// `PROXY_IO_TIMEOUT` so a slow call fails *server-side* with a clean JSON-RPC
/// error first. Derived from `PROXY_IO_TIMEOUT` so the two can't drift apart.
pub(super) const READ_TOOL_TIMEOUT: Duration = {
    let proxy_secs = PROXY_IO_TIMEOUT.as_secs();
    Duration::from_secs(if proxy_secs > 5 {
        proxy_secs - 5
    } else {
        proxy_secs
    })
};

/// How long the server waits for the main loop's answer to a command.
const LOOP_REPLY_TIMEOUT: Duration = Duration::from_secs(5);

/// Worktree mutations can run a status walk + tar.zst archive off the main
/// loop (§5 of docs/archive/WORKTREE_MCP_PLAN.md); a large tree easily outlasts
/// the interactive 5 s window.
const WORKTREE_REPLY_TIMEOUT: Duration = Duration::from_secs(60);

/// `wait_for_scope_clear`'s bounds: the default wait when the caller gives no
/// `timeout_ms`, and a hard ceiling so a wedged waiter can't pin its thread
/// forever.
const DEFAULT_SCOPE_WAIT_MS: u64 = 300_000;
const MAX_SCOPE_WAIT_MS: u64 = 600_000;

/// How much longer the proxy waits than the server's budget for the call.
const PROXY_MARGIN: Duration = Duration::from_secs(5);

/// Where a server's `initialize` result carries its reply budgets, under its
/// `_meta`: an object from a tool's name, or [`DEFAULT_BUDGET`], to
/// milliseconds.
pub(super) const REPLY_BUDGETS_META: &str = "io.github.tripstack-corp.spyc/replyBudgetsMs";

/// The published budgets' entry for a tool the proxy doesn't know, and for
/// any request but a `tools/call`.
const DEFAULT_BUDGET: &str = "default";

/// The tools whose budget depends on their arguments. The published budgets
/// leave them out, so a proxy that knows one reckons it from the call.
const ARGUMENT_BUDGETS: [&str; 1] = ["wait_for_scope_clear"];

/// The most a published entry counts for. A deadline is `Instant::now()`
/// plus the wait, which panics on overflow, so a huge entry can't overflow it.
const LONGEST_ENTRY: Duration = Duration::from_hours(24);

/// A server's reply budgets, as a proxy read them from its `initialize` reply.
pub(super) type Budgets = Map<String, Value>;

/// The scope wait `args` asks for, in ms, clamped to the ceiling; one written
/// as a float (`1000.0`) to the default, as a proxy of an earlier spyc reads
/// none there and waits that long.
pub(super) fn scope_wait_ms(args: &Value) -> u64 {
    let asked = &args["timeout_ms"];
    let ceiling = if asked.is_f64() {
        DEFAULT_SCOPE_WAIT_MS
    } else {
        MAX_SCOPE_WAIT_MS
    };
    super::arguments::whole_number(asked)
        .unwrap_or(DEFAULT_SCOPE_WAIT_MS)
        .min(ceiling)
}

/// How long the server may take to answer `tools/call` `name` with `args`.
pub(super) fn reply_budget(name: &str, args: &Value) -> Duration {
    match name {
        "create_worktree" | "remove_worktree" | "clean_worktree" => WORKTREE_REPLY_TIMEOUT,
        // The loop parks this and replies (cleared/timed_out) by `timeout_ms`;
        // wait a hair longer so that reply always arrives.
        "wait_for_scope_clear" => {
            Duration::from_millis(scope_wait_ms(args)) + Duration::from_secs(2)
        }
        "search_paths" | "search_content" | "list_worktrees" | "git_status" | "git_log"
        | "git_diff" | "get_file_content" => READ_TOOL_TIMEOUT,
        _ => LOOP_REPLY_TIMEOUT,
    }
}

/// The tools this build offers.
fn tool_names() -> Vec<String> {
    let tools = super::tool_schemas::tools();
    tools["tools"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|t| t["name"].as_str().map(str::to_owned))
        .collect()
}

/// The reply budgets this spyc publishes in its `initialize` result, in
/// milliseconds: [`DEFAULT_BUDGET`], and each tool's but those in
/// [`ARGUMENT_BUDGETS`].
pub(super) fn published_budgets() -> Value {
    let ms = |d: Duration| Value::from(u64::try_from(d.as_millis()).unwrap_or(u64::MAX));
    let mut table = Budgets::new();
    table.insert(DEFAULT_BUDGET.into(), ms(LOOP_REPLY_TIMEOUT));
    for name in tool_names() {
        if !ARGUMENT_BUDGETS.contains(&name.as_str()) {
            let budget = reply_budget(&name, &Value::Null);
            table.insert(name, ms(budget));
        }
    }
    Value::Object(table)
}

/// The budgets a server published in `reply`, its answer to `initialize`;
/// `None` when it published none.
pub(super) fn budgets_in(reply: &str) -> Option<Budgets> {
    let reply: Value = serde_json::from_str(reply).ok()?;
    reply["result"]["_meta"][REPLY_BUDGETS_META]
        .as_object()
        .cloned()
}

/// What a published entry gives: a whole number of milliseconds above zero,
/// counted at most [`LONGEST_ENTRY`]. Anything else is an entry the proxy
/// can't use.
fn usable(entry: &Value) -> Option<Duration> {
    entry
        .as_u64()
        .filter(|&ms| ms > 0)
        .map(|ms| Duration::from_millis(ms).min(LONGEST_ENTRY))
}

/// The server's budget for `tools/call` `name` with `args`, as the proxy
/// reckons it: the `published` entry for the tool; for a tool the proxy
/// doesn't know and `published` doesn't name, its default; and its own
/// table's when there is no such entry or it can't use the entry.
fn budget_for(name: &str, args: &Value, published: Option<&Budgets>) -> Duration {
    let entry = published.and_then(|table| match table.get(name) {
        Some(entry) => usable(entry),
        None if !tool_names().iter().any(|known| known == name) => {
            table.get(DEFAULT_BUDGET).and_then(usable)
        }
        None => None,
    });
    entry.unwrap_or_else(|| reply_budget(name, args))
}

/// How long the stdio proxy waits for the answer to `request`: past the
/// server's budget for it, from what the server `published` and else the
/// proxy's own table, and never less than `floor`. A request but a
/// `tools/call` has the published default as its budget, and else `floor`.
pub(super) fn proxy_wait(
    request: &Value,
    floor: Duration,
    published: Option<&Budgets>,
) -> Duration {
    // SPYC-TRAP(proxy-outwaits-server-replies): a call the proxy gives up on
    // reads to the agent as an unknown outcome, and a reply that comes later
    // is dropped, so it must outwait every reply budget, a later spyc's too.
    // What a 3.0.0 proxy relies on from a later spyc:
    // docs/architecture/mcp.md → "What a running proxy relies on from a later spyc".
    let budget = if request["method"] == "tools/call" {
        let params = &request["params"];
        Some(budget_for(
            params["name"].as_str().unwrap_or_default(),
            &params["arguments"],
            published,
        ))
    } else {
        published
            .and_then(|table| table.get(DEFAULT_BUDGET))
            .and_then(usable)
    };
    budget.map_or(floor, |budget| floor.max(budget + PROXY_MARGIN))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn call(name: &str, arguments: Value) -> Value {
        json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
               "params": {"name": name, "arguments": arguments}})
    }

    /// Every tool spyc offers, with the longest wait it can ask for: the
    /// proxy outwaits the server's budget for it, by its own table and by the
    /// budgets the server publishes.
    #[test]
    fn the_proxy_outwaits_every_tools_reply_budget() {
        let tools = crate::mcp::tool_schemas::tools();
        let names: Vec<&str> = tools["tools"]
            .as_array()
            .expect("the tool list")
            .iter()
            .filter_map(|t| t["name"].as_str())
            .collect();
        assert!(names.contains(&"wait_for_scope_clear"), "{names:?}");
        let longest = json!({"timeout_ms": u64::MAX, "paths": ["src/**"]});
        let published = published_budgets();
        let published = published.as_object();
        assert!(published.is_some_and(|p| !p.is_empty()), "{published:?}");
        for name in names {
            let budget = reply_budget(name, &longest);
            for budgets in [None, published] {
                let wait = proxy_wait(&call(name, longest.clone()), PROXY_IO_TIMEOUT, budgets);
                assert!(
                    wait > budget,
                    "{name}: the proxy waits {wait:?}, the server {budget:?}"
                );
            }
        }
    }

    #[test]
    fn a_scope_wait_is_clamped_and_waited_out() {
        assert_eq!(scope_wait_ms(&json!({})), DEFAULT_SCOPE_WAIT_MS);
        assert_eq!(scope_wait_ms(&json!({"timeout_ms": 1_000})), 1_000);
        assert_eq!(scope_wait_ms(&json!({"timeout_ms": 1_000.0})), 1_000);
        // A proxy that reads no float waits out the default.
        assert_eq!(
            scope_wait_ms(&json!({"timeout_ms": 500_000.0})),
            DEFAULT_SCOPE_WAIT_MS
        );
        assert_eq!(
            scope_wait_ms(&json!({"timeout_ms": u64::MAX})),
            MAX_SCOPE_WAIT_MS
        );
        let wait = proxy_wait(
            &call("wait_for_scope_clear", json!({"timeout_ms": 1_000})),
            Duration::ZERO,
            None,
        );
        assert_eq!(wait, Duration::from_secs(1 + 2) + PROXY_MARGIN);
    }

    /// With no published budgets, anything but a tool call, and a fast tool,
    /// waits the floor: a server that never answers still ends the connection
    /// in good time.
    #[test]
    fn other_requests_wait_the_floor() {
        let ping = json!({"jsonrpc": "2.0", "id": 1, "method": "ping"});
        assert_eq!(proxy_wait(&ping, PROXY_IO_TIMEOUT, None), PROXY_IO_TIMEOUT);
        assert_eq!(
            proxy_wait(&Value::Null, PROXY_IO_TIMEOUT, None),
            PROXY_IO_TIMEOUT
        );
        let fast = call("report_status", json!({"status": "working"}));
        assert_eq!(proxy_wait(&fast, PROXY_IO_TIMEOUT, None), PROXY_IO_TIMEOUT);
    }

    fn table(entries: Value) -> Budgets {
        entries.as_object().expect("a table").clone()
    }

    /// #1440: a later spyc's entry stands in for the proxy's own budget, and
    /// its default covers only a tool the proxy doesn't know and any request
    /// but a tool call.
    #[test]
    fn a_published_entry_replaces_the_proxys_own_and_the_default_covers_unknown_tools() {
        let published = table(json!({"remove_worktree": 120_000, "default": 40_000}));
        let wait =
            |name: &str| proxy_wait(&call(name, json!({})), Duration::ZERO, Some(&published));
        assert_eq!(
            wait("remove_worktree"),
            Duration::from_secs(120) + PROXY_MARGIN
        );
        assert_eq!(wait("a_later_tool"), Duration::from_secs(40) + PROXY_MARGIN);
        assert_eq!(
            wait("report_status"),
            LOOP_REPLY_TIMEOUT + PROXY_MARGIN,
            "the default covered a tool the proxy knows"
        );
        let scope = call("wait_for_scope_clear", json!({"timeout_ms": 1_000}));
        assert_eq!(
            proxy_wait(&scope, Duration::ZERO, Some(&published)),
            Duration::from_secs(1 + 2) + PROXY_MARGIN
        );
        let ping = json!({"jsonrpc": "2.0", "id": 1, "method": "ping"});
        assert_eq!(
            proxy_wait(&ping, Duration::ZERO, Some(&published)),
            Duration::from_secs(40) + PROXY_MARGIN,
            "a request but a tool call waited past the default"
        );
    }

    /// #1440: an entry the proxy can't use (not a number, zero, negative, a
    /// fraction) falls back to its own table for that tool, and so does a
    /// default it can't use.
    #[test]
    fn an_entry_the_proxy_cant_use_falls_back_to_its_own_table() {
        let published = table(json!({
            "remove_worktree": 0,
            "git_log": -5,
            "search_paths": "slow",
            "list_worktrees": 1.5,
            "default": null,
        }));
        let wait =
            |name: &str| proxy_wait(&call(name, json!({})), Duration::ZERO, Some(&published));
        assert_eq!(
            wait("remove_worktree"),
            WORKTREE_REPLY_TIMEOUT + PROXY_MARGIN
        );
        for name in ["git_log", "search_paths", "list_worktrees"] {
            assert_eq!(wait(name), READ_TOOL_TIMEOUT + PROXY_MARGIN, "{name}");
        }
        assert_eq!(wait("a_later_tool"), LOOP_REPLY_TIMEOUT + PROXY_MARGIN);
        let ping = json!({"jsonrpc": "2.0", "id": 1, "method": "ping"});
        assert_eq!(
            proxy_wait(&ping, PROXY_IO_TIMEOUT, Some(&published)),
            PROXY_IO_TIMEOUT
        );
        let huge = table(json!({"a_later_tool": u64::MAX}));
        assert_eq!(
            proxy_wait(
                &call("a_later_tool", json!({})),
                Duration::ZERO,
                Some(&huge)
            ),
            LONGEST_ENTRY + PROXY_MARGIN
        );
    }

    /// The read-tool deadline must sit strictly below the proxy's socket
    /// timeout, or a slow call races the proxy and the connection dies anyway.
    #[test]
    fn read_tool_timeout_stays_below_proxy_timeout() {
        assert!(READ_TOOL_TIMEOUT < PROXY_IO_TIMEOUT);
    }

    /// `get_pane_info`'s wait for its jars ends, with a "not known yet", well
    /// before the socket stops waiting for the loop's answer, so the agent
    /// gets the tab's facts rather than a timeout.
    #[test]
    fn a_pane_info_answer_arrives_before_the_socket_gives_up() {
        let budget = reply_budget("get_pane_info", &json!({}));
        assert!(
            crate::mcp_cmd::PANE_INFO_WAIT + Duration::from_secs(1) < budget,
            "wait {:?}, budget {budget:?}",
            crate::mcp_cmd::PANE_INFO_WAIT
        );
    }
}
