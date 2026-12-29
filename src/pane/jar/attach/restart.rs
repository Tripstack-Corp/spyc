//! The wait for a session's spyc that `spyc attach` can't reach at its MCP
//! socket, or that doesn't answer there, while its jar runs it: it may be
//! between images (#1991), have lost its socket (#2052), or have a loop that
//! answers nothing. Its jar tells it from a spyc that died (`spyc_runs`), and
//! what it left in spyc's state says when it is between images
//! (`mcp::restarting`): then it is waited for however long it takes (#2273).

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
/// that answers nothing. Waited for, saying so, for as long as it says it is
/// between images ([`Wait`]), and else up to [`UPGRADE_WAIT`], however it
/// stays out of reach. `Ok(None)` when it can't say (`mcp::ask_behind`), or
/// its jar no longer runs it, the session's end for the attach to find. An
/// error when the wait runs out: the clock bounds the wait and decides
/// nothing, so nothing attaches.
pub(super) fn after_restart(
    socket: &Path,
    pid: u32,
    mut how: OutOfReach,
) -> anyhow::Result<Option<crate::mcp::Behind>> {
    let mut wait = Wait::start();
    if !wait.goes_on_restarting(pid) {
        crate::stderr_capture::say(format_args!(
            "spyc: the session's spyc {how}, and may be restarting: waiting for it"
        ));
    }
    loop {
        std::thread::sleep(TAKEOVER_POLL);
        match crate::mcp::ask_behind(pid) {
            Ok(answer) => return Ok(answer),
            Err(e) => match out_of_reach(&e, socket, pid) {
                Some(now) => how = now,
                None => return Ok(None),
            },
        }
        // Read after each look, so an attach stopped past the deadline still
        // looks once before it ends.
        anyhow::ensure!(
            wait.goes_on(pid),
            "its spyc still {how}, and may be restarting"
        );
    }
}

/// A wait for a session's spyc whose jar runs it: up to [`UPGRADE_WAIT`], the
/// clock starting again for as long as that spyc says it is between its
/// images (`mcp::restarting`), which no clock ends (#2273).
pub(super) struct Wait {
    until: Instant,
    /// When a spyc that restarts has taken long enough to say so again.
    slow_at: Instant,
    /// Whether it has said that the spyc restarts, and that it still does.
    said: bool,
    said_slow: bool,
}

impl Wait {
    pub(super) fn start() -> Self {
        let until = Instant::now() + UPGRADE_WAIT;
        Self {
            until,
            slow_at: until,
            said: false,
            said_slow: false,
        }
    }

    /// Whether to go on waiting for the spyc `pid`.
    pub(super) fn goes_on(&mut self, pid: u32) -> bool {
        self.goes_on_restarting(pid) || Instant::now() < self.until
    }

    /// Whether the spyc `pid` says it is between its images, told to the
    /// user the first time it does, and once more when it is slow.
    fn goes_on_restarting(&mut self, pid: u32) -> bool {
        if !crate::mcp::restarting(pid) {
            return false;
        }
        let now = Instant::now();
        self.until = now + UPGRADE_WAIT;
        if !std::mem::replace(&mut self.said, true) {
            crate::stderr_capture::say(format_args!(
                "spyc: the session's spyc is restarting for an upgrade: waiting for it (^C stops waiting)"
            ));
        }
        if now >= self.slow_at && !std::mem::replace(&mut self.said_slow, true) {
            crate::stderr_capture::say("spyc: it is still restarting: waiting on");
        }
        true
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
pub(in crate::pane::jar) fn between_images(e: &anyhow::Error, socket: &Path, pid: u32) -> bool {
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
/// ([`spyc_runs_by`]), or may: a jar that is there and doesn't answer hasn't
/// said that its spyc has gone (#2496). Every caller's wait is bounded, but
/// for a spyc that says it is between its images ([`Wait`]), which `^C` ends.
pub(super) fn spyc_runs(socket: &Path, pid: u32) -> bool {
    use super::super::place::{SocketState, describe, socket_state};
    describe(socket).map_or_else(
        |_| {
            !matches!(
                socket_state(socket),
                SocketState::Stale | SocketState::Missing
            )
        },
        |fields| spyc_runs_by(&fields, pid),
    )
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

#[cfg(test)]
mod tests {
    use std::os::unix::net::UnixListener;

    use super::super::super::test_dir::TestDir;
    use super::spyc_runs;

    /// #2496: a jar that is there and doesn't say whether it runs its spyc
    /// hasn't said that the spyc has gone, so what waits for the spyc waits on.
    /// One that has gone runs none.
    #[test]
    fn a_silent_jar_is_not_one_whose_spyc_has_gone() {
        let dir = TestDir::new("rs");
        let socket = dir.path().join("SILENT.sock");
        let listening = UnixListener::bind(&socket).unwrap();
        let pid = std::process::id();
        assert!(
            spyc_runs(&socket, pid),
            "no answer was taken for a spyc that has gone"
        );
        drop(listening);
        std::fs::remove_file(&socket).unwrap();
        assert!(!spyc_runs(&socket, pid), "a jar that has gone runs no spyc");
    }
}
