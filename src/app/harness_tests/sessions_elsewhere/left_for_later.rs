//! #1882: a restore that leaves something of its session for a later one, a
//! project whose directory has gone or a jar that doesn't answer, takes only
//! a copy, so it keeps no claim on the session: a later `spyc -r` can take
//! the rest while the copy runs. The claim goes only once the copy is saved,
//! which tells that restore what the copy has.

use super::*;

/// The id the restoring spyc saves its own session under.
const COPY: u64 = 77;

/// Session 1, its spyc gone: a project that opens and, when `away`, one
/// whose directory has gone. Restored in the spyc this returns, which can't
/// save its own session when `unsaved`.
fn restored_here(tmp: &TestDir, dir: &std::path::Path, away: bool, unsaved: bool) -> App {
    let tabs = vec![elsewhere::plain_tab("cat", crate_root())];
    let path = elsewhere::save_here(1, "LEFT_FOR_LATER", crate_root(), tabs);
    if away {
        add_a_project_away(&path, &dir.join("away"));
    }
    if unsaved {
        // The copy's file can't replace a directory that isn't empty.
        let blocked = path.with_file_name(format!("{COPY}.json"));
        std::fs::create_dir_all(blocked.join("in-the-way")).expect("block the copy's file");
    }
    let session = (crate::state::sessions::load_manifests().into_iter())
        .find(|m| m.id == 1)
        .expect("premise: `-r` reads the session");
    let mut app = App::test_app_in_jars(dir.to_path_buf(), tmp);
    app.state.session_id = Some(COPY);
    let _ = app.restore_session(&session);
    app.land_starting_tabs();
    assert!(restored(&app), "premise: the session was restored");
    app
}

/// Add to the session at `path` a second project, at `away`.
fn add_a_project_away(path: &std::path::Path, away: &std::path::Path) {
    let text = std::fs::read(path).expect("read the session");
    let mut json: serde_json::Value = serde_json::from_slice(&text).expect("a manifest is JSON");
    let first = json["projects"][0].to_string();
    let here = crate_root().display().to_string();
    let moved = first.replace(&here, &away.display().to_string());
    let mut second: serde_json::Value = serde_json::from_str(&moved).expect("JSON");
    second["id"] = uuid::Uuid::now_v7().to_string().into();
    let projects = json["projects"].as_array_mut().expect("projects");
    projects.push(second);
    std::fs::write(path, serde_json::to_vec(&json).expect("JSON")).expect("save the session");
}

/// Whether the restoring spyc's own session is saved.
fn copy_saved() -> bool {
    (crate::state::sessions::load_manifests().iter()).any(|m| m.id == COPY)
}

fn in_a_home_with_jars(test: impl FnOnce(&TestDir, &std::path::Path)) {
    let tmp = short_dir();
    super::super::manifest_v2::in_temp_home_with_jars(tmp.path(), |_| {
        test(
            &tmp,
            &std::fs::canonicalize(tmp.path()).expect("canonical tempdir"),
        );
    });
}

fn in_a_home(test: impl FnOnce(&std::path::Path)) {
    in_a_home_with_jars(|_, dir| test(dir));
}

/// The restore opens one project of two: it is saved as a copy at once, and
/// claims nothing from then on.
#[test]
fn a_restore_that_leaves_a_project_gives_its_claim_up() {
    in_a_home_with_jars(|tmp, dir| {
        let app = restored_here(tmp, dir, true, false);
        let said = app.flash_text().unwrap_or_default().to_owned();
        assert_eq!(
            app.state.session_id,
            Some(COPY),
            "it took the file: {said:?}"
        );
        assert!(copy_saved(), "the copy isn't saved: {said:?}");
        assert_eq!(claims(), Vec::<String>::new(), "it kept its claim");
    });
}

/// While the copy isn't saved, no record says what it has, so the claim
/// stays: it alone keeps a restore that read the session earlier from
/// starting the same tabs again.
#[test]
fn a_restore_that_leaves_a_project_keeps_its_claim_while_its_copy_is_unsaved() {
    in_a_home_with_jars(|tmp, dir| {
        let _app = restored_here(tmp, dir, true, true);
        assert!(!copy_saved(), "premise: the copy couldn't be saved");
        assert_eq!(claims().len(), 1, "it gave its claim up: {:?}", claims());
    });
}

/// A restore that takes the whole session as its own keeps its claim, so one
/// that read it before this spyc's first save of it is refused.
#[test]
fn a_restore_that_takes_the_session_keeps_its_claim() {
    in_a_home_with_jars(|tmp, dir| {
        let app = restored_here(tmp, dir, false, false);
        assert_eq!(
            app.state.session_id,
            Some(1),
            "premise: it took the session"
        );
        assert_eq!(claims().len(), 1, "it gave its claim up: {:?}", claims());
    });
}

