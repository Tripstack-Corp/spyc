//! A jar's start mark (#1781): from its socket's bind until its starter
//! connects, a new jar has no owner and describes itself as one whose owner
//! went, so another spyc's look for jars no spyc owns could take a tab a
//! running spyc is opening for an orphan. `jar::spawn` marks the start, the
//! spyc's pid and start, beside the jar's token before the jar runs. A start
//! that fails or panics removes the mark ([`Marked`]); one that succeeds
//! keeps it until a save of the spyc's session lists the jar ([`saved_in`],
//! #1793), from when the look finds the jar by that session instead. The
//! look leaves a jar whose mark names a spyc still running
//! ([`starter_running`]). A start that fails or panics once the jar it
//! started runs tells that jar to end and forgets it, its token and its mark
//! ([`Unfinished`], #2050); a jar it took back is left as it was.
//!
//! A mark a crashed starter leaves goes with the jar's token
//! (`tokens::forget`: a discard, an ending, the sweep of the jar's stale
//! socket), or when a spyc takes the jar back (`take::try_once`). A dead
//! spyc's mark names nobody meanwhile, so its jar is offered as before.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::place::Place;
use crate::proc_group::Exact;

/// What a mark says of the spyc starting a jar: its pid, its start in
/// seconds where read, and its exact start (#1708).
#[derive(Debug, Serialize, Deserialize)]
struct Starter {
    pid: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    started: Option<u64>,
    #[serde(flatten)]
    exact: Exact,
}

/// Where the mark that a spyc is starting the jar at `socket` is kept, in
/// the tokens directory `dir`: a dot-file beside its token, which the
/// session tokens' sweep passes over.
fn path_in(dir: &Path, socket: &Path) -> Option<PathBuf> {
    let stem = socket.file_stem()?.to_str()?;
    Some(dir.join(format!(".{stem}.starting")))
}

/// A start's mark: dropping it removes the mark, so a start that fails, or
/// a panic unwinding through `jar::spawn`, leaves none. A start that
/// succeeds keeps it ([`Marked::keep`]).
#[must_use = "dropping it removes the mark at once"]
pub(super) struct Marked<'a> {
    place: &'a Place,
    socket: &'a Path,
}

impl Drop for Marked<'_> {
    fn drop(&mut self) {
        unmark(self.place, self.socket);
    }
}

impl Marked<'_> {
    /// The start succeeded: the mark stays until a save of this spyc's
    /// session lists the jar ([`saved_in`]), so no look finds the jar neither
    /// marked nor listed while this spyc runs, though it stops before it
    /// saves (#1793).
    pub(super) const fn keep(self) {
        std::mem::forget(self);
    }
}

/// Mark the jar at `socket` as this spyc's to start, by its pid and start,
/// `0600` beside its token. A mark that can't be written leaves the jar
/// unmarked, as every jar was before marks: the start goes on.
pub(super) fn mark<'a>(place: &'a Place, socket: &'a Path) -> Marked<'a> {
    let marked = Marked { place, socket };
    let Some(path) = path_in(&place.tokens, socket) else {
        return marked;
    };
    let starter = Starter {
        pid: std::process::id(),
        started: crate::proc_group::own_start_secs(),
        exact: crate::proc_group::own_exact(),
    };
    let written = serde_json::to_vec(&starter)
        .map_err(anyhow::Error::from)
        .and_then(|mark| crate::state::private::write(&path, &mark).map_err(anyhow::Error::from));
    if let Err(e) = written {
        crate::spyc_debug!("jar start: {} unmarked: {e:#}", path.display());
    }
    marked
}

/// The jars at `sockets` are listed in a save of this spyc's session: a
/// look finds each by that session now, so no mark need say this spyc is
/// starting it (#1793).
pub(super) fn saved_in<'a>(dir: &Path, sockets: impl IntoIterator<Item = &'a Path>) {
    for socket in sockets {
        forget_in(dir, socket);
    }
}

