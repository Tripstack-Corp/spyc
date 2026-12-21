//! The wait for a session's spyc that `spyc attach` can't reach at its MCP
//! socket, or that doesn't answer there, while its jar runs it: it may be
//! between images (#1991), have lost its socket (#2052), or have a loop that
//! answers nothing. Its jar tells it from a spyc that died (`spyc_runs`).

use std::path::Path;
use std::time::Instant;

use super::{TAKEOVER_POLL, UPGRADE_WAIT, jar_spyc};

/// Whether `spyc attach` waited for the session's spyc, looked at once more
/// just before it attaches: one it can't reach at its MCP socket, or that
/// doesn't answer there, while its jar runs it is waited for
/// ([`after_restart`]), an error when that runs out. No answer is never a
/// pass: a spyc whose loop has ended to upgrade answers nothing until its
/// socket goes (#1991). Only an answer passes, or a jar that no longer runs
/// the spyc, which leaves the session's end for the attach to find.
pub(super) fn waited_for_restart(socket: &Path) -> anyhow::Result<bool> {
    let Some(pid) = jar_spyc(socket, UPGRADE_WAIT)? else {
        return Ok(false);
    };
    match crate::mcp::ask_behind(pid).map_err(|e| out_of_reach(&e, socket, pid)) {
        Err(Some(how)) => after_restart(socket, pid, how).map(|_| true),
        _ => Ok(false),
    }
}

/// The answer to `spyc/behind` of the session's spyc `pid`, out of reach
/// as `how` says while the session's jar at `socket` runs it: it may be
/// between images (#1991), have lost its socket (#2052), or have a loop
/// that answers nothing, which nothing here tells apart. Waited for up to
/// [`UPGRADE_WAIT`], saying so, however it stays out of reach. `Ok(None)`
/// when it can't say (`mcp::ask_behind`), or its jar no longer runs it, the session's end for
/// the attach to find. An error when the wait runs out: the clock bounds the
/// wait and decides nothing, so nothing attaches.
pub(super) fn after_restart(
    socket: &Path,
    pid: u32,
    mut how: OutOfReach,
) -> anyhow::Result<Option<crate::mcp::Behind>> {
    eprintln!("spyc: the session's spyc {how}, and may be restarting: waiting for it");
    // The deadline is read after each look, so an attach stopped past it
    // still looks once before it ends.
    let until = Instant::now() + UPGRADE_WAIT;
    loop {
        std::thread::sleep(TAKEOVER_POLL);
        match crate::mcp::ask_behind(pid) {
            Ok(answer) => return Ok(answer),
            Err(e) => match out_of_reach(&e, socket, pid) {
                Some(now) => how = now,
                None => return Ok(None),
            },
        }
        anyhow::ensure!(
            Instant::now() < until,
            "its spyc still {how}, and may be restarting"
        );
    }
}

/// How a session's spyc whose jar runs it is out of `spyc attach`'s reach.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum OutOfReach {
    /// Nothing there took the request: none listens at its MCP socket, its
    /// listener went before the request was sent, or the request failed
    /// before it could be sent.
    Unbound,
    /// Its MCP socket took the request, and no answer came
    /// ([`crate::mcp::NoAnswer`]).
    Unanswered,
}

impl std::fmt::Display for OutOfReach {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Unbound => "can't be reached at its MCP socket",
            Self::Unanswered => "doesn't answer at its MCP socket",
        })
    }
}

/// How the spyc `pid` is out of reach, by `e`, a look at it that failed,
/// while the session's jar at `socket` still runs it: its socket took the
/// request and no answer came, as when its loop has ended to upgrade and its
/// socket isn't yet removed, or the request failed in any other way, as when
/// its listener goes at the `exec` of a new image between the connect and
/// the send (#1991). A look fails in no way that is a pass. `None` when its
/// jar no longer runs it.
pub(super) fn out_of_reach(e: &anyhow::Error, socket: &Path, pid: u32) -> Option<OutOfReach> {
    let how = if e.downcast_ref::<crate::mcp::NoAnswer>().is_some() {
        OutOfReach::Unanswered
    } else {
        OutOfReach::Unbound
    };
    spyc_runs(socket, pid).then_some(how)
}

/// Whether `e`, a request to the spyc `pid` that failed, failed because
/// nothing listens at its MCP socket, or its listener went before the
/// request was sent, while the session's jar at `socket` still runs that
/// spyc: it may be between images (#1991), or have lost its socket (#2052).
pub(super) fn between_images(e: &anyhow::Error, socket: &Path, pid: u32) -> bool {
    nothing_listens(e) && spyc_runs(socket, pid)
}

/// Whether `e` failed for want of a listener: no socket there, one nothing
/// listens at, or one whose listener went after the connect, before the
/// request was sent (its pipe broken, or reset).
fn nothing_listens(e: &anyhow::Error) -> bool {
    use std::io::ErrorKind::{BrokenPipe, ConnectionRefused, ConnectionReset, NotFound};
    e.root_cause()
        .downcast_ref::<std::io::Error>()
        .is_some_and(|io| {
            matches!(
                io.kind(),
                NotFound | ConnectionRefused | BrokenPipe | ConnectionReset
            )
        })
}

/// Whether the session's jar at `socket` still runs the spyc `pid`
/// ([`spyc_runs_by`]).
pub(super) fn spyc_runs(socket: &Path, pid: u32) -> bool {
    super::super::place::describe(socket).is_ok_and(|fields| spyc_runs_by(&fields, pid))
}

/// Whether a session's jar, by what it describes, runs the spyc `pid`: it
/// names that pid as its program's and holds no exit. The jar is that
/// spyc's parent, so no other process has the pid while it does, and an
/// upgrade in place `exec`s in the same process. A spyc that died has its
/// exit in its jar.
pub(super) fn spyc_runs_by(fields: &[(String, String)], pid: u32) -> bool {
    let program = pid.to_string();
    let names = fields
        .iter()
        .any(|(k, v)| k == "program_pid" && *v == program);
    names && !fields.iter().any(|(k, _)| k == "exit")
}
