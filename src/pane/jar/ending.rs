//! A tab's last jar as a start finds it: gone, ending, or still running,
//! told by its lock and, while it is still there, by what the jar says of
//! itself (#1454). A jar that says its program runs is refused at once; one
//! that says its program has ended is waited for until its lock is free;
//! only a jar that never answers is given up on, at the bound a restart
//! waits for a jar ([`END_HELD_WAIT`]), and then nothing is concluded of its
//! program.

use std::path::Path;
use std::time::{Duration, Instant};

use anyhow::Context;

use super::place::{self, Place, SocketState, socket_state};
use super::{END_HELD_WAIT, ENDING_POLL, Watch};

/// What the last jar said of its program.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Said {
    /// It runs.
    Runs,
    /// It has ended: the jar is ending.
    Ended,
    /// Nothing: the jar didn't answer.
    Nothing,
    /// A critical kind spyc doesn't know, which ends the asking (SPYC-TRAP
    /// `jar-client-rule`).
    Met(spyc_jar::client::UnknownKind),
}

/// Why a start is refused beside a jar at `socket` that says its program runs.
pub(super) fn still_runs(socket: &Path) -> anyhow::Error {
    anyhow::anyhow!(
        "this tab's jar still runs at {}; its program wasn't started twice",
        socket.display()
    )
}

/// Whether a jar is there at `socket` and says, within `wait`, that its
/// program runs.
pub(super) fn says_it_runs(socket: &Path, wait: Duration) -> bool {
    socket_state(socket) == SocketState::Live
        && matches!(described_exit(socket, wait), Some(Ok(false)))
}

/// Clear the way for a tab's start at `socket`: its last jar gone, its
/// socket and token removed when its lock is free. Refused, saying what was
/// seen, while the jar is there, and once it isn't, as `earlier` refuses for
/// the program the tab had: nothing is removed before either.
///
/// SPYC-TRAP(jar-never-twice): the last of a start's waits for the jar before
/// it, so the tab is asked here, after them all. Closed as its jar went, it
/// would start the program beside the same tab opened again.
pub(super) fn clear_for_start(
    place: &Place,
    socket: &Path,
    watch: Option<&Watch>,
    earlier: impl FnOnce() -> anyhow::Result<()>,
) -> anyhow::Result<()> {
    let found = ended_on_evidence(socket, watch);
    anyhow::ensure!(
        watch.is_none_or(Watch::wanted),
        "the tab closed while its last jar went"
    );
    match found {
        (SocketState::Live, Said::Runs) => return Err(still_runs(socket)),
        (SocketState::Live, Said::Met(met)) => anyhow::bail!(
            "this tab's last jar at {} sent a message this spyc doesn't know (kind {}); its program wasn't started twice",
            socket.display(),
            met.kind
        ),
        (SocketState::Live, Said::Ended) => anyhow::bail!(
            "this tab's last jar at {} says its program has ended, but it didn't go; its program wasn't started again",
            socket.display()
        ),
        // A jar that never answered may be busy or gone: nothing says which.
        (SocketState::Live, Said::Nothing) | (SocketState::Unknown, _) => anyhow::bail!(
            "can't tell whether this tab's last jar still runs at {}; its program wasn't started twice",
            socket.display()
        ),
        (SocketState::Stale, _) => {
            earlier()?;
            std::fs::remove_file(socket).with_context(|| format!("remove {}", socket.display()))?;
            super::tokens::forget(place, socket);
        }
        (SocketState::Missing, _) => earlier()?,
    }
    Ok(())
}

/// The state of the jar at `socket` once it has ended, or once the jar says
/// its program runs, with what the jar said. A jar that says its program
/// has ended is waited for on its lock; [`END_HELD_WAIT`] bounds the wait
/// only as a backstop, as it bounds the asking of a jar that doesn't answer.
fn ended_on_evidence(socket: &Path, watch: Option<&Watch>) -> (SocketState, Said) {
    let until = Instant::now() + END_HELD_WAIT;
    let mut said = Said::Nothing;
    let mut told_silent = false;
    loop {
        let state = socket_state(socket);
        let left = until.saturating_duration_since(Instant::now());
        if state != SocketState::Live || left.is_zero() {
            return (state, said);
        }
        if said == Said::Nothing {
            match described_exit(socket, left) {
                Some(Ok(false)) => return (state, Said::Runs),
                Some(Err(met)) => return (state, Said::Met(met)),
                Some(Ok(true)) => {
                    said = Said::Ended;
                    if let Some(w) = watch {
                        w.say(
                            "Its last jar says its program has ended: waiting for the jar to go…",
                        );
                    }
                }
                None => {
                    if let Some(w) = watch.filter(|_| !told_silent) {
                        w.say("Its last jar is still there and doesn't answer: asking it again…");
                        told_silent = true;
                    }
                }
            }
        }
        std::thread::sleep(ENDING_POLL);
    }
}

/// Whether the jar at `socket` says, within `wait`, that its program has
/// ended; `None` when it doesn't answer, and the kind when it sent one spyc
/// doesn't know.
fn described_exit(
    socket: &Path,
    wait: Duration,
) -> Option<Result<bool, spyc_jar::client::UnknownKind>> {
    place::trusted(socket).ok()?;
    match spyc_jar::client::describe_within(socket, wait) {
        Ok(fields) => Some(Ok(fields.iter().any(|(k, _)| k == "exit"))),
        Err(e) => spyc_jar::client::met_in(&e).map(Err),
    }
}