/// How many of session 1's two tabs a restore opens, one of them in a jar
/// that a running spyc's session names too, for a tab `theirs` changes. The
/// jar isn't there to be asked: it is still starting, or has ended.
fn tabs_opened_beside(theirs: impl FnOnce(&mut crate::state::sessions::SavedTab)) -> usize {
    let mut opened = 0;
    in_a_home_with_jars(|tmp, dir| {
        let socket = dir.join("a.sock");
        let jarred = elsewhere::tab("cat", crate_root(), "a-pane", &socket);
        let tabs = vec![jarred.clone(), elsewhere::plain_tab("cat", crate_root())];
        elsewhere::save_here(1, "LEFT_FOR_LATER", crate_root(), tabs);
        let mut their_tab = jarred;
        theirs(&mut their_tab);
        let path = elsewhere::save_here(2, "ITS_COPY", crate_root(), vec![their_tab]);
        let text = std::fs::read(&path).expect("read the copy");
        let mut json: serde_json::Value = serde_json::from_slice(&text).expect("JSON");
        let live = std::os::unix::process::parent_id();
        json["pid"] = live.into();
        json["process_started"] = super::super::manifest_v2::started_at(live).into();
        std::fs::write(&path, serde_json::to_vec(&json).expect("JSON")).expect("save the copy");
        let all = crate::state::sessions::load_manifests();
        let by_id = |id| {
            all.iter()
                .find(|m| m.id == id)
                .expect("premise: it is read")
        };
        assert!(by_id(2).running(), "premise: the copy's spyc runs");
        let mut app = App::test_app_in_jars(dir.to_path_buf(), tmp);
        let _ = app.restore_session(by_id(1));
        app.land_starting_tabs();
        assert!(restored(&app), "premise: the session was restored");
        opened = super::super::jar_start::tabs(&mut app).len();
    });
    opened
}

/// A jar still starting has no socket to say whose it is: the session of the
/// spyc that starts it says so.
#[test]
fn a_jar_a_running_spyc_starts_is_left_to_it() {
    use crate::state::sessions::SavedProgramState as State;
    for state in [State::Starting, State::StartingTold, State::Running] {
        let opened = tabs_opened_beside(|t| t.program_state = state);
        assert_eq!(opened, 1, "{state:?}: the restore opened the other's tab");
    }
}

/// A tab whose program ended there, or that the other spyc keeps unopened,
/// has no jar there: it comes back.
#[test]
fn a_tab_a_running_spyc_runs_no_more_comes_back() {
    use crate::state::sessions::SavedProgramState as State;
    let ended = tabs_opened_beside(|t| t.program_state = State::Ended);
    let unopened = tabs_opened_beside(|t| t.unopened = true);
    assert_eq!((ended, unopened), (2, 2), "a tab was left out");
}

