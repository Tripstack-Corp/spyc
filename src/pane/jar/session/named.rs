//! The session jars going by a name, by their address or the name kept for
//! it: what the lock of the first says (#1352), whether one holds its lock,
//! and whether one runs a spyc a handover can give its session to (#2037).

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use super::super::place;
use super::shown_name;

/// What the lock of the session jar in `sessions` going by `name` says, by
/// its address or its name file, when there is one whose lock can be read
/// (#1352). This spyc's own, at `own`, is passed over: it holds this
/// spyc, and says nothing of another. Nothing is read in a directory this
/// user can't trust.
pub fn lock_named(
    sessions: &Path,
    name: &str,
    own: Option<&Path>,
) -> Option<spyc_jar::lock::LockState> {
    read_lock_named(sessions, name, own).map(|(state, _)| state)
}

/// What the session jars going by a name say of a spyc running in one: one
/// does, none does, or none was found to and the one named didn't answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SpycNamed {
    Runs,
    RunsNone,
    Unanswered(PathBuf),
}

/// Whether a session jar in `sessions` going by `name`, other than this
/// spyc's own at `own`, holds its lock for a spyc that runs: the one a
/// handover gives its session to (#2037). One holding its program's exit,
/// or naming a pid no process runs as, runs none; one whose program's start
/// can't be read is taken to run one; one not answering says neither (#2225).
pub fn runs_spyc_named(sessions: &Path, name: &str, own: Option<&Path>) -> SpycNamed {
    let mut unanswered = None;
    let held = locks_named(sessions, name, own)
        .into_iter()
        .filter(|(state, _)| *state == spyc_jar::lock::LockState::Held);
    for (_, socket) in held {
        match program_ended(&socket) {
            Some(false) => return SpycNamed::Runs,
            Some(true) => {}
            None => unanswered = unanswered.or(Some(socket)),
        }
    }
    unanswered.map_or(SpycNamed::RunsNone, SpycNamed::Unanswered)
}

/// Whether a session jar in `sessions` going by `name`, other than this
/// spyc's own at `own`, holds its lock: read without asking any jar.
pub fn held_named(sessions: &Path, name: &str, own: Option<&Path>) -> bool {
    locks_named(sessions, name, own)
        .iter()
        .any(|(state, _)| *state == spyc_jar::lock::LockState::Held)
}

/// The first session jar in `sessions` going by `name` whose lock can be
/// read, with what it says ([`lock_named`]).
fn read_lock_named(
    sessions: &Path,
    name: &str,
    own: Option<&Path>,
) -> Option<(spyc_jar::lock::LockState, PathBuf)> {
    locks_named(sessions, name, own).into_iter().next()
}

/// Every session jar in `sessions` going by `name` whose lock can be read, each
/// once (#2245), in the order the directory lists them, with what its lock says.
pub(super) fn locks_named(
    sessions: &Path,
    name: &str,
    own: Option<&Path>,
) -> Vec<(spyc_jar::lock::LockState, PathBuf)> {
    use spyc_jar::lock::LockState;
    if place::trusted_dir(sessions).is_err() {
        return Vec::new();
    }
    let own = own.and_then(Path::file_name);
    let Ok(entries) = std::fs::read_dir(sessions) else {
        return Vec::new();
    };
    let mut seen = std::collections::HashSet::new();
    entries
        .filter_map(Result::ok)
        .filter_map(|e| {
            let file = e.file_name().into_string().ok()?;
            let address = [".sock.lock", ".sock", ".name"]
                .iter()
                .find_map(|suffix| file.strip_suffix(suffix))?;
            Some(sessions.join(format!("{address}.sock")))
        })
        .filter(|socket| seen.insert(socket.clone()))
        .filter(|socket| socket.file_name() != own)
        .filter(|socket| shown_name(socket).as_deref() == Some(name))
        .map(|socket| (spyc_jar::lock::state(&socket), socket))
        .filter(|(state, _)| *state != LockState::Unknown)
        .collect()
}

/// Whether the session jar at `socket` goes by `name`: its shown name or
/// its address.
pub fn goes_by(socket: &Path, name: &str) -> bool {
    shown_name(socket).as_deref() == Some(name)
        || socket
            .file_stem()
            .is_some_and(|stem| stem == OsStr::new(name))
}

/// Whether the program of the jar at `socket` has ended, on evidence: the
/// jar holds its exit, or no process runs as the pid it names. The jar is
/// asked on each side of the read of that pid's start: it keeps the exit
/// only once it has reaped the program, and only then can the pid be
/// another process's. `None` when the jar doesn't answer the first time.
fn program_ended(socket: &Path) -> Option<bool> {
    ended_by(|| place::describe(socket).ok(), crate::proc_group::start_of)
}

/// [`program_ended`], the jar's answer read by `describe` (`None` when it
/// doesn't answer) and a process's start by `start_of`.
pub(super) fn ended_by(
    describe: impl Fn() -> Option<Vec<(String, String)>>,
    start_of: impl Fn(u32) -> crate::proc_group::Start,
) -> Option<bool> {
    let exit = |fields: &[(String, String)]| fields.iter().any(|(k, _)| k == "exit");
    let before = describe()?;
    if exit(&before) {
        return Some(true);
    }
    let gone = before
        .iter()
        .find(|(k, _)| k == "program_pid")
        .and_then(|(_, v)| v.parse::<u32>().ok())
        .filter(|pid| *pid != 0)
        .is_some_and(|pid| start_of(pid) == crate::proc_group::Start::Gone);
    Some(gone || describe().is_some_and(|after| exit(&after)))
}
