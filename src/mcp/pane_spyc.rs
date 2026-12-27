//! The spyc an agent's MCP proxy starts on. The rule: a call that changes
//! something never runs in a project the agent's pane doesn't belong to
//! (#2066), so a pane's proxy takes the spyc that has the pane and no other:
//! the owner its jar names, the spyc that launched it, or one rooted at the
//! agent's directory or above that says it holds the pane. The jar an agent is
//! told of may be another pane's, the one its spyc runs in, or the pane may
//! be that one and the jar its own ([`has_pane`]). One that runs and doesn't
//! answer in time says neither: only a spyc that says it holds the pane is
//! taken then, and none when the jar isn't named for that pane.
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
use crate::pane::jar::{Whose, place};

/// How long a spyc asked whether it holds a pane has for each answer: past
/// the 5 s its loop has to give one.
const HOLDS_WAIT: Duration = Duration::from_secs(6);

/// The spyc that has the pane `env` describes, whose agent runs in `cwd`;
/// `None` while none does, or none can be told to.
pub(super) fn spyc_of(env: &PaneEnv, cwd: &Path) -> Option<UnixStream> {
    let pane = env.pane_id.as_deref();
    let holds = |sock: &Path| pane.is_some_and(|pane| holds_pane(sock, pane));
    let jar = env.jar.as_deref();
    let whose = jar.map(crate::pane::jar::whose);
    let silent = matches!(&whose, Some(Err(_))) && jar.is_some_and(|jar| !place::gone(jar));
    if let (Some(Err(e)), Some(jar)) = (&whose, jar) {
        let jar = jar.display();
        mcp_log(&format!("stdio: no answer from the jar {jar}: {e:#}"));
    }
    // A jar that isn't the pane's is another pane's, passed on, where the spyc
    // that has the pane named runs in it; or it is the program's own, and the
    // pane the one its spyc runs in, whose spyc would act in its own project.
    let another = match (&whose, jar, pane) {
        (Some(Ok(whose)), Some(jar), Some(pane)) => isnt_the_panes(Some(whose), jar, pane),
        (Some(Err(_)), Some(jar), Some(pane)) => silent && isnt_the_panes(None, jar, pane),
        _ => false,
    };
    let takes = |sock: &Path| holds(sock) && (!another || runs_in(sock, jar));
    // A jar that answers and names no owner may have left the launching spyc,
    // and that spyc's pid may be another's now: it is asked. So it is when the
    // owner named hasn't the pane, or the jar doesn't answer.
    let unowned = match whose.map(|whose| whose.map(|whose| whose.owner)) {
        Some(Ok(Some(owner))) if has_pane(&owner, env, &holds) => {
            mcp_log(&format!("stdio: the pane's jar names {}", owner.display()));
            return reach(&owner)
                .inspect_err(|e| {
                    mcp_log(&format!("stdio: {} is not reached: {e}", owner.display()));
                })
                .ok();
        }
        Some(Ok(_)) => true,
        Some(Err(_)) | None => silent,
    };
    if let Some(sock) = &env.sock {
        mcp_log(&format!("stdio: trying env socket {}", sock.display()));
        if (!unowned || takes(sock))
            && let Ok(stream) = reach(sock)
        {
            mcp_log("stdio: connected via env socket, proxying");
            return Some(stream);
        }
    }
    pane.and_then(|_| discover_spyc(cwd, &takes))
}

/// Whether the jar at `jar` isn't `pane`'s: `whose`, its answer, says so, or its
/// name isn't that pane's and it doesn't say. It gave no answer, or hasn't been told
/// its tab, as when its spyc ended just after the start.
fn isnt_the_panes(whose: Option<&Whose>, jar: &Path, pane: &str) -> bool {
    whose.is_some_and(|whose| whose.isnt_of(pane))
        || (whose.is_none_or(Whose::tab_untold) && !named_for(jar, pane))
}

/// Whether the jar at `jar` is `pane`'s by its name, which a tab's id gives it.
fn named_for(jar: &Path, pane: &str) -> bool {
    jar.file_stem().and_then(|name| name.to_str()) == Some(&*place::short_name(pane))
}

/// Whether `owner`, the spyc that owns the jar `env` names, has the pane
/// `env` describes. The spyc that [`launched`] the agent does, or answers that
/// the pane has moved; another is asked. One that says no may be a spyc whose
/// pane the launching spyc runs in, its jar passed on to a tab with none of its
/// own by an earlier spyc. Or the jar is the tab's own and the pane isn't: a
/// tab spyc gives no id, in a spyc run in another's pane, names that pane. The
/// launching spyc holds the pane named in both, and runs in the jar in the
/// first alone.
fn has_pane(owner: &Path, env: &PaneEnv, holds: &dyn Fn(&Path) -> bool) -> bool {
    let launcher = env.sock.as_deref();
    env.pane_id.is_none()
        || launched(owner, env)
        || holds(owner)
        || launcher.is_some_and(|sock| holds(sock) && !runs_in(sock, env.jar.as_deref()))
}

/// Whether the spyc whose socket is `owner` launched the agent: its socket is
/// the one `env` names, or its pid is in the context file's name. A script's
/// tab is told its own spyc's context file, but no socket or pane, so in a
/// spyc run in another's pane it names that spyc's.
fn launched(owner: &Path, env: &PaneEnv) -> bool {
    let context = (env.context.as_deref())
        .and_then(|file| crate::context::context_file_pid(file.file_name()?.to_str()?));
    env.sock.as_deref() == Some(owner) || (context.is_some() && context == pid_of(owner))
}

/// The pid of the spyc whose socket is `sock`, which names it.
fn pid_of(sock: &Path) -> Option<u32> {
    let name = sock.file_stem()?.to_str()?;
    name.strip_prefix("mcp-")?.parse().ok()
}

/// Whether the spyc whose socket is `sock` runs in `jar`, by its pid.
fn runs_in(sock: &Path, jar: Option<&Path>) -> bool {
    let program = jar
        .and_then(crate::pane::jar::shutdown::program_pid)
        .and_then(|pid| u32::try_from(pid).ok());
    pid_of(sock).zip(program).is_some_and(|(pid, program)| {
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

#[cfg(test)]
mod tests {
    use super::*;

    /// Its spyc tells a jar one thing at a time, and may end between two.
    #[test]
    fn a_jar_not_told_its_tab_is_the_panes_by_its_name() {
        let own = format!("/j/{}.sock", place::short_name("named"));
        let other = "/j/0123456789abcdef.sock";
        let pane = ("is", "pane");
        for (jar, told, isnt) in [
            (&*own, &[][..], false),
            (&own, &[pane], false),
            (&own, &[pane, ("pane_id", "other")], true),
            (other, &[], true),
            (other, &[pane], true),
            (other, &[pane, ("pane_id", "named")], false),
        ] {
            let fields = told.iter().map(|(k, v)| ((*k).into(), (*v).into()));
            let whose = Whose::from(fields.collect());
            let found = isnt_the_panes(Some(&whose), Path::new(jar), "named");
            assert_eq!(found, isnt, "{jar} {told:?}");
        }
        for (jar, isnt) in [(&*own, false), (other, true)] {
            let found = isnt_the_panes(None, Path::new(jar), "named");
            assert_eq!(found, isnt, "{jar}, silent");
        }
    }
}
