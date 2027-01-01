//! What `spyc attach` says to do when no session runs that it could attach
//! to and none has programs still running (#2286): restore a saved session,
//! or start one.

use std::path::Path;

use super::super::place::{SocketState, describe, socket_state};
use super::{jar_said, left_running, restore_hint, runs_on};
use crate::pane::jar::{Owned, owned};
use crate::state::sessions::Manifest;

/// What `spyc attach` says once the session `name` is over: that `spyc -r`
/// brings back what its tabs still run. A tab another live spyc has says
/// nothing, nor does a session another takes just now or has taken (`:attach
/// project`, `:attach tab`), whose jars have no owner for a moment and whose
/// file goes last: `spyc -r` would bring back neither. `spyc shutdown` counts
/// both (`ended_hint`), as the spyc a `^d` left may hold them (#2583).
pub(super) fn left_hint(name: &str) -> Option<String> {
    let another_has = |m: &Manifest| m.running() || m.taken_by_another();
    restore_hint(&left_running(
        &crate::state::sessions::load_manifests(),
        name,
        another_has,
        |jar| jar_said(jar).filter(|_| !matches!(owned(jar), Owned::ByAnother(_))),
    ))
}

/// What `spyc attach` or `spyc shutdown` (`subcommand`) says of the running
/// session `name` with no token kept for its jar. A spyc deletes its token as
/// it quits, before it ends, so a session seen in between is one that quits,
/// which nothing here tells from one whose token was deleted otherwise: that
/// one's spyc, `pid`, answers neither command, and ended by a signal leaves
/// its tabs to `spyc -r` (#2542).
pub fn no_token(subcommand: &str, name: &str, pid: Option<i32>) -> String {
    let deleted = pid.map_or_else(String::new, |pid| {
        format!(
            "; if its token was deleted, `kill {pid}` ends its spyc, and `spyc -r` then brings \
             the session back"
        )
    });
    format!(
        "{name} is quitting, or its token was deleted, so `spyc {subcommand}` can't reach it: if \
         it was quitting, `spyc {subcommand} {name}` again in a moment says what became of \
         it{deleted}"
    )
}

/// The way on for the saved session `asked` for by name, when there is one
/// here: `spyc -r`, or, while a spyc has it open, that terminal. None for one
/// whose own jar may still hold its name, which nothing here can judge.
/// `restorable` is the `attach` module's, of one session.
pub(super) fn of_asked(
    manifests: &[Manifest],
    asked: &str,
    restorable: impl Fn(&[Manifest]) -> Vec<String>,
) -> Option<String> {
    let mine: Vec<Manifest> = (manifests.iter())
        .filter(|m| named(m, asked) && !m.saved_elsewhere())
        .cloned()
        .collect();
    let first = mine.first()?;
    if let Some(hint) = super::restore_hint(&restorable(&mine)) {
        return Some(hint);
    }
    if let Some(ended) = to_restore(&mine, None) {
        return Some(said(Some(&ended)));
    }
    super::plain::open_in_a_terminal(first).then(|| is_open(first))
}

/// That `session` is open in a terminal, and what takes it from there: `-d`,
/// unless its spyc is one that can't be asked.
fn is_open(session: &Manifest) -> String {
    let name = spyc_jar::clean::shown_name(&session.name);
    if let Some(pid) = session.pid.filter(|pid| crate::mcp::is_older(*pid)) {
        return super::plain::why_kept(&crate::mcp::Kept::Older, &name, pid);
    }
    format!(
        "{name} is open in another terminal, or one whose link hangs: `spyc attach -d {name}` \
         takes it from there, as detaching there does"
    )
}

/// With no session `asked` for, the newest of `manifests` open in a terminal,
/// and what takes it from there.
pub(super) fn open_hint(manifests: &[Manifest], asked: Option<&str>) -> Option<String> {
    let open = |m: &&Manifest| !m.saved_elsewhere() && super::plain::open_in_a_terminal(m);
    let one = manifests.iter().filter(|_| asked.is_none()).find(open)?;
    Some(is_open(one))
}

/// That the session `name` is attached in another terminal, and what takes it
/// from there.
pub(super) fn is_attached(name: &str) -> String {
    format!(
        "{name} is attached in another terminal, or one whose link hangs: `spyc attach -d {name}` \
         takes it from there. If it was detached there just now, `spyc attach {name}` again in a \
         moment"
    )
}

/// That each of the sessions `names` is in another terminal, and what takes one
/// from there.
pub(super) fn all_attached(names: &[String]) -> String {
    format!(
        "each session is attached in another terminal, or one whose link hangs: `spyc attach -d \
         NAME` takes one from there, NAME being one of {}",
        names.join(", ")
    )
}