/// The labels of the tabs session 1's record names once a restore has opened
/// its first project and left the other, whose directory has gone. Its tabs
/// are one with no jar, one whose jar has gone, one that a running spyc's
/// session names too, and, in the project left, `left`; the restoring spyc
/// can't save its own session when `unsaved`, and runs its tabs in jars only
/// with `jars`.
fn labels_left_in_the_record(unsaved: bool, jars: bool) -> Vec<String> {
    let mut left = Vec::new();
    in_a_home(|dir| {
        let jarred = |name: &str| {
            let socket = dir.join(format!("{name}.sock"));
            crate::state::sessions::SavedTab {
                label: name.into(),
                // Its end was seen, so it starts again with jars off too, as
                // a shell does.
                program_state: crate::state::sessions::SavedProgramState::Ended,
                ..elsewhere::tab("sh", crate_root(), &format!("{name}-pane"), &socket)
            }
        };
        let unjarred = crate::state::sessions::SavedTab {
            label: "unjarred".into(),
            ..elsewhere::plain_tab("cat", crate_root())
        };
        let tabs = vec![unjarred, jarred("mine"), jarred("theirs")];
        let path = elsewhere::save_here(1, "LEFT_FOR_LATER", crate_root(), tabs);
        add_a_project_away(&path, &dir.join("away"));
        edit_json(&path, |json| {
            let tab = serde_json::to_value(jarred("left")).expect("JSON");
            json["projects"][1]["tabs"] = serde_json::json!([tab]);
        });
        // The running spyc's own program there hasn't ended, so the jar is its.
        let theirs = crate::state::sessions::SavedTab {
            program_state: crate::state::sessions::SavedProgramState::Running,
            ..jarred("theirs")
        };
        let holder = elsewhere::save_here(2, "HOLDER", crate_root(), vec![theirs]);
        let live = std::os::unix::process::parent_id();
        edit_json(&holder, |json| {
            json["pid"] = live.into();
            json["process_started"] = super::super::manifest_v2::started_at(live).into();
        });
        if unsaved {
            let blocked = path.with_file_name(format!("{COPY}.json"));
            std::fs::create_dir_all(blocked.join("in-the-way")).expect("block the copy's file");
        }
        let record = |id| {
            let all = crate::state::sessions::load_manifests();
            all.into_iter().find(|m| m.id == id)
        };
        let before = record(1).expect("premise: `-r` reads the session");
        let mut app = App::test_app(dir.to_path_buf());
        app.state.session_id = Some(COPY);
        app.state.active_project_mut().config.pane.jars = jars;
        let _ = app.restore_session(&before);
        assert!(restored(&app), "premise: the session was restored");
        let copy = record(COPY);
        assert_eq!(copy.is_none(), unsaved, "premise: the copy's save");
        let named = copy.iter().any(|m| m.jar_sockets().next().is_some());
        assert_eq!(named, jars && !unsaved, "premise: its jars: {copy:?}");
        let after = record(1).expect("the session is still saved");
        assert_eq!(
            crate::state::sessions::claim::generation(&after),
            crate::state::sessions::claim::generation(&before),
            "the record reads as another spyc's save"
        );
        let tabs = after.projects.iter().flat_map(|p| &p.tabs);
        left = tabs.map(|t| t.label.clone()).collect();
    });
    left
}

/// Change the JSON in the file at `path`.
fn edit_json(path: &std::path::Path, change: impl FnOnce(&mut serde_json::Value)) {
    let text = std::fs::read(path).expect("read the session");
    let mut json = serde_json::from_slice(&text).expect("a manifest is JSON");
    change(&mut json);
    std::fs::write(path, serde_json::to_vec(&json).expect("JSON")).expect("save the session");
}

/// The record of a session restored in part keeps what the restore left, and
/// no tab the restore took or a running spyc has (#2481). A tab with no jar
/// stays: a later restore can't tell that a spyc has it.
#[test]
fn a_part_restore_takes_its_tabs_out_of_the_record() {
    assert_eq!(labels_left_in_the_record(false, true), ["unjarred", "left"]);
}

/// A tab the restore held for its prompt, its jar gone (#2478), is the
/// restoring spyc's too: left in the record, the next restore of what this one
/// left would open it a second time, beside it or beside what `^a R` made of it.
#[test]
fn a_part_restore_takes_a_tab_it_held_out_of_the_record() {
    in_a_home(|dir| {
        let held = crate::state::sessions::SavedTab {
            label: "held".into(),
            agent_kind: crate::state::sessions::AgentKind::Claude,
            program_state: crate::state::sessions::SavedProgramState::Ended,
            ..elsewhere::tab(
                "claude 'fix the tests'",
                crate_root(),
                "held-pane",
                &dir.join("held.sock"),
            )
        };
        let path = elsewhere::save_here(1, "LEFT_FOR_LATER", crate_root(), vec![held]);
        add_a_project_away(&path, &dir.join("away"));
        edit_json(&path, |json| {
            json["projects"][1]["tabs"][0]["label"] = "left".into();
            json["projects"][1]["tabs"][0]["pane_id"] = "left-pane".into();
            json["projects"][1]["tabs"][0]["jar_socket"] =
                dir.join("left.sock").display().to_string().into();
        });
        let labels = |id| -> Vec<String> {
            let all = crate::state::sessions::load_manifests();
            let session = all.iter().find(|m| m.id == id).expect("it is saved");
            let tabs = session.projects.iter().flat_map(|p| &p.tabs);
            tabs.map(|t| t.label.clone()).collect()
        };
        let session = (crate::state::sessions::load_manifests().into_iter())
            .find(|m| m.id == 1)
            .expect("premise: `-r` reads the session");
        let mut app = App::test_app(dir.to_path_buf());
        app.state.session_id = Some(COPY);
        let _ = app.restore_session(&session);
        let tab = super::super::jar_start::tabs(&mut app).active_info();
        assert!(tab.held_for_its_prompt, "premise: the tab is held");
        assert_eq!(labels(COPY), ["held"], "the restoring spyc's own record");
        assert_eq!(labels(1), ["left"], "the record it came from");
    });
}

