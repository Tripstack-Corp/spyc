//! What `spyc attach` says to do when no session runs that it could attach
//! to and none has programs still running (#2286): restore a saved session,
//! or start one.

use std::path::Path;

use super::super::place::{SocketState, describe, socket_state};
use super::runs_on;
use crate::state::sessions::Manifest;

/// What `spyc attach` says of the running session `name` with no token kept
/// for its jar. A spyc deletes its token as it quits, before it ends, so a
/// session seen in between is one that quits, which nothing here tells from
/// one whose token was deleted otherwise.
pub(super) fn no_token(name: &str) -> String {
    format!(
        "{name} is quitting, or its token was deleted, so this terminal can't attach to it: if \
         it was quitting, `spyc attach` again in a moment says what to do"
    )
}

/// Why the attach to the session `name` ended, `e`: its jar refused a second
/// owner when another terminal attached as this one connected (#2617).
pub(super) fn or_lost(name: &str, e: anyhow::Error) -> anyhow::Error {
    use spyc_jar::{client::Refusal, proto::reason};
    if (e.downcast_ref::<Refusal>()).is_none_or(|r| r.reason != reason::OWNER_PRESENT) {
        return e;
    }
    anyhow::anyhow!(
        "another terminal attached to {name} meanwhile; `spyc attach {name}` takes it over"
    )
}

/// The way on from there, `restored` the saved session [`to_restore`] found.
/// Its programs start again only as needed: a tab keeps a program that still
/// runs, and what one that ended left in its jar.
pub(super) fn said(restored: Option<&str>) -> String {
    match restored {
        Some(name) => {
            let which = if name.is_empty() {
                "the last saved session".to_owned()
            } else {
                format!("the saved session {}", spyc_jar::clean::shown_name(name))
            };
            format!(
                "`spyc -r` restores {which}, starting its tabs' programs again as needed, and \
                 `spyc` starts a new one"
            )
        }
        None => "`spyc` starts one, and `^d` in it leaves it running for `spyc attach`".to_owned(),
    }
}

/// The saved session to name for `spyc -r`: of `manifests`, newest first, the
/// one saved as `asked` when there is one, else the newest (one unnamed is
/// empty). One a spyc runs, or may run on another machine, is none, nor is
/// one with a jar there whose program may still run ([`may_run`]), which
/// `spyc -r` might not reach.
pub(super) fn to_restore(manifests: &[Manifest], asked: Option<&str>) -> Option<String> {
    to_restore_by(manifests, asked, Manifest::running, may_run)
}

/// [`to_restore`], a session run by a spyc as `running` says and a jar's
/// program as `may_run` does.
fn to_restore_by(
    manifests: &[Manifest],
    asked: Option<&str>,
    running: impl Fn(&Manifest) -> bool,
    may_run: impl Fn(&Path) -> bool,
) -> Option<String> {
    let spelled = asked.and_then(crate::state::session_names::normalize);
    let named = |m: &&Manifest| Some(m.name.as_str()) == asked || Some(&m.name) == spelled.as_ref();
    let restored = |m: &&Manifest| {
        let tabs =
            (m.projects.iter().flat_map(|p| &p.tabs)).filter_map(|t| t.jar_socket.as_deref());
        let tasks = m.tasks.iter().map(|t| t.jar_socket.as_path());
        !running(m) && !tabs.chain(tasks).any(&may_run)
    };
    manifests
        .iter()
        .filter(named)
        .find(restored)
        .or_else(|| manifests.iter().find(restored))
        .map(|m| m.name.clone())
}

/// Whether the jar at `socket` may still run its program: no evidence says
/// that it has gone (`place::socket_state`), or that it holds its program's
/// exit.
fn may_run(socket: &Path) -> bool {
    match socket_state(socket) {
        SocketState::Stale | SocketState::Missing => false,
        SocketState::Live | SocketState::Unknown => {
            describe(socket).map_or(true, |fields| runs_on(&fields))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A saved session `name` with one task, its jar at `/jars/<name>.sock`.
    fn saved(name: &str) -> Manifest {
        let mut m = Manifest::one_project(1, 0, name, "/tmp", Vec::new());
        m.tasks.push(crate::state::sessions::SavedTask {
            title: "t".into(),
            cmd_display: "t".into(),
            jar_socket: format!("/jars/{name}.sock").into(),
        });
        m
    }

    /// #2286: the newest saved session with nothing seen to run is named, or
    /// the one asked for by its name; one a spyc runs, or whose program may
    /// still run, isn't.
    #[test]
    fn the_session_to_restore_is_the_one_asked_for_or_the_newest_that_ended() {
        let manifests = [saved("ANISE"), saved("CLOVE"), saved("GENERAL_WORK")];
        let pick = |asked: Option<&str>, run: &str, jar: &str| {
            to_restore_by(
                &manifests,
                asked,
                |m| m.name == run,
                |s| s == Path::new(&format!("/jars/{jar}.sock")),
            )
        };
        let some = |name: &str| Some(name.to_owned());
        assert_eq!(pick(None, "", ""), some("ANISE"));
        assert_eq!(pick(None, "ANISE", ""), some("CLOVE"), "a spyc runs it");
        assert_eq!(
            pick(None, "", "ANISE"),
            some("CLOVE"),
            "its program may run"
        );
        assert_eq!(pick(Some("CLOVE"), "", ""), some("CLOVE"));
        assert_eq!(pick(Some("general work"), "", ""), some("GENERAL_WORK"));
        assert_eq!(pick(Some("CLOVE"), "CLOVE", ""), some("ANISE"));
        assert_eq!(
            pick(Some("SAGE"), "", ""),
            some("ANISE"),
            "none by that name"
        );
        assert_eq!(to_restore_by(&[], None, |_| false, |_| false), None);
    }

    /// A jar that can't be told from a gone one, and doesn't answer, may still
    /// run its program; one whose lock is free, or with nothing there, doesn't.
    #[test]
    fn a_jar_that_doesnt_answer_may_run_its_program() {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("j.sock");
        assert!(!may_run(&socket), "nothing is there");
        spyc_jar::dead_socket::dead_socket(&socket);
        assert_eq!(socket_state(&socket), SocketState::Unknown, "premise");
        assert!(may_run(&socket), "no answer was taken for a jar gone");
        std::fs::write(spyc_jar::lock::path(&socket), b"").unwrap();
        assert_eq!(socket_state(&socket), SocketState::Stale, "premise");
        assert!(!may_run(&socket), "its lock is free");
    }

    /// A name off disk is shown cleaned, and an unnamed session as the last
    /// saved.
    #[test]
    fn the_way_on_cleans_a_name_and_says_an_unnamed_session() {
        let odd = said(Some("AN\u{1b}[2JISE"));
        assert!(
            !odd.contains('\u{1b}') && odd.contains("`spyc -r`"),
            "{odd:?}"
        );
        assert!(said(Some("")).contains("the last saved session,"));
        assert!(!said(None).contains("spyc -r"));
    }
}
