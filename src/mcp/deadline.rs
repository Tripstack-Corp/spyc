//! How long each MCP call may take, on both sides of the socket. The server
//! answers a `tools/call` within [`reply_budget`], with its result or with its
//! own timed-out error; the stdio proxy waits [`proxy_wait`] for that answer,
//! which is always longer, so the server's answer reaches the agent first.
//!
//! The server also states its budgets, as [`Budgets`], in `initialize`'s
//! result under [`BUDGETS_META`]. A proxy outlives the spyc it started with
//! (an agent in a jar runs on through `:upgrade` and `^d`), so it waits by the
//! word of the server it reaches now, not only by its own build's table.

use std::collections::BTreeMap;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;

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

/// P2 `wait_for_scope_clear` bounds: the default wait when the caller gives no
/// `timeout_ms`, and a hard ceiling so a wedged waiter can't pin a socket thread
/// forever.
const DEFAULT_SCOPE_WAIT_MS: u64 = 300_000;
const MAX_SCOPE_WAIT_MS: u64 = 600_000;

/// How much longer the proxy waits than the server's budget for the call.
const PROXY_MARGIN: Duration = Duration::from_secs(5);

/// The `initialize` result's `_meta` key the server states its [`Budgets`]
/// under.
pub(super) const BUDGETS_META: &str = "spyc/replyBudgets";

/// A server's reply budgets, as it states them in `initialize`'s result. A
/// proxy of every later build reads this shape, so its fields only grow.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Budgets {
    /// The budget of a tool named nowhere else.
    pub default_ms: u64,
    /// Tools with a budget of their own.
    #[serde(default)]
    pub tools: BTreeMap<String, u64>,
    /// Tools whose budget is a wait their caller asks for.
    #[serde(default)]
    pub waits: BTreeMap<String, AskedWait>,
}

/// A budget set by one of the call's arguments: the wait it asks for, in ms
/// (`default_ms` when it asks none), at most `max_ms`, plus `extra_ms`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct AskedWait {
    pub argument: String,
    pub default_ms: u64,
    pub max_ms: u64,
    pub extra_ms: u64,
}

fn ms(d: Duration) -> u64 {
    u64::try_from(d.as_millis()).unwrap_or(u64::MAX)
}

impl Budgets {
    /// This build's budgets: what its server answers within.
    pub(super) fn this_build() -> Self {
        let tools = [
            ("create_worktree", WORKTREE_REPLY_TIMEOUT),
            ("remove_worktree", WORKTREE_REPLY_TIMEOUT),
            ("clean_worktree", WORKTREE_REPLY_TIMEOUT),
            ("search_paths", READ_TOOL_TIMEOUT),
            ("search_content", READ_TOOL_TIMEOUT),
            ("list_worktrees", READ_TOOL_TIMEOUT),
            ("git_status", READ_TOOL_TIMEOUT),
            ("git_log", READ_TOOL_TIMEOUT),
            ("git_diff", READ_TOOL_TIMEOUT),
        ]
        .into_iter()
        .map(|(name, budget)| (name.to_owned(), ms(budget)))
        .collect();
        // The loop parks a scope wait and replies (cleared/timed_out) by
        // `timeout_ms`; wait a hair longer so that reply always arrives.
        let scope_wait = AskedWait {
            argument: "timeout_ms".into(),
            default_ms: DEFAULT_SCOPE_WAIT_MS,
            max_ms: MAX_SCOPE_WAIT_MS,
            extra_ms: 2_000,
        };
        Self {
            default_ms: ms(LOOP_REPLY_TIMEOUT),
            tools,
            waits: BTreeMap::from([("wait_for_scope_clear".to_owned(), scope_wait)]),
        }
    }

    /// The budgets a server stated in `reply`, its answer to `initialize`.
    pub(super) fn stated_in(reply: &Value) -> Option<Self> {
        serde_json::from_value(reply["result"]["_meta"][BUDGETS_META].clone()).ok()
    }

    /// How long `tools/call` `name` with `args` may take.
    pub(super) fn budget(&self, name: &str, args: &Value) -> Duration {
        let ms = if let Some(wait) = self.waits.get(name) {
            args[wait.argument.as_str()]
                .as_u64()
                .unwrap_or(wait.default_ms)
                .min(wait.max_ms)
                .saturating_add(wait.extra_ms)
        } else {
            self.tools.get(name).copied().unwrap_or(self.default_ms)
        };
        Duration::from_millis(ms)
    }
}

/// The scope wait `args` asks for, in ms, clamped to the ceiling.
pub(super) fn scope_wait_ms(args: &Value) -> u64 {
    args["timeout_ms"]
        .as_u64()
        .unwrap_or(DEFAULT_SCOPE_WAIT_MS)
        .min(MAX_SCOPE_WAIT_MS)
}

/// How long the server may take to answer `tools/call` `name` with `args`.
pub(super) fn reply_budget(name: &str, args: &Value) -> Duration {
    Budgets::this_build().budget(name, args)
}

