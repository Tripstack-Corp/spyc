//! The spyc an agent's MCP proxy starts on. The rule: a call that changes
//! something never runs in a project the agent's pane doesn't belong to
//! (#2066), so a pane's proxy takes the spyc that has the pane and no other:
//! the owner its jar names, the spyc that launched it, or one rooted at the
//! agent's directory or above that says it holds the pane. The jar an agent is
//! told of may be another pane's, the one its spyc runs in ([`has_pane`]).
//! With no such spyc, the proxy answers in place, reading only, and looks
//! again at each request (`proxy::Start::Alone`), so it finds its spyc once
//! `spyc -r` has the tab.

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
    let jar = env.jar.as_deref();
    let owner = jar.map(crate::pane::jar::owner_mcp_answered);
    // A jar that answers and names no owner may have left the launching spyc,
    // and that spyc's pid may be another's now: it is asked. So it is when the
    // owner named hasn't the pane.
    let unowned = match owner {
        Some(Ok(Some(owner))) if has_pane(&owner, env, &holds) => {
            mcp_log(&format!("stdio: the pane's jar names {}", owner.display()));
            return reach(&owner).ok();
        }
        Some(Ok(_)) => true,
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

/// Whether `owner`, the spyc that owns the jar `env` names, has the pane
/// `env` describes. The spyc that launched the agent does, or answers that the
/// pane has moved; another is asked. One that says no may be a spyc whose pane
/// the launching spyc runs in, its jar passed on to a tab with none of its own
/// by an earlier spyc. Or the jar is the tab's own and the pane isn't: a
/// tab spyc gives no id, in a spyc run in another's pane, names that pane. The
/// launching spyc holds the pane named in both, and runs in the jar in the
/// first alone.
fn has_pane(owner: &Path, env: &PaneEnv, holds: &dyn Fn(&Path) -> bool) -> bool {
    let launcher = env.sock.as_deref();
    env.pane_id.is_none()
        || launcher == Some(owner)
        || holds(owner)
        || launcher.is_some_and(|sock| holds(sock) && !runs_in(sock, env.jar.as_deref()))
}

/// Whether the spyc whose socket is `sock` runs in `jar`, by its pid, which
/// names the socket.
fn runs_in(sock: &Path, jar: Option<&Path>) -> bool {
    let pid = (sock.file_stem()).and_then(|name| name.to_str()?.strip_prefix("mcp-")?.parse().ok());
    let program = jar
        .and_then(crate::pane::jar::shutdown::program_pid)
        .and_then(|pid| u32::try_from(pid).ok());
    pid.zip(program).is_some_and(|(pid, program)| {
        crate::proc_group::has_ancestor(pid, |above, _| above == program)
    })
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
