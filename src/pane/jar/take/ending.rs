//! A jar a take-back meets as it ends (#2522): its program over, its socket
//! gone, its lock held a moment more, then its process a moment after its
//! lock. Nothing answers there and nothing is left to take back. The
//! take-back looks again until the jar has gone, on its lock's evidence, and
//! concludes nothing from the wait.

use std::path::Path;
use std::time::Instant;

use super::super::{ENDED_LOCK_WAIT, ENDING_POLL, JarProcess, Spec, Watch, runs, unreached};
use super::{SocketState, socket_state};
use crate::pane::earlier::Earlier;

/// What the tab `spec` starts says while its last jar, which has let its
/// socket go, lets the rest go: that its program ended only once that is
/// known.
pub(super) fn says(spec: &Spec, socket: &Path) -> &'static str {
    if program_ended(spec, socket) {
        "Its program has ended: waiting for its last jar to go…"
    } else {
        "Its jar's socket has gone: waiting for the jar to go or to put it back…"
    }
}

/// What it says while its jar, still there, doesn't answer, for `why`.
pub(super) fn silent(spec: &Spec, socket: &Path, why: &str) -> String {
    if program_ended(spec, socket) {
        return says(spec, socket).into();
    }
    format!(
        "Its jar hasn't answered ({why}). It still runs, and this tab is taken back once it does."
    )
}

/// Whether the jar at `socket`, which this spyc has no token for, has gone, or
/// has let its socket go. One whose socket a cleaner removed puts it back
/// within its socket check, and is then there with no token.
pub(super) fn lets_go(socket: &Path) -> bool {
    socket.symlink_metadata().is_err() || socket_state(socket) != SocketState::Live
}

/// Whether what a session's save names shows that the jar at `socket`, which
/// has let its socket go, holds no program that runs: it is the process the
/// save names, a jar runs one program in its life, and nothing of that one is
/// left.
fn program_ended(spec: &Spec, socket: &Path) -> bool {
    let Some(saved @ Earlier::Ran { .. }) = spec.after_quit else {
        return false;
    };
    socket.symlink_metadata().is_err()
        && spec.adopt_process.is_some_and(runs)
        && saved.shown_ended().is_ok()
}

/// The jar at `socket`, the process `jar`, was live a look ago and has let its
/// lock go: wait for its process to end, as one that ends does a moment later,
/// for a bounded time and while the tab wants it. Whether the jar is live
/// there again instead, its files put back. One still running without them is
/// the caller's to call out of reach.
pub(super) fn comes_back(
    socket: &Path,
    jar: Option<JarProcess>,
    watch: Option<&Watch>,
    say: &mut dyn FnMut(String),
) -> bool {
    if unreached(socket, jar).is_some() {
        say("Its last jar has let its files go: waiting for its process to end…".into());
    }
    let until = Instant::now() + ENDED_LOCK_WAIT;
    while unreached(socket, jar).is_some()
        && watch.is_none_or(Watch::wanted)
        && Instant::now() < until
    {
        std::thread::sleep(ENDING_POLL);
    }
    socket_state(socket) == SocketState::Live
}
