//! What a spyc started after the save on disk was made, and crashed before it
//! could save (#2541, #2539). `^a R` gives a tab a new id and a new jar, so
//! the save names the program the restart ended, and restored as saved, the
//! tab would start beside the one that runs. Each start is marked before its
//! program can run (`pane::jar::start_mark`), and a saved session is read
//! with the marks: a tab restarted since is the restarted one, and one saved
//! as it started names the program that start began.

use crate::pane::jar::start_mark::{Start, mid_start};
use crate::state::sessions::{Manifest, SavedProgramState, SavedTab};

/// `manifest` with each tab `starts` says was started since it was saved
/// named as that start left it.
pub(super) fn follow(manifest: &mut Manifest, starts: &[Start]) {
    let closed = manifest.closed_projects.iter_mut().map(|c| &mut c.project);
    for tab in (manifest.projects.iter_mut().chain(closed)).flat_map(|p| &mut p.tabs) {
        if let Some(start) = since(tab, starts) {
            name(tab, start);
        }
    }
}

/// The start in `tab`'s place that its save doesn't name: its last restart,
/// the start that save caught going, once it had started something, or one
/// told to end whose program it doesn't name.
fn since<'a>(tab: &SavedTab, starts: &'a [Start]) -> Option<&'a Start> {
    if tab.pane_id.is_empty() {
        return None;
    }
    let restarts = || (starts.iter()).filter(|s| s.replaces.contains(&tab.pane_id));
    // One a later restart replaced, its mark not yet gone, isn't the last.
    let last = restarts().find(|s| !restarts().any(|later| later.replaces.contains(&s.tab)));
    last.or_else(|| {
        (starts.iter())
            .find(|s| s.tab == tab.pane_id)
            .filter(|s| mid_start(tab) || (s.told && tab.jar_program.is_none()))
            .filter(|s| s.jar.is_some() || s.program.is_some() || s.asked())
    })
}

