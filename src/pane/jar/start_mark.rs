//! A jar's start mark (#1781): from its socket's bind until its starter
//! connects, a new jar has no owner and describes itself as one whose owner
//! went, so another spyc's look for jars no spyc owns could take a tab a
//! running spyc is opening for an orphan. `jar::spawn` marks the start, the
//! spyc's pid and start, beside the jar's token before the jar runs, and
//! removes the mark once it owns the jar, or the start fails or panics
//! ([`Marked`]). The look leaves
//! a jar whose mark names a spyc still running ([`starter_running`]).
//!
//! A mark a crashed starter leaves goes with the jar's token
//! (`tokens::forget`: a discard, an ending, the sweep of the jar's stale
//! socket), or when a spyc takes the jar back (`take::try_once`). A dead
//! spyc's mark names nobody meanwhile, so its jar is offered as before.

use std::path::{Path, PathBuf};

use super::place::Place;

/// Where the mark that a spyc is starting the jar at `socket` is kept, in
/// the tokens directory `dir`: a dot-file beside its token, which the
/// session tokens' sweep passes over.
fn path_in(dir: &Path, socket: &Path) -> Option<PathBuf> {
    let stem = socket.file_stem()?.to_str()?;
    Some(dir.join(format!(".{stem}.starting")))
}

/// A start's mark: dropping it removes the mark, so a start that ends any
/// way, a panic unwinding through `jar::spawn` too, leaves none.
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

/// Mark the jar at `socket` as this spyc's to start, by its pid and start,
/// `0600` beside its token. A mark that can't be written leaves the jar
/// unmarked, as every jar was before marks: the start goes on.
pub(super) fn mark<'a>(place: &'a Place, socket: &'a Path) -> Marked<'a> {
    use std::os::unix::fs::PermissionsExt;
    let marked = Marked { place, socket };
    let Some(path) = path_in(&place.tokens, socket) else {
        return marked;
    };
    let started =
        crate::proc_group::own_start_secs().map_or_else(String::new, |secs| format!(" {secs}"));
    let mark = format!("{}{started}\n", std::process::id());
    if let Err(e) = crate::fs::write_atomic_with_permissions(
        &path,
        mark.as_bytes(),
        std::fs::Permissions::from_mode(0o600),
    ) {
        crate::spyc_debug!("jar start: {} unmarked: {e:#}", path.display());
    }
    marked
}

/// The jar at `socket` has its owner, or its start failed: no spyc is
/// starting it now.
pub(super) fn unmark(place: &Place, socket: &Path) {
    forget_in(&place.tokens, socket);
}

/// [`unmark`], in the tokens directory `dir`.
pub(super) fn forget_in(dir: &Path, socket: &Path) {
    if let Some(mark) = path_in(dir, socket) {
        let _ = std::fs::remove_file(mark);
    }
}

/// The pid of the spyc starting the jar at `socket`, when its mark names one
/// that still runs: judged by its pid and start as a saved session's spyc is
/// (`sessions::another_spyc_runs`), so the mark of a spyc that died, or
/// whose pid another process has since, names none. This spyc's own mark is
/// no other's.
pub(super) fn starter_running(place: &Place, socket: &Path) -> Option<u32> {
    let path = path_in(&place.tokens, socket)?;
    let mark = String::from_utf8(super::tokens::read_own(&path)?).ok()?;
    let mut words = mark.split_whitespace();
    let pid = words.next()?.parse().ok()?;
    let started = words.next().and_then(|secs| secs.parse().ok());
    crate::state::sessions::another_spyc_runs(Some(pid), started, crate::proc_group::Exact::NONE)
        .then_some(pid)
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};
    use std::time::Duration;

    use super::super::place::{HOLD, Place};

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
            .spawn()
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
        std::fs::write(&mark, format!("{pid} {started}\n")).unwrap();
        assert_eq!(super::starter_running(&place, &socket), Some(pid));
        std::fs::write(&mark, format!("{pid} {}\n", started + 3600)).unwrap();
        assert_eq!(
            super::starter_running(&place, &socket),
            None,
            "a mark whose pid another process has"
        );
        std::fs::write(&mark, format!("{pid} {started}\n")).unwrap();
        other.kill().unwrap();
        other.wait().unwrap();
        assert_eq!(
            super::starter_running(&place, &socket),
            None,
            "a dead spyc's mark"
        );

        let marked = super::mark(&place, &socket);
        let own = std::fs::read_to_string(&mark).unwrap();
        assert_eq!(
            own.split_whitespace().next(),
            Some(std::process::id().to_string().as_str()),
            "{own:?}"
        );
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
        std::mem::forget(super::mark(&place, &socket));
        super::unmark(&place, &socket);
        assert!(!mark.exists(), "a take-back left the mark");
    }
}
