//! `spyc/behind`, answered by the socket thread from what the loop
//! publishes, never by asking the loop (#1991, B5). A loop that waits on a
//! foreground child (`$`, `$EDITOR`) answers nothing until the child ends,
//! and only a terminal attached to the session can end it: were the loop
//! asked, `spyc attach` would read that silence as a spyc between images
//! and never attach.
//!
//! Published: at start, the path this spyc runs from and how to tell whether
//! a newer spyc is installed there ([`publish_behind`]); and, as the loop
//! decides to leave for an upgrade in place, that it is leaving
//! ([`leaving_for_upgrade`]). A
//! look is answered only while something is published and the loop isn't
//! leaving; otherwise the socket thread says it has no answer (-32000), which
//! `spyc attach` waits on. So a spyc reads as between images only once it has
//! left (or is leaving) its loop for an upgrade, or before it has published,
//! and a spyc that isn't listening can't be asked at all.
//!
//! Ordering: the loop's thread stores the flag (`Release`) before the loop
//! leaves, and each look loads it (`Acquire`) before it answers. A look that
//! loads it unset comes before that store in the flag's modification order,
//! so its answer is one the spyc gave while still in its loop, as the loop's
//! own answer would have been; every look after the store gets no answer,
//! through the old image's socket's removal and its `exec`. The new image
//! starts with the flag unset and nothing published, and answers once its
//! start publishes again.
//!
//! No answer can't be told from a spyc that lost its socket (#2052), so one
//! that restarts leaves a file beside its socket that says so ([`mark_in`],
//! `mcp-<pid>.restarting`): made as the socket is removed for an upgrade in
//! place, and removed once the new image answers ([`publish_behind`]), which
//! keeps the pid. `spyc attach` waits for as long as it is there and the
//! session's jar runs that pid (#2273); a spyc that dies between its images
//! leaves it for the sweep. A file that can't be made leaves `spyc attach`
//! its clock, as does a spyc that predates it.
//!
//! No answer here blocks: one atomic load, and the stat
//! of the installed binary the loop's own answer made.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

use serde_json::{Value, json};

/// Whether a newer spyc is installed where this one runs from.
type Newer = Box<dyn Fn() -> bool + Send + Sync>;

/// What the socket thread answers from, once published.
struct Published {
    /// The path this spyc runs from, as it read it at its start.
    runs_from: Option<PathBuf>,
    /// Whether a newer spyc is installed there.
    newer: Newer,
}

/// What the socket thread answers from, once published.
static PUBLISHED: OnceLock<Published> = OnceLock::new();

/// Whether the loop is leaving, or has left, for an upgrade in place.
static LEAVING: AtomicBool = AtomicBool::new(false);

/// Publish the path this spyc runs from, `runs_from`, and how to tell
/// whether a newer spyc is installed there, for the socket thread to answer
/// `spyc/behind` with. The first published stays: one process runs one spyc,
/// and an upgrade's `exec` starts a new process image. From here this spyc
/// answers, so what its old image left to say it restarts goes.
pub fn publish_behind(
    runs_from: Option<PathBuf>,
    newer: impl Fn() -> bool + Send + Sync + 'static,
) {
    let _ = PUBLISHED.set(Published {
        runs_from,
        newer: Box::new(newer),
    });
    if let Some(dir) = super::state_dir() {
        let _ = crate::state::private::remove(&marker_in(&dir, std::process::id()));
    }
}

/// Say the loop is leaving for an upgrade in place (`true`), before it
/// leaves, or that it runs on after all (`false`).
pub fn leaving_for_upgrade(leaving: bool) {
    LEAVING.store(leaving, Ordering::Release);
}

/// Whether the loop has left for an upgrade in place.
pub(super) fn leaving() -> bool {
    LEAVING.load(Ordering::Acquire)
}

/// The file in `state_dir` that says the spyc `pid` is between its images.
fn marker_in(state_dir: &Path, pid: u32) -> PathBuf {
    state_dir.join(format!("mcp-{pid}{RESTARTING}"))
}

