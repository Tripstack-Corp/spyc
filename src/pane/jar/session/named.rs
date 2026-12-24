//! The session jars going by a name, by their address or the name kept for
//! it: whether one holds its lock (#1352), and whether one runs a spyc a
//! handover can give its session to (#2037).

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use super::super::place;
use super::shown_name;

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

/// Whether a session jar in `sessions` going by `name`, by its address or
/// its name file, other than this spyc's own at `own`, holds its lock: read
/// without asking any jar (#1352). This spyc's own holds this spyc, and says
/// nothing of another. Nothing is read in a directory this user can't trust.
pub fn held_named(sessions: &Path, name: &str, own: Option<&Path>) -> bool {
    locks_named(sessions, name, own)
        .iter()
        .any(|(state, _)| *state == spyc_jar::lock::LockState::Held)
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

/// Whether the program of the session jar at `socket`, a spyc, has ended, on
/// evidence: the jar holds its exit, or no spyc runs as the pid it names. The
/// jar is asked on each side of the read of that pid's start: it keeps the
/// exit only once it has reaped the program, and only then can the pid be
/// another process's. `None` when the jar doesn't answer the first time.
pub fn program_ended(socket: &Path) -> Option<bool> {
    ended_by(
        || place::describe(socket).ok(),
        crate::proc_group::start_of_spyc,
    )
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fork_lock::Fork as _;

    /// #1744: a FIFO with no writer where a session's name is kept, under
    /// spyc's state or beside its socket, and where its jar's lock is. The
    /// check a launch makes of a session's name reads all three and answers:
    /// the session goes by its address, and no jar holds it.
    #[test]
    fn a_fifo_at_a_sessions_name_file_or_lock_never_holds_up_a_launchs_name_check() {
        use std::os::unix::fs::{DirBuilderExt as _, PermissionsExt as _};
        let tmp = tempfile::tempdir().unwrap();
        std::fs::set_permissions(tmp.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        let state = tmp.path().join("state");
        let sessions = tmp.path().join("s");
        for dir in [&state, &state.join("session-names"), &sessions] {
            std::fs::DirBuilder::new().mode(0o700).create(dir).unwrap();
        }
        place::trusted_dir(&sessions).expect("premise: a lock there is read");
        let socket = sessions.join("a1b2.sock");
        let kept = crate::state::with_state_root(&state, || super::super::name_path(&socket))
            .expect("the state directory keeps the name");
        for fifo in [
            &kept,
            &super::super::name_file(&socket),
            &spyc_jar::lock::path(&socket),
        ] {
            let made = std::process::Command::new("mkfifo")
                .arg(fifo)
                .fork_status()
                .expect("run mkfifo");
            assert!(made.success(), "premise: a FIFO at {}", fifo.display());
        }

        let (tx, answers) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            crate::state::with_state_root(&state, || {
                let _ = tx.send(format!("goes by {:?}", shown_name(&socket)));
                let held = held_named(&sessions, "a1b2", None);
                let _ = tx.send(format!("held: {held}"));
            });
        });
        let mut said = Vec::new();
        crate::patience::until_seen(
            "a session's name and lock read past the FIFOs there",
            std::time::Duration::from_millis(10),
            || {
                said.extend(answers.try_iter());
                said.len() == 2
            },
            || "the check waits at a FIFO".to_string(),
        );
        assert_eq!(said, ["goes by Some(\"a1b2\")", "held: false"]);
    }
}