/// `tab` as a save made once `start` had got so far would have it.
fn name(tab: &mut SavedTab, start: &Start) {
    let was = tab.jar_socket.take();
    tab.jar_socket = (start.socket.clone()).or_else(|| {
        // The mark couldn't write the path: beside the jar the tab had.
        start.jar?;
        let name = crate::pane::jar::place::short_name(&start.tab);
        Some(was?.with_file_name(format!("{name}.sock")))
    });
    tab.pane_id.clone_from(&start.tab);
    tab.jar_process = start.jar;
    tab.jar_program = start.program;
    tab.program_state = match start.program {
        _ if start.told => SavedProgramState::ToldToEnd,
        Some(_) => SavedProgramState::Running,
        // It began once the program before it was found ended.
        None if start.ran_nothing() => SavedProgramState::Ended,
        None => SavedProgramState::Starting,
    };
    tab.unopened = false;
    tab.copy_of = None;
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;
    use crate::state::sessions::{JarProcess, parse_manifest};

    /// A session whose one tab was saved as `tab`, in `state`.
    fn session(tab: serde_json::Value) -> Manifest {
        let mut saved = serde_json::json!({"command": "cat", "label": "cat", "cwd": "/w"});
        (saved.as_object_mut().unwrap()).extend(tab.as_object().unwrap().clone());
        parse_manifest(serde_json::json!({
            "id": 7, "epoch_secs": 100, "saved_at": "then", "cwd": "/w", "tabs": [saved],
            "active_tab": 0, "pane_height_pct": 45, "pane_focused": true,
        }))
        .expect("a session")
    }

    fn process(pid: u32) -> JarProcess {
        JarProcess {
            pid,
            started: 5,
            exact: crate::proc_group::Exact::NONE,
        }
    }

    fn start(tab: &str, replaces: &[&str], program: Option<u32>) -> Start {
        Start {
            tab: tab.into(),
            replaces: replaces.iter().map(ToString::to_string).collect(),
            socket: Some(format!("/j/{tab}.sock").into()),
            jar: program.map(|pid| process(pid + 1)),
            program: program.map(process),
            unasked: false,
            told: false,
        }
    }

    /// The tab `tab` as read with `starts`: its id, jar, program and state.
    fn read(
        tab: serde_json::Value,
        starts: &[Start],
    ) -> (String, Option<String>, Option<u32>, SavedProgramState) {
        let mut session = session(tab);
        follow(&mut session, starts);
        let tab = session.projects[0].tabs.remove(0);
        let jar = tab.jar_socket.map(|s| s.display().to_string());
        let program = tab.jar_program.map(|p| p.pid);
        (tab.pane_id, jar, program, tab.program_state)
    }

    fn ran(id: &str) -> serde_json::Value {
        serde_json::json!({
            "pane_id": id, "jar_socket": format!("/j/{id}.sock"), "program_state": "running",
            "jar_program": {"pid": 10, "started": 5},
        })
    }

    /// #2541: a tab restarted since its save is read as the restarted tab, the
    /// last of several restarts, however its marks are listed.
    #[test]
    fn a_tab_restarted_since_its_save_is_read_as_its_last_restart() {
        let last = (
            "c".to_string(),
            Some("/j/c.sock".to_string()),
            Some(30),
            SavedProgramState::Running,
        );
        let mut starts = vec![
            start("b", &["a"], Some(20)),
            start("c", &["a", "b"], Some(30)),
        ];
        assert_eq!(read(ran("a"), &starts), last);
        starts.reverse();
        assert_eq!(read(ran("a"), &starts), last);
        assert_eq!(read(ran("b"), &starts), last);
    }

    /// One whose program nothing named yet is a tab still starting: nothing
    /// says what it ran.
    #[test]
    fn a_restart_with_no_program_named_yet_reads_as_starting() {
        assert_eq!(
            read(ran("a"), &[start("b", &["a"], None)]),
            (
                "b".to_string(),
                Some("/j/b.sock".to_string()),
                None,
                SavedProgramState::Starting,
            )
        );
    }

    /// One whose jar went before any spyc asked it for its program ran
    /// nothing, and its tab can start again. While that jar runs, or once a
    /// spyc has asked it, nothing says so.
    #[test]
    fn a_restart_whose_jar_was_never_asked_reads_as_ended() {
        let here = crate::pane::jar::process_of(std::process::id());
        let gone = Some(crate::pane::jar::test_dir::gone_jar());
        let state = |jar, unasked| {
            let restarted = Start {
                jar,
                unasked,
                ..start("b", &["a"], None)
            };
            let (tab, _, program, state) = read(ran("a"), &[restarted]);
            assert_eq!((tab.as_str(), program), ("b", None));
            state
        };
        assert!(here.is_some(), "premise: this test's own start is read");
        assert_eq!(
            [state(gone, true), state(here, true), state(gone, false)],
            [
                SavedProgramState::Ended,
                SavedProgramState::Starting,
                SavedProgramState::Starting,
            ],
            "(never asked and gone, still running, asked and gone)"
        );
    }

    /// #2539: a tab saved as it started is read with the program its start
    /// named. One saved running keeps what its save says: another tab's
    /// start, or its own, says no more.
    #[test]
    fn a_tab_saved_starting_is_read_with_the_program_its_start_named() {
        let starts = [start("a", &[], Some(20)), start("z", &["y"], Some(40))];
        let starting = serde_json::json!({
            "pane_id": "a", "jar_socket": "/j/a.sock", "program_state": "starting",
        });
        assert_eq!(
            read(starting, &starts),
            (
                "a".to_string(),
                Some("/j/a.sock".to_string()),
                Some(20),
                SavedProgramState::Running,
            )
        );
        assert_eq!(read(ran("a"), &starts).2, Some(10));
        let unnamed = serde_json::json!({"jar_socket": "/j/x.sock"});
        let nameless = start("b", &[""], Some(20));
        assert_eq!(read(unnamed, &[nameless]).2, None, "a tab with no id");
    }

    /// #2050: a start that failed, its jar told to end, reads so, whichever of
    /// its save and its mark names the program, and whether it was a restart.
    #[test]
    fn a_failed_start_reads_as_told_to_end() {
        let told = |id: &str, replaces: &[&str], program| Start {
            told: true,
            ..start(id, replaces, program)
        };
        let nameless = serde_json::json!({
            "pane_id": "a", "jar_socket": "/j/a.sock", "program_state": "told_to_end",
        });
        let starting = serde_json::json!({
            "pane_id": "a", "jar_socket": "/j/a.sock", "program_state": "starting",
        });
        for (saved, start, id, program) in [
            (nameless, told("a", &[], Some(20)), "a", Some(20)),
            (starting.clone(), told("a", &[], Some(20)), "a", Some(20)),
            (starting, told("a", &[], None), "a", None),
            (ran("a"), told("b", &["a"], Some(20)), "b", Some(20)),
        ] {
            let (tab, _, ran, state) = read(saved, &[start]);
            assert_eq!(
                (tab.as_str(), ran, state),
                (id, program, SavedProgramState::ToldToEnd)
            );
        }
        assert_eq!(
            read(ran("a"), &[told("a", &[], Some(20))]).2,
            Some(10),
            "a save that names a program"
        );
    }

    /// A start whose jar was asked for its program, and that couldn't name the
    /// jar in its mark, may have begun one: read off the disk, a tab saved as it
    /// started names no program, whichever its save names. So is a tab it
    /// restarted. One no jar was asked for began nothing.
    #[test]
    fn a_start_asked_with_no_jar_named_leaves_no_program_to_go_by() {
        let read = |tab: &serde_json::Value, unasked: bool, socket: Option<&str>| {
            let tmp = tempfile::tempdir().unwrap();
            let write = |path: &str, said: &serde_json::Value| {
                let path = tmp.path().join(path);
                crate::state::private::make_dir(path.parent().unwrap()).unwrap();
                crate::state::private::write(&path, said.to_string().as_bytes()).unwrap();
            };
            let saved = serde_json::to_value(session(tab.clone())).unwrap();
            write("sessions/7.json", &saved);
            let start = Start {
                socket: socket.map(Into::into),
                unasked,
                ..start("b", &["a"], None)
            };
            let mark = serde_json::json!({"pid": 1, "started": 5, "start": start});
            write("jar-tokens/.0123456789abcdef.starting", &mark);
            let read = crate::state::sessions::load_manifests_in(&tmp.path().join("sessions"));
            let tab = &read[0].projects[0].tabs[0];
            (tab.program_state, tab.jar_program.map(|p| p.pid))
        };
        let mut caught = ran("b");
        caught["program_state"] = "starting".into();
        let nothing_named = (SavedProgramState::Starting, None);
        let jar = Some("/j/b.sock");
        assert_eq!(read(&caught, false, jar), nothing_named, "caught starting");
        assert_eq!(read(&ran("a"), false, jar), nothing_named, "restarted");
        assert_eq!(
            read(&caught, true, jar),
            (SavedProgramState::Starting, Some(10)),
            "never asked"
        );
        assert_eq!(
            read(&ran("a"), false, None),
            (SavedProgramState::Running, Some(10)),
            "a restart with no jar, crashed before its program"
        );
    }

    /// A jar whose path the mark couldn't write is beside the one it replaced.
    #[test]
    fn a_jar_whose_path_isnt_text_is_beside_the_one_before() {
        let unwritten = Start {
            socket: None,
            ..start("b", &["a"], Some(20))
        };
        let name = crate::pane::jar::place::short_name("b");
        assert_eq!(
            read(ran("a"), &[unwritten]).1,
            Some(
                Path::new("/j")
                    .join(format!("{name}.sock"))
                    .display()
                    .to_string()
            )
        );
    }

    /// Read off the disk: the saved session's tab is the restarted one, for
    /// every reader of the sessions, and the sweep spares both jars.
    #[test]
    fn a_saved_session_is_read_with_the_marks_beside_it() {
        let tmp = tempfile::tempdir().unwrap();
        let (sessions, marks) = (tmp.path().join("sessions"), tmp.path().join("jar-tokens"));
        let write = |path: &Path, said: &serde_json::Value| {
            crate::state::private::make_dir(path.parent().unwrap()).unwrap();
            crate::state::private::write(path, said.to_string().as_bytes()).unwrap();
        };
        let saved = serde_json::to_value(session(ran("a"))).unwrap();
        write(&sessions.join("7.json"), &saved);
        let mark = serde_json::json!({
            "pid": 1, "started": 5, "start": start("b", &["a"], Some(20)),
        });
        write(&marks.join(".0123456789abcdef.starting"), &mark);
        let read = crate::state::sessions::load_manifests_in(&sessions);
        assert_eq!(read[0].projects[0].tabs[0].pane_id, "b");
        let named = crate::state::sessions::jar_sockets_named_in(&sessions).unwrap();
        let both = ["/j/a.sock", "/j/b.sock"].map(std::path::PathBuf::from);
        assert_eq!(named.into_iter().collect::<Vec<_>>(), both);
    }

    /// SPYC-TRAP `restart-read-with-marks`: the save that names the restarted
    /// tab lands, and takes its mark, as another spyc has just read the save
    /// before it. The marks were read first, so the tab is the restarted one.
    #[test]
    fn a_save_that_lands_mid_read_doesnt_bring_the_ended_program_back() {
        let tmp = tempfile::tempdir().unwrap();
        let (sessions, marks) = (tmp.path().join("sessions"), tmp.path().join("jar-tokens"));
        for dir in [&sessions, &marks] {
            crate::state::private::make_dir(dir).unwrap();
        }
        let write = |path: &Path, said: &serde_json::Value| {
            crate::state::private::write(path, said.to_string().as_bytes()).unwrap();
        };
        let file = sessions.join("7.json");
        let mark = marks.join(".0123456789abcdef.starting");
        write(&file, &serde_json::to_value(session(ran("a"))).unwrap());
        write(
            &mark,
            &serde_json::json!({"pid": 1, "started": 5, "start": start("b", &["a"], Some(20))}),
        );
        let gone = mark.clone();
        crate::state::sessions::mid_read::after_read_for_test(move || {
            write(&file, &serde_json::to_value(session(ran("b"))).unwrap());
            std::fs::remove_file(gone).unwrap();
        });
        let read = crate::state::sessions::load_manifests_in(&sessions);
        assert!(!mark.exists(), "premise: the save landed mid-read");
        assert_eq!(read[0].projects[0].tabs[0].pane_id, "b");
    }

    /// A closed project's tab restarted since the save is the restarted one
    /// too: reopened, the project takes its program back and starts none.
    #[test]
    fn a_closed_projects_tab_is_read_as_its_last_restart() {
        let mut session = session(ran("a"));
        let project = session.projects.remove(0);
        session
            .closed_projects
            .push(crate::state::sessions::ClosedProject {
                closed_secs: 100,
                project,
            });
        follow(&mut session, &[start("b", &["a"], Some(20))]);
        let tab = &session.closed_projects[0].project.tabs[0];
        assert_eq!(
            (tab.pane_id.as_str(), tab.jar_program.map(|p| p.pid)),
            ("b", Some(20))
        );
    }
}