/// What `spyc attach` says as it takes another session: that those `names` are
/// open in other terminals, and what takes one from there. A name no shell
/// takes as it is shown, one cut or not as `:name` spells it, has no command.
pub(super) fn open_elsewhere(names: &[String]) -> Option<String> {
    let pasted = |name: &str| {
        crate::state::session_names::normalize(name).as_deref() == Some(name)
            && spyc_jar::clean::shown_name(name) == name
    };
    let names: Vec<(String, bool)> = (names.iter())
        .map(|name| (spyc_jar::clean::shown_name(name), pasted(name)))
        .collect();
    Some(match names.as_slice() {
        [] => return None,
        [(one, true)] => {
            format!("{one} is open in another terminal: `spyc attach -d {one}` takes it")
        }
        [(one, false)] => format!("{one} is open in another terminal"),
        [most @ .., last] => format!(
            "{} and {} are open in other terminals: `spyc attach -d NAME` takes one",
            most.iter()
                .map(|(name, _)| name.as_str())
                .collect::<Vec<_>>()
                .join(", "),
            last.0
        ),
    })
}

/// Whether `manifest` is the session `asked` for, as typed or as `:name`
/// spells it.
pub(super) fn named(manifest: &Manifest, asked: &str) -> bool {
    manifest.name == asked
        || crate::state::session_names::normalize(asked).is_some_and(|s| s == manifest.name)
}

/// Why the attach to the session `name` ended, `e`: its jar refused a second
/// owner when another terminal attached as this one connected (#2617).
pub(super) fn or_lost(name: &str, e: anyhow::Error) -> anyhow::Error {
    use spyc_jar::{client::Refusal, proto::reason};
    if (e.downcast_ref::<Refusal>()).is_none_or(|r| r.reason != reason::OWNER_PRESENT) {
        return e;
    }
    anyhow::anyhow!(
        "another terminal attached to {name} meanwhile; `spyc attach -d {name}` takes it from there"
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
        None => {
            "`spyc` starts one, and `^d` twice in it leaves it running for `spyc attach`".to_owned()
        }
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
    let restored = |m: &&Manifest| {
        let tabs =
            (m.projects.iter().flat_map(|p| &p.tabs)).filter_map(|t| t.jar_socket.as_deref());
        let tasks = m.tasks.iter().map(|t| t.jar_socket.as_path());
        !running(m) && !tabs.chain(tasks).any(&may_run)
    };
    manifests
        .iter()
        .filter(|m| asked.is_some_and(|asked| named(m, asked)))
        .find(restored)
        .or_else(|| manifests.iter().find(restored))
        .map(|m| m.name.clone())
}

/// Whether the jar at `socket` may still run its program: no evidence says
/// that it has gone (`place::socket_state`), or that it holds its program's
/// exit.
pub(super) fn may_run(socket: &Path) -> bool {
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

    /// `^d` asks for a second press (#2866), so where it is named it is twice, and
    /// a spyc of any version is told of in words that count no press.
    #[test]
    fn the_way_to_detach_is_one_that_works() {
        let new = said(None);
        assert!(new.contains("`^d` twice in it leaves it running"), "{new}");
        let open = is_open(&saved("ANISE"));
        assert!(
            open.ends_with("takes it from there, as detaching there does"),
            "{open}"
        );
    }

    /// The command is one a shell takes as it stands, so a name it would change
    /// or that is cut to be shown is said without it.
    #[test]
    fn a_session_open_elsewhere_has_a_command_only_when_it_can_be_pasted() {
        let said = |name: &str| open_elsewhere(&[name.to_owned()]).unwrap();
        assert!(said("SAGE_2").ends_with(": `spyc attach -d SAGE_2` takes it"));
        let long = "SAGE_".repeat(14) + "SAGE";
        for name in [&long, "SA GE", "SAGE'S", "SA\u{1b}[2JGE", "$(SAGE)", "-d"] {
            let said = said(name);
            assert!(said.ends_with(" is open in another terminal"), "{said}");
            assert!(!said.contains('\u{1b}'), "{said:?}");
        }
    }

    /// #2542: a session saved on another machine isn't this one's to restore,
    /// nor said to be open here.
    #[test]
    fn a_session_saved_on_another_machine_isnt_named_to_restore() {
        let tmp = tempfile::tempdir().unwrap();
        crate::state::with_state_root(tmp.path(), || {
            crate::state::sessions::elsewhere::save(1, "ELSEWHERE_TEST", tmp.path());
            let saved = crate::state::sessions::load_manifests();
            assert_eq!(saved.len(), 1, "premise: it is read");
            for asked in [None, Some("ELSEWHERE_TEST")] {
                assert_eq!(to_restore(&saved, asked), None, "{asked:?}");
            }
            let way_on = of_asked(&saved, "ELSEWHERE_TEST", |_| Vec::new());
            assert_eq!(way_on, None);
        });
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