/// A start from when it has started its jar until its pane is made (#2050,
/// the owner's ruling 45). Dropped before then, because the start failed or
/// panicked on its worker, it tells the jar to end its program and forgets
/// the jar, its token and its mark, so no look offers it as a jar no spyc
/// owns. A jar the start took back is not its own: it is left running, its
/// token kept. A panic that ends spyc is a crash and does neither
/// (SPYC-TRAP `panic-severs-jars`).
#[must_use = "dropping it ends and forgets the jar it holds at once"]
pub struct Unfinished(Option<Started>);

/// The jar a start started, and what reaches its program.
struct Started {
    place: Place,
    socket: PathBuf,
    signals: super::Signals,
}

impl Unfinished {
    /// A start that holds no jar of its own: one with no jar, or one that
    /// took a program back.
    pub const NONE: Self = Self(None);

    /// The start in `place` whose jar is at `socket`, its program reached
    /// through `signals`: armed unless it `took_back` a program already in
    /// that jar.
    pub fn for_started_jar(
        place: Option<&Place>,
        socket: Option<&Path>,
        signals: Option<super::Signals>,
        took_back: bool,
    ) -> Self {
        match (place, socket, signals) {
            (Some(place), Some(socket), Some(signals)) if !took_back => Self(Some(Started {
                place: place.clone(),
                socket: socket.to_path_buf(),
                signals,
            })),
            _ => Self::NONE,
        }
    }

    /// The pane is made, and the jar is its tab's.
    pub fn finished(mut self) {
        self.0 = None;
    }
}

impl Drop for Unfinished {
    fn drop(&mut self) {
        let Some(started) = self.0.take() else {
            return;
        };
        // No start runs on the UI thread, so no test reaches this (#2050).
        if std::thread::panicking() && crate::terminal::a_panic_here_ends_spyc() {
            return;
        }
        let _ = started.signals.send(spyc_jar::proto::JarSignal::Kill);
        crate::spyc_debug!(
            "jar start: {} told to end and forgotten: the start failed once the jar ran",
            started.socket.display()
        );
        super::tokens::forget(&started.place, &started.socket);
        // Told to end, the jar is for no spyc to read.
        crate::handover_fault::kept();
    }
}

/// [`saved_in`] `place`'s tokens directory, else this user's: what
/// `jar::listed_in_a_save` does after a save of this spyc's session.
pub fn listed_in_a_save<'a>(place: Option<&Place>, sockets: impl IntoIterator<Item = &'a Path>) {
    let dir = match place {
        Some(place) => place.tokens.clone(),
        None => match super::place::tokens_dir() {
            Ok(dir) => dir,
            Err(e) => {
                crate::spyc_debug!("jar start marks: none looked for: {e:#}");
                return;
            }
        },
    };
    saved_in(&dir, sockets);
}

/// No spyc is starting the jar at `socket` now: its start failed, or a spyc
/// took it back.
pub(super) fn unmark(place: &Place, socket: &Path) {
    forget_in(&place.tokens, socket);
}

/// [`unmark`], in the tokens directory `dir`.
pub(super) fn forget_in(dir: &Path, socket: &Path) {
    if let Some(mark) = path_in(dir, socket) {
        let _ = crate::state::private::remove(&mark);
    }
}