/// How long the stdio proxy waits for the answer to `request`, by this
/// build's table: past the server's budget for it, and never less than
/// `floor`.
pub(super) fn proxy_wait(request: &Value, floor: Duration) -> Duration {
    proxy_wait_by(request, floor, None)
}

/// [`proxy_wait`], also past the budget the server it reaches `stated`.
pub(super) fn proxy_wait_by(
    request: &Value,
    floor: Duration,
    stated: Option<&Budgets>,
) -> Duration {
    // SPYC-TRAP(proxy-outwaits-server-replies): the proxy ends the agent's
    // connection when it gives up, so it must outwait every reply budget,
    // a later server's included: a later server states its budgets in
    // `initialize`'s result, in `Budgets`' shape (ARCHITECTURE.md).
    if request["method"] != "tools/call" {
        return floor;
    }
    let params = &request["params"];
    let name = params["name"].as_str().unwrap_or_default();
    let args = &params["arguments"];
    let budget = stated.map_or(Duration::ZERO, |s| s.budget(name, args));
    floor.max(reply_budget(name, args).max(budget) + PROXY_MARGIN)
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
    /// proxy outwaits the server's budget for it.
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
        for name in names {
            let budget = reply_budget(name, &longest);
            let wait = proxy_wait(&call(name, longest.clone()), PROXY_IO_TIMEOUT);
            assert!(
                wait > budget,
                "{name}: the proxy waits {wait:?}, the server {budget:?}"
            );
        }
    }

    /// A proxy waits by the budget a later server states, where that is
    /// longer than its own, and reads a statement that grew fields since.
    #[test]
    fn a_stated_budget_longer_than_this_builds_is_waited_out() {
        let reply = json!({"jsonrpc": "2.0", "id": 0, "result": {"_meta": {BUDGETS_META: {
            "defaultMs": 90_000,
            "tools": {"later_tool": 120_000},
            "waits": {"later_wait": {"argument": "for_ms", "defaultMs": 1_000,
                                     "maxMs": 400_000, "extraMs": 3_000, "since": true}},
            "grown": "a later field",
        }}}});
        let stated = Budgets::stated_in(&reply).expect("a statement");
        let wait = |request: &Value| proxy_wait_by(request, PROXY_IO_TIMEOUT, Some(&stated));
        assert_eq!(
            wait(&call("later_tool", json!({}))),
            Duration::from_secs(120) + PROXY_MARGIN
        );
        assert_eq!(
            wait(&call("report_status", json!({}))),
            Duration::from_secs(90) + PROXY_MARGIN
        );
        assert_eq!(
            wait(&call("later_wait", json!({"for_ms": 300_000}))),
            Duration::from_secs(303) + PROXY_MARGIN
        );
        // A statement shorter than this build's own table doesn't shorten it.
        let short = Budgets {
            default_ms: 1,
            tools: BTreeMap::new(),
            waits: BTreeMap::new(),
        };
        assert_eq!(
            proxy_wait_by(
                &call("create_worktree", json!({})),
                Duration::ZERO,
                Some(&short)
            ),
            WORKTREE_REPLY_TIMEOUT + PROXY_MARGIN
        );
        assert_eq!(Budgets::stated_in(&json!({"result": {}})), None);
    }

    #[test]
    fn a_scope_wait_is_clamped_and_waited_out() {
        assert_eq!(scope_wait_ms(&json!({})), DEFAULT_SCOPE_WAIT_MS);
        assert_eq!(scope_wait_ms(&json!({"timeout_ms": 1_000})), 1_000);
        assert_eq!(
            scope_wait_ms(&json!({"timeout_ms": u64::MAX})),
            MAX_SCOPE_WAIT_MS
        );
        let wait = proxy_wait(
            &call("wait_for_scope_clear", json!({"timeout_ms": 1_000})),
            Duration::ZERO,
        );
        assert_eq!(wait, Duration::from_secs(1 + 2) + PROXY_MARGIN);
    }

    /// Anything but a tool call, and a fast tool, waits the floor: a server
    /// that never answers still ends the connection in good time.
    #[test]
    fn other_requests_wait_the_floor() {
        let ping = json!({"jsonrpc": "2.0", "id": 1, "method": "ping"});
        assert_eq!(proxy_wait(&ping, PROXY_IO_TIMEOUT), PROXY_IO_TIMEOUT);
        assert_eq!(proxy_wait(&Value::Null, PROXY_IO_TIMEOUT), PROXY_IO_TIMEOUT);
        let fast = call("report_status", json!({"status": "working"}));
        assert_eq!(proxy_wait(&fast, PROXY_IO_TIMEOUT), PROXY_IO_TIMEOUT);
    }

    /// The read-tool deadline must sit strictly below the proxy's socket
    /// timeout, or a slow call races the proxy and the connection dies anyway.
    #[test]
    fn read_tool_timeout_stays_below_proxy_timeout() {
        assert!(READ_TOOL_TIMEOUT < PROXY_IO_TIMEOUT);
    }
}