/// A tab whose jar had gone, started again with no jar (`[pane] jars =
/// false`), is the restoring spyc's as well: its id says so.
#[test]
fn a_part_restore_without_jars_takes_its_tabs_out_of_the_record_too() {
    assert_eq!(
        labels_left_in_the_record(false, false),
        ["unjarred", "left"]
    );
}

/// Until the restoring spyc's own session is saved, the record is the only
/// one that names what it took, and keeps all of it.
#[test]
fn a_part_restore_whose_own_save_failed_leaves_the_record_whole() {
    let all = ["unjarred", "mine", "theirs", "left"];
    assert_eq!(labels_left_in_the_record(true, true), all);
}

/// A jar that doesn't answer: its socket is there and no lock file, so
/// nothing says it ended.
fn silent_jar(dir: &std::path::Path, name: &str) -> std::path::PathBuf {
    let socket = dir.join(format!("{name}.sock"));
    std::fs::write(&socket, "").expect("a socket's file");
    assert!(
        !crate::pane::jar::place::gone(&socket),
        "premise: nothing says the jar at {} ended",
        socket.display()
    );
    socket
}

/// The session saved under `id`.
fn record(id: u64) -> crate::state::sessions::Manifest {
    (crate::state::sessions::load_manifests().into_iter())
        .find(|m| m.id == id)
        .unwrap_or_else(|| panic!("no session {id} is saved"))
}

/// Restore session 1, its spyc gone, whose jars don't answer: a task's and
/// that of a tab in a project closed there. A second project closed there
/// names no jar. Then `test` on the restoring spyc and the two sockets, the
/// task's first.
fn restored_beside_silent_jars(test: impl FnOnce(App, [std::path::PathBuf; 2], &TestDir)) {
    in_a_home_with_jars(|tmp, dir| {
        let jars = ["task", "shut"].map(|name| silent_jar(dir, name));
        let tabs = vec![elsewhere::plain_tab("cat", crate_root())];
        let path = elsewhere::save_here(1, "LEFT_FOR_LATER", crate_root(), tabs);
        for name in ["shut", "bare"] {
            let home = dir.join(name);
            std::fs::create_dir(&home).expect("a project's directory");
            add_a_project_away(&path, &home);
        }
        let shut_tab = elsewhere::tab("cat", &dir.join("shut"), "shut-pane", &jars[1]);
        edit_json(&path, |json| {
            let projects = json["projects"].as_array_mut().expect("projects");
            let mut closed = projects.split_off(1);
            closed[0]["tabs"] = serde_json::json!([shut_tab]);
            let closed: Vec<_> = (closed.into_iter())
                .map(|p| serde_json::json!({ "closed_secs": 7, "project": p }))
                .collect();
            json["closed_projects"] = closed.into();
            json["tasks"] = serde_json::json!([crate::state::sessions::SavedTask {
                title: "! make".into(),
                cmd_display: "make".into(),
                jar_socket: jars[0].clone(),
            }]);
        });
        let judged = crate::state::sessions::Judged {
            unanswered: jars.iter().cloned().collect(),
            ..Default::default()
        };
        let mut app = App::test_app_in_jars(dir.to_path_buf(), tmp);
        app.state.session_id = Some(COPY);
        let _ = app.restore_session_judged(
            &record(1),
            &judged,
            &std::collections::HashSet::new(),
            crate::pane::jar::start_mark::AskedMarks::default(),
        );
        app.land_starting_tabs();
        assert!(restored(&app), "premise: the session was restored");
        test(app, jars, tmp);
    });
}

/// #2339: a task, and a closed project, whose jar a restore kept for a later
/// one are in the restoring spyc's own session at once, so a handover carries
/// them. They stay in the session restored too, as a kept tab does, and no
/// task is shown as running here. A closed project with no jar kept stays the
/// restored session's.
#[test]
fn a_restore_saves_the_task_and_the_closed_project_whose_jars_it_kept() {
    restored_beside_silent_jars(|app, jars, _| {
        for (id, whose) in [(COPY, "the restoring spyc's"), (1, "the restored")] {
            let saved = record(id);
            let named: Vec<_> = saved.jar_sockets().collect();
            for jar in &jars {
                assert!(
                    named.contains(&jar.as_path()),
                    "{whose} session doesn't name {}: {named:?}",
                    jar.display()
                );
            }
        }
        assert_eq!(record(COPY).closed_projects.len(), 1, "closed projects");
        assert!(app.runtime.background_tasks.tasks.is_empty(), "a task runs");
        assert_eq!(app.holds_jars(&jars), [true, true]);
    });
}