/// What the name of a [`marker_in`] file ends with.
pub(super) const RESTARTING: &str = ".restarting";

/// Say in `state_dir` that the spyc `pid` is between its images. Best
/// effort: without it, `spyc attach` waits on its clock.
pub(super) fn mark_in(state_dir: &Path, pid: u32) {
    let _ = crate::state::private::write(&marker_in(state_dir, pid), b"");
}

/// Whether the spyc `pid` says it is between its images. True of that spyc
/// only while the session's jar still runs `pid`: one that died there leaves
/// the file.
pub fn restarting(pid: u32) -> bool {
    super::state_dir().is_some_and(|dir| {
        crate::state::private::look(&marker_in(&dir, pid)).is_ok_and(|f| f.is_file())
    })
}

/// The answer to `spyc/behind` ([`answer_of`]), or why there is none.
pub(super) fn answer() -> Result<Value, &'static str> {
    if leaving() {
        return Err("spyc is leaving its loop for an upgrade");
    }
    let published = PUBLISHED.get().ok_or("spyc hasn't started")?;
    Ok(answer_of(
        (published.newer)(),
        published.runs_from.as_deref(),
    ))
}

/// `{"behind": bool, "path": "…", "version": "…"}`: whether another spyc is
/// installed where this one runs from since it started; that path, which
/// `spyc attach` compares with its own and never runs (owner ruling 77); and
/// this spyc's version, by which it tells an older install (#1439). No `path` when there is none, or
/// it isn't UTF-8: a JSON string is, and the path shown with U+FFFD in place
/// of its other bytes may name another file.
fn answer_of(behind: bool, runs_from: Option<&Path>) -> Value {
    let mut answer = json!({ "behind": behind });
    if let Some(path) = runs_from.and_then(Path::to_str) {
        answer["path"] = path.into();
    }
    if let Some(version) = crate::version_order::ours() {
        answer["version"] = version.to_string().into();
    }
    answer
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ours() -> String {
        crate::version_order::ours().unwrap().to_string()
    }

    /// Owner ruling 77: the answer carries the path as it is, a space in it
    /// and all; and this spyc's version (#1439).
    #[test]
    fn the_answer_carries_the_path_this_spyc_runs_from() {
        let path = Path::new("/Users/u/my tools/spyc");
        assert_eq!(
            answer_of(true, Some(path)),
            json!({ "behind": true, "path": "/Users/u/my tools/spyc", "version": ours() })
        );
        assert_eq!(
            answer_of(false, None),
            json!({ "behind": false, "version": ours() })
        );
    }

    /// #2273: a spyc that says it is between its images says so until it
    /// answers again, its socket bound or not, and of itself alone.
    #[test]
    fn a_spyc_restarts_until_it_answers() {
        let state = tempfile::tempdir().unwrap();
        crate::state::with_state_root(state.path(), || {
            let me = std::process::id();
            assert!(!restarting(me));
            mark_in(state.path(), me);
            assert!(restarting(me) && !restarting(me + 1));
            let (tx, _rx) = std::sync::mpsc::channel();
            super::super::start_socket_server(state.path().join("ctx"), state.path(), tx)
                .expect("the MCP socket binds");
            assert!(restarting(me), "bound, and it answers nothing yet");
            publish_behind(None, || false);
            assert!(!restarting(me), "it answers, and still says it restarts");
        });
    }

    /// Owner ruling 77: a path that isn't UTF-8 is left out of the answer,
    /// never sent as shown, so `spyc attach` offers nothing.
    #[test]
    fn a_path_that_isnt_utf8_is_left_out_of_the_answer() {
        use std::os::unix::ffi::OsStrExt as _;
        let path = Path::new(std::ffi::OsStr::from_bytes(b"/x/\xfe/spyc"));
        assert_eq!(
            answer_of(true, Some(path)),
            json!({ "behind": true, "version": ours() })
        );
    }
}
