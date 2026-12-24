//! The spyc an agent's MCP proxy starts on. The rule: a call that changes
//! something never runs in a project the agent's pane doesn't belong to
//! (#2066), so a pane's proxy takes the spyc that has the pane and no other:
//! the owner its jar names, the spyc that launched it, or one rooted at the
//! agent's directory or above that says it holds the pane. With none, the
//! proxy answers in place, reading only, and looks again at each request
//! (`proxy::Start::Alone`), so it finds its spyc once `spyc -r` has the tab.

use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::Duration;

use serde_json::{Value, json};

use super::follow::{Outgoing, Upstream};
use super::protocol::PANE_ID_META;
use super::server::discover_spyc;
use super::{PaneEnv, mcp_log, reach};

/// How long a spyc asked whether it holds a pane has for each answer: past
/// the 5 s its loop has to give one.
const HOLDS_WAIT: Duration = Duration::from_secs(6);

/// The spyc that has the pane `env` describes, whose agent runs in `cwd`;
/// `None` while none does, or none can be told to.
pub(super) fn spyc_of(env: &PaneEnv, cwd: &Path) -> Option<UnixStream> {
    let pane = env.pane_id.as_deref();
    let holds = |sock: &Path| pane.is_some_and(|pane| holds_pane(sock, pane));
    let owner = env.jar.as_deref().map(crate::pane::jar::owner_mcp_answered);
    // A jar that answers and names no owner may have left the launching spyc,
    // and that spyc's pid may be another's now: it is asked.
    let unowned = match owner {
        Some(Ok(Some(owner))) => {
            mcp_log(&format!("stdio: the pane's jar names {}", owner.display()));
            return reach(&owner).ok();
        }
        Some(Ok(None)) => true,
        Some(Err(_)) | None => false,
    };
    if let Some(sock) = &env.sock {
        mcp_log(&format!("stdio: trying env socket {}", sock.display()));
        if (!unowned || holds(sock))
            && let Ok(stream) = reach(sock)
        {
            mcp_log("stdio: connected via env socket, proxying");
            return Some(stream);
        }
    }
    pane.and_then(|_| discover_spyc(cwd, &holds))
}

/// Whether the spyc at `sock` says it holds `pane`: `get_spyc_context` on a
/// connection that names it answers with the caller's own tab.
fn holds_pane(sock: &Path, pane: &str) -> bool {
    let holds = asked_pane(sock, pane).is_some_and(|id| id == pane);
    if !holds {
        mcp_log(&format!(
            "stdio: {} doesn't hold pane {pane}",
            sock.display()
        ));
    }
    holds
}

/// The id of the tab the spyc at `sock` finds for a connection from `pane`.
fn asked_pane(sock: &Path, pane: &str) -> Option<String> {
    let mut spyc = Upstream::new(reach(sock).ok()?, HOLDS_WAIT).ok()?;
    let mut ask = |id: u32, method: &str, params: Value| {
        let msg = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        let out = Outgoing {
            text: &msg.to_string(),
            parsed: Some(&msg),
        };
        let reply = spyc.exchange(out, HOLDS_WAIT, &mut Vec::new()).ok()??;
        serde_json::from_str::<Value>(&reply).ok()
    };
    let bound = ask(1, "initialize", json!({"_meta": {PANE_ID_META: pane}}))?;
    bound.get("result")?;
    let context = ask(
        2,
        "tools/call",
        json!({"name": "get_spyc_context", "arguments": {}}),
    )?;
    let context = context["result"]["content"][0]["text"].as_str()?;
    let context: Value = serde_json::from_str(context).ok()?;
    context["pane"]["id"].as_str().map(str::to_owned)
}