/// #2339: session info says which task's jar the restore kept, as it does for
/// a tab: no other list of that spyc's has it.
#[test]
fn session_info_names_a_task_whose_jar_a_restore_kept() {
    restored_beside_silent_jars(|mut app, _, _| {
        app.show_session_info();
        let shown = app.view.project().pager.as_ref().expect("session info");
        let lines: Vec<String> = (shown.lines.iter())
            .map(|l| l.spans.iter().map(|s| s.content.as_ref()).collect())
            .collect();
        let named = lines.iter().find(|l| l.contains("make"));
        assert!(
            named.is_some_and(|l| l.contains("kept for a later restore")),
            "session info names no kept task: {lines:?}"
        );
    });
}

/// Save session 1, its spyc gone, and session 2, a running spyc's, both
/// naming the tasks in the jars at `jars`.
fn tasks_a_running_spyc_names(jars: &[std::path::PathBuf]) {
    let tasks: Vec<_> = (jars.iter())
        .map(|jar| crate::state::sessions::SavedTask {
            title: "! make".into(),
            cmd_display: "make".into(),
            jar_socket: jar.clone(),
        })
        .collect();
    let tab = || vec![elsewhere::plain_tab("cat", crate_root())];
    let left = elsewhere::save_here(1, "LEFT_FOR_LATER", crate_root(), tab());
    let theirs = elsewhere::save_here(2, "KEEPER", crate_root(), tab());
    for path in [&left, &theirs] {
        edit_json(path, |json| json["tasks"] = serde_json::json!(tasks));
    }
    let live = std::os::unix::process::parent_id();
    edit_json(&theirs, |json| {
        json["pid"] = live.into();
        json["process_started"] = super::super::manifest_v2::started_at(live).into();
    });
    assert!(record(2).running(), "premise: session 2's spyc runs");
}

/// #2339: a running spyc's saves name the tasks it runs and those it only
/// kept for a later restore, and nothing in them tells which. The jars do: a
/// later restore leaves it the tasks whose jars a live spyc owns, takes back
/// the one whose jar has no owner, and keeps the one whose jar still says
/// nothing.
#[test]
fn a_later_restore_takes_the_task_a_running_spyc_only_kept() {
    in_a_home_with_jars(|tmp, dir| {
        let jars = ["free", "silent", "theirs", "taken"].map(|name| silent_jar(dir, name));
        tasks_a_running_spyc_names(&jars);
        let [free, silent, theirs, taken] = jars;
        let judged = crate::state::sessions::Judged {
            answered: std::iter::once(free.clone()).collect(),
            unanswered: std::iter::once(silent.clone()).collect(),
            held: std::iter::once(theirs).collect(),
            on_its_way: std::iter::once(taken).collect(),
            ..Default::default()
        };
        let mut app = App::test_app_in_jars(dir.to_path_buf(), tmp);
        app.state.session_id = Some(COPY);
        let _ = app.restore_session_judged(
            &record(1),
            &judged,
            &std::collections::HashSet::new(),
            crate::pane::jar::start_mark::AskedMarks::default(),
        );
        app.land_starting_tabs();
        assert!(restored(&app), "premise: the session was restored");
        let here = app.runtime.background_tasks.tasks.iter();
        let here: Vec<_> = here.filter_map(|t| t.host.jar_socket()).collect();
        assert_eq!(here, [free.as_path()], "the tasks being taken back");
        let saved = record(COPY).tasks.into_iter().map(|t| t.jar_socket);
        assert_eq!(saved.collect::<Vec<_>>(), [free, silent], "the saved tasks");
    });
}

/// #2540, item 5: the record of a session restored in part keeps the task whose
/// jar didn't answer, and none that the restore took back or a running spyc has.
#[test]
fn a_part_restore_takes_its_tasks_out_of_the_record() {
    in_a_home_with_jars(|tmp, dir| {
        let jars = ["free", "silent", "theirs"].map(|name| silent_jar(dir, name));
        tasks_a_running_spyc_names(&jars);
        let [free, silent, theirs] = jars;
        let judged = crate::state::sessions::Judged {
            answered: std::iter::once(free).collect(),
            unanswered: std::iter::once(silent.clone()).collect(),
            held: std::iter::once(theirs).collect(),
            ..Default::default()
        };
        let mut app = App::test_app_in_jars(dir.to_path_buf(), tmp);
        app.state.session_id = Some(COPY);
        let _ = app.restore_session_judged(
            &record(1),
            &judged,
            &std::collections::HashSet::new(),
            crate::pane::jar::start_mark::AskedMarks::default(),
        );
        app.land_starting_tabs();
        assert!(restored(&app), "premise: the session was restored");
        assert_eq!(
            record(COPY).tasks.len(),
            2,
            "premise: its own, and the kept"
        );
        let left = record(1).tasks.into_iter().map(|t| t.jar_socket);
        assert_eq!(left.collect::<Vec<_>>(), [silent], "the tasks left");
    });
}

