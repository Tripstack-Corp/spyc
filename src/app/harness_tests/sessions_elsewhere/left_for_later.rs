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
fn restored_here(dir: &std::path::Path, away: bool, unsaved: bool) -> App {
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
    let mut app = App::test_app(dir.to_path_buf());
    app.state.session_id = Some(COPY);
    let _ = app.restore_session(&session);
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

fn in_a_home(test: impl FnOnce(&std::path::Path)) {
    let tmp = tempfile::tempdir().expect("tempdir");
    super::super::manifest_v2::in_temp_home(tmp.path(), |_| {
        test(&std::fs::canonicalize(tmp.path()).expect("canonical tempdir"));
    });
}

/// The restore opens one project of two: it is saved as a copy at once, and
/// claims nothing from then on.
#[test]
fn a_restore_that_leaves_a_project_gives_its_claim_up() {
    in_a_home(|dir| {
        let app = restored_here(dir, true, false);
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
    in_a_home(|dir| {
        let _app = restored_here(dir, true, true);
        assert!(!copy_saved(), "premise: the copy couldn't be saved");
        assert_eq!(claims().len(), 1, "it gave its claim up: {:?}", claims());
    });
}

/// A restore that takes the whole session as its own keeps its claim, so one
/// that read it before this spyc's first save of it is refused.
#[test]
fn a_restore_that_takes_the_session_keeps_its_claim() {
    in_a_home(|dir| {
        let app = restored_here(dir, false, false);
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
    in_a_home(|dir| {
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
        let mut app = App::test_app(dir.to_path_buf());
        let _ = app.restore_session(by_id(1));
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