/// The pid of the spyc starting the jar at `socket`, when its mark names one
/// that still runs: judged by its pid, start and exact start as a saved
/// session's spyc is (`sessions::another_spyc_runs`), so the mark of a spyc
/// that died, or whose pid another process has since, names none. This
/// spyc's own mark is no other's, and a mark that doesn't read names none.
pub(super) fn starter_running(place: &Place, socket: &Path) -> Option<u32> {
    let path = path_in(&place.tokens, socket)?;
    let starter: Starter = serde_json::from_slice(&super::tokens::read_own(&path)?).ok()?;
    crate::state::sessions::another_spyc_runs(Some(starter.pid), starter.started, starter.exact)
        .then_some(starter.pid)
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};
    use std::time::Duration;

    use super::super::place::{HOLD, Place};
    use crate::fork_lock::Fork;

    fn place_in(dir: &Path) -> Place {
        Place {
            binary: PathBuf::from("/nonexistent"),
            dirs: vec![dir.join("jars")],
            tokens: dir.join("jar-tokens"),
            hold: HOLD,
            repaint_hold: Duration::from_secs(2),
        }
    }

    /// #1781: a start's mark names its spyc while that one runs, and none
    /// once it has died or its pid is another process's. This spyc's own is
    /// no other's; the session tokens' sweep leaves it, and forgetting the
    /// token, or the start's end, takes it.
    #[test]
    fn a_start_names_its_spyc_while_it_runs() {
        let tmp = tempfile::tempdir().unwrap();
        let place = place_in(tmp.path());
        let socket = place.sockets().join("0123456789abcdef.sock");
        let mark = place.tokens.join(".0123456789abcdef.starting");
        super::super::tokens::save(&place, &socket, b"t").unwrap();
        assert_eq!(super::starter_running(&place, &socket), None, "no mark");
        let mut other = std::process::Command::new("sleep")
            .arg("30")
            .fork_spawn()
            .unwrap();
        let pid = other.id();
        let mut started = None;
        crate::patience::until(
            "the other process's start",
            Duration::from_millis(20),
            || {
                started = crate::proc_group::started_epoch_secs(pid);
                started.is_some()
            },
        );
        let started = started.unwrap();
        let exact = crate::proc_group::read_of(pid).exact;
        let names = |started: u64, exact: crate::proc_group::Exact| {
            let starter = super::Starter {
                pid,
                started: Some(started),
                exact,
            };
            std::fs::write(&mark, serde_json::to_vec(&starter).unwrap()).unwrap();
        };
        names(started, exact);
        assert_eq!(super::starter_running(&place, &socket), Some(pid));
        names(started + 3600, crate::proc_group::Exact::NONE);
        assert_eq!(
            super::starter_running(&place, &socket),
            None,
            "a mark whose pid another process has"
        );
        // #1708: within the seconds' slack, the exact start tells a later
        // process with the pid from the one the mark names.
        let later = crate::proc_group::Exact {
            start_ticks: exact.start_ticks.map(|t| t + 1),
            start_us: exact.start_us.map(|us| us + 1),
            ..exact
        };
        names(started, later);
        assert_eq!(
            super::starter_running(&place, &socket),
            None,
            "a mark whose pid a later process has, within the slack"
        );
        std::fs::write(&mark, format!("{pid} {started}\n")).unwrap();
        assert_eq!(
            super::starter_running(&place, &socket),
            None,
            "a mark that doesn't read"
        );
        names(started, exact);
        other.kill().unwrap();
        other.wait().unwrap();
        assert_eq!(
            super::starter_running(&place, &socket),
            None,
            "a dead spyc's mark"
        );

        let marked = super::mark(&place, &socket);
        let own: super::Starter = serde_json::from_slice(&std::fs::read(&mark).unwrap()).unwrap();
        assert_eq!(own.pid, std::process::id(), "{own:?}");
        assert_eq!(own.exact, crate::proc_group::own_exact(), "{own:?}");
        assert_eq!(
            super::starter_running(&place, &socket),
            None,
            "this spyc's own"
        );
        assert_eq!(super::super::place::sweep(&place, Duration::ZERO), 0);
        assert!(mark.exists(), "the sweep took a start's mark");
        drop(marked);
        assert!(!mark.exists(), "the start's end left its mark");
        let marked = super::mark(&place, &socket);
        super::super::tokens::forget(&place, &socket);
        assert!(!mark.exists(), "the mark outlived the token");
        drop(marked);
        super::mark(&place, &socket).keep();
        assert!(mark.exists(), "a start that succeeded let its mark go");
        super::unmark(&place, &socket);
        assert!(!mark.exists(), "a take-back left the mark");
        super::mark(&place, &socket).keep();
        super::saved_in(&place.tokens, [socket.as_path()]);
        assert!(!mark.exists(), "a save that lists the jar left its mark");
    }
}