/// A picker's answer that a task's jar has no owner may be older than a
/// running spyc's take of it, as from the offer of jars no spyc owns: a pick
/// asks the jar again, whether a running spyc's session names it or not
/// (#2360).
#[test]
fn a_pick_asks_again_of_a_task_a_running_spyc_names() {
    in_a_home_with_jars(|tmp, dir| {
        for named in [true, false] {
            let jar = silent_jar(dir, "task");
            tasks_a_running_spyc_names(std::slice::from_ref(&jar));
            if !named {
                let holder = crate::state::sessions::sessions_dir().expect("a state directory");
                edit_json(&holder.join("2.json"), |json| {
                    json["tasks"] = serde_json::json!([]);
                });
            }
            let judged = crate::state::sessions::Judged {
                answered: std::iter::once(jar).collect(),
                ..Default::default()
            };
            let mut app = App::test_app_in_jars(dir.to_path_buf(), tmp);
            app.open_session_picker("sessions", vec![record(1)], vec![Some(judged)]);
            let _ = app.pick_session(0);
            assert_eq!(
                (restored(&app), app.state.session_pick.is_some()),
                (false, true),
                "named by a running spyc: {named}; restored, and asking again"
            );
            settle_pick(&mut app);
            app.land_starting_tabs();
        }
    });
}

/// #2226: the picker's answer that another spyc was letting a jar go is from
/// before the pick, and the jar may be free by then: a pick asks again
/// rather than leave the tab detached for a spyc that has let it go.
#[test]
fn a_pick_asks_again_of_a_jar_that_was_on_its_way_to_another_spyc() {
    in_a_home(|dir| {
        let jar = silent_jar(dir, "theirs");
        let tab = elsewhere::tab("cat", crate_root(), "let-go-pane", &jar);
        elsewhere::save_here(1, "LET_GO", crate_root(), vec![tab]);
        let judged = crate::state::sessions::Judged {
            on_its_way: std::iter::once(jar).collect(),
            ..Default::default()
        };
        let mut app = App::test_app(dir.to_path_buf());
        app.open_session_picker("sessions", vec![record(1)], vec![Some(judged)]);
        let _ = app.pick_session(0);
        assert_eq!(
            (restored(&app), app.state.session_pick.is_some()),
            (false, true),
            "restored on the picker's answer, and asking again"
        );
        settle_pick(&mut app);
    });
}

/// #2339: the spyc that takes that session on holds the closed project's jar
/// too: no look offers it, to be ended there.
#[test]
fn the_spyc_that_takes_the_session_on_holds_a_closed_projects_kept_jar() {
    restored_beside_silent_jars(|app, jars, tmp| {
        let mut session = record(COPY);
        // Nothing takes a tab back from a stand-in jar: the first spyc's ends.
        let tabs = session.projects.iter_mut().flat_map(|p| &mut p.tabs);
        super::super::jar_start::end_stand_ins(app, tabs);
        // A restore reads the file again: one that differs is a newer save.
        crate::state::sessions::save_session(&session).expect("save the session");
        let mut taker = App::test_app_in_jars(crate_root().to_path_buf(), tmp);
        let _ = taker.restore_session_judged(
            &session,
            &crate::state::sessions::Judged::default(),
            &std::collections::HashSet::new(),
            crate::pane::jar::start_mark::AskedMarks::default(),
        );
        taker.land_starting_tabs();
        assert_eq!(taker.state.session_id, Some(COPY), "premise: it took it");
        assert_eq!(taker.holds_jars(&jars), [true, true]);
    });
}

/// The later restore a closed project's jar was kept for is its reopening:
/// its tab is there, its jar being taken back, never kept unopened again.
#[test]
fn reopening_a_closed_project_takes_its_kept_jar_back() {
    restored_beside_silent_jars(|mut app, jars, _| {
        let closed = app.state.closed_projects.first().cloned();
        let closed = closed.expect("the closed project was kept");
        app.state.pending_projects = Some(vec![crate::app::state::SwitcherRow::Closed(Box::new(
            closed,
        ))]);
        app.switch_to_pending_project(0);
        app.land_open_folders();
        assert!(
            app.state.active_project().deferred_tabs.is_empty(),
            "its tab was kept unopened: {:?}",
            app.flash_text()
        );
        let tabs = super::super::jar_start::tabs(&mut app).tabs();
        let taken: Vec<_> = tabs.iter().filter_map(|t| t.pane.jar_socket()).collect();
        assert_eq!(taken, [jars[1].as_path()]);
    });
}

/// #2380: the jar of a tab was a running spyc's as the pick asked, and that
/// spyc and its jar have gone by the time the restore has claimed the
/// session. What the pick found there still counts, so the restore names the
/// tab's program as ended.
#[test]
fn a_jar_found_as_the_pick_asked_and_gone_by_its_claim_is_named_ended() {
    in_a_home_with_jars(|tmp, dir| {
        let jar = dir.join("theirs.sock");
        let theirs = elsewhere::tab("cat", crate_root(), "their-pane", &jar);
        let tabs = vec![elsewhere::plain_tab("cat", crate_root()), theirs];
        elsewhere::save_here(1, "LEFT_FOR_LATER", crate_root(), tabs);
        let judged = crate::state::sessions::Judged {
            held: std::iter::once(jar).collect(),
            ..Default::default()
        };
        let mut app = App::test_app_in_jars(dir.to_path_buf(), tmp);
        app.state.session_id = Some(COPY);
        let _ = app.restore_session_judged(
            &record(1),
            &judged,
            &std::collections::HashSet::new(),
            crate::pane::jar::start_mark::AskedMarks::default(),
        );
        app.land_starting_tabs();
        assert!(restored(&app), "premise: the session was restored");
        let flash = app.flash_text().unwrap_or_default();
        assert!(
            flash.contains("ended, not by this spyc"),
            "the restore names no program as ended: {flash}"
        );
    });
}

/// #2380: a worker that stops before it has asked a session's jars found
/// nothing out about them. Its row says so, and a pick of it takes back or
/// starts nothing of theirs: each is kept for a later restore.
#[test]
fn a_session_whose_asking_stopped_keeps_its_jars_for_a_later_restore() {
    in_a_home_with_jars(|tmp, dir| {
        let jar = silent_jar(dir, "unasked");
        let unasked = elsewhere::tab("cat", crate_root(), "unasked-pane", &jar);
        let tabs = vec![elsewhere::plain_tab("cat", crate_root()), unasked];
        elsewhere::save_here(1, "LEFT_FOR_LATER", crate_root(), tabs);
        let mut app = App::test_app_in_jars(dir.to_path_buf(), tmp);
        app.state.session_id = Some(COPY);
        app.runtime.sessions_judged.workers_stop = true;
        let judged = app.judge_sessions(&[record(1)]);
        assert_eq!(judged, [None], "premise: a worker asks its jars");
        app.open_session_picker("sessions", vec![record(1)], judged);
        super::super::jar_start::eventually("the stopped worker's answer to land", || {
            app.wait_for_judged_sessions(std::time::Duration::from_millis(50));
            app.apply_sessions_judged().0
        });
        let row = crate::app::session_picker::row_status(app.state.session_verdicts[0].as_ref());
        assert_eq!(row, "no answer", "the picker's row");
        let _ = app.pick_session(0);
        settle_pick(&mut app);
        app.land_starting_tabs();
        assert!(restored(&app), "premise: the session was restored");
        let flash = app.flash_text().unwrap_or_default();
        assert!(
            flash.contains("1 jar(s) didn't answer"),
            "the restore left no jar alone: {flash}"
        );
        assert!(record(1).jar_sockets().any(|s| s == jar), "its record");
    });
}

/// #2540: with as many sessions saved as spyc keeps, the one restored in part
/// saved longest ago, the copy's save doesn't remove it: it alone names the
/// project the restore left.
#[test]
fn a_part_restore_keeps_the_oldest_session_it_left_a_project_in() {
    in_a_home_with_jars(|tmp, dir| {
        let tab = || vec![elsewhere::plain_tab("cat", crate_root())];
        let path = elsewhere::save_here(1, "LEFT_FOR_LATER", crate_root(), tab());
        add_a_project_away(&path, &dir.join("away"));
        for id in (100..).take(crate::state::sessions::MAX_SESSIONS - 1) {
            elsewhere::save_here(id, "ANOTHER", crate_root(), tab());
        }
        std::fs::File::options()
            .write(true)
            .open(&path)
            .expect("open the session")
            .set_modified(std::time::SystemTime::now() - std::time::Duration::from_hours(1))
            .expect("date it");
        let mut app = App::test_app_in_jars(dir.to_path_buf(), tmp);
        app.state.session_id = Some(COPY);
        let _ = app.restore_session(&record(1));
        app.land_starting_tabs();
        assert!(copy_saved(), "premise: the copy is saved");
        let saved = crate::state::sessions::load_manifests();
        let left = saved.iter().find(|m| m.id == 1);
        assert_eq!(
            left.map(|m| m.projects.len()),
            Some(2),
            "the session restored from went, with the project left in it"
        );
        assert_eq!(
            saved.len(),
            crate::state::sessions::MAX_SESSIONS,
            "the oldest of the others made room"
        );
    });
}

/// #2142: a restore that leaves tabs and tasks to the running spyc that has
/// them says how many, and which session that spyc's is.
#[test]
fn a_restore_says_which_session_has_the_tabs_it_left() {
    in_a_home(|dir| {
        let jars = ["one", "two"].map(|name| dir.join(format!("{name}.sock")));
        let tabs = || {
            (jars.iter().enumerate())
                .map(|(i, jar)| crate::state::sessions::SavedTab {
                    program_state: crate::state::sessions::SavedProgramState::Running,
                    ..elsewhere::tab("cat", crate_root(), &format!("pane-{i}"), jar)
                })
                .collect::<Vec<_>>()
        };
        elsewhere::save_here(1, "LEFT_FOR_LATER", crate_root(), tabs());
        let holder = elsewhere::save_here(2, "HOLDER", crate_root(), tabs());
        let live = std::os::unix::process::parent_id();
        edit_json(&holder, |json| {
            json["pid"] = live.into();
            json["process_started"] = super::super::manifest_v2::started_at(live).into();
        });
        let mut app = App::test_app(dir.to_path_buf());
        let _ = app.restore_session(&record(1));
        assert!(restored(&app), "premise: the session was restored");
        assert!(
            app.runtime.project().pane_tabs.is_none(),
            "premise: every tab was left to the other spyc"
        );
        let said = app.flash_text().unwrap_or_default().to_owned();
        assert!(
            said.contains("2 tab(s)") && said.contains(&format!("HOLDER (pid {live})")),
            "the restore doesn't say where its tabs are: {said:?}"
        );
    });
}

/// #2412: a pick that asks its session's jars again reads no saved session on
/// spyc's loop to ask them.
#[test]
fn a_pick_that_asks_again_reads_the_sessions_off_the_loop() {
    in_a_home(|dir| {
        let jar = silent_jar(dir, "tab");
        let tab = elsewhere::tab("cat", crate_root(), "a-pane", &jar);
        elsewhere::save_here(1, "LEFT_FOR_LATER", crate_root(), vec![tab]);
        let judged = crate::state::sessions::Judged {
            held: std::iter::once(jar).collect(),
            ..Default::default()
        };
        let mut app = App::test_app(dir.to_path_buf());
        app.open_session_picker("sessions", vec![record(1)], vec![Some(judged)]);
        let before = crate::state::sessions::mid_read::loads_here();
        let _ = app.pick_session(0);
        let read = crate::state::sessions::mid_read::loads_here() - before;
        assert!(
            app.state.session_pick.is_some(),
            "premise: the pick waits on the jar, asked again"
        );
        settle_pick(&mut app);
        assert_eq!(read, 0, "every saved session was read on the loop");
    });
}

/// #2142: what a restore left may be a closed project's tabs alone, which it
/// counts too.
#[test]
fn a_restore_counts_the_closed_projects_tabs_it_left() {
    in_a_home(|dir| {
        let jar = dir.join("one.sock");
        let tabs = || {
            vec![crate::state::sessions::SavedTab {
                program_state: crate::state::sessions::SavedProgramState::Running,
                ..elsewhere::tab("cat", crate_root(), "pane-0", &jar)
            }]
        };
        let left = elsewhere::save_here(1, "LEFT_FOR_LATER", crate_root(), tabs());
        edit_json(&left, |json| {
            let mut closed = json["projects"][0].clone();
            closed["id"] = serde_json::to_value(state::ProjectId::new()).unwrap();
            json["closed_projects"] = serde_json::json!([{ "closed_secs": 1, "project": closed }]);
            json["projects"][0]["tabs"] = serde_json::json!([]);
        });
        let holder = elsewhere::save_here(2, "HOLDER", crate_root(), tabs());
        let live = std::os::unix::process::parent_id();
        edit_json(&holder, |json| {
            json["pid"] = live.into();
            json["process_started"] = super::super::manifest_v2::started_at(live).into();
        });
        let mut app = App::test_app(dir.to_path_buf());
        let _ = app.restore_session(&record(1));
        assert!(restored(&app), "premise: the session was restored");
        let said = app.flash_text().unwrap_or_default().to_owned();
        assert!(
            said.contains(&format!(
                "; 1 tab(s) of closed projects left to HOLDER (pid {live}), still running there"
            )),
            "the restore doesn't say what it left: {said:?}"
        );
    });
}
