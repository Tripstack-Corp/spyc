//! #1882: a session its spyc saved again after the `-r` picker read it. The
//! pick goes by what was saved last: that spyc gone, the session comes back
//! whole as it saved it then; where this spyc can't tell, as a copy.

use super::*;

/// Session 1, its spyc gone, holding one tab, read by an open picker.
fn read_by_a_picker(jars: &TestDir, dir: &std::path::Path) -> (App, std::path::PathBuf) {
    let tabs = vec![elsewhere::plain_tab("cat", dir)];
    let saved = elsewhere::save_here(1, "SAVED_AGAIN_TEST", crate_root(), tabs);
    let mut app = App::test_app_in_jars(dir.to_path_buf(), jars);
    app.show_session_picker();
    (app, saved)
}

/// Save the session at `saved` again as the same spyc does once it has
/// opened a second tab, `later` seconds after it saved it last.
fn save_a_second_tab(saved: &std::path::Path, later: u64) {
    let text = std::fs::read(saved).expect("read the session");
    let mut json: serde_json::Value = serde_json::from_slice(&text).expect("a manifest is JSON");
    let at = json["epoch_secs"].as_u64().expect("when it was saved");
    json["epoch_secs"] = (at + later).into();
    let tabs = json["projects"][0]["tabs"].as_array_mut().expect("tabs");
    tabs.push(tabs[0].clone());
    std::fs::write(saved, serde_json::to_vec(&json).expect("JSON")).expect("save the session");
}

/// A pick of the session read, saved again since with a second tab by a spyc
/// that has gone, brings back both tabs, in the session's own file.
fn comes_back_with_both_tabs(later: u64) {
    let tmp = short_dir();
    super::super::manifest_v2::in_temp_home(tmp.path(), |_| {
        let dir = std::fs::canonicalize(tmp.path()).expect("canonical tempdir");
        let (mut app, saved) = read_by_a_picker(&tmp, &dir);
        save_a_second_tab(&saved, later);
        press(&mut app, KeyCode::Enter);
        settle_pick(&mut app);
        let said = app.flash_text().unwrap_or_default().to_owned();
        app.land_starting_tabs();
        assert!(
            restored(&app),
            "premise: the session was restored: {said:?}"
        );
        assert_eq!(
            app.state.session_id,
            Some(1),
            "it came back a copy: {said:?}"
        );
        let tabs = super::super::jar_start::tabs(&mut app).len();
        assert_eq!(tabs, 2, "it came back as the picker read it: {said:?}");
        assert!(
            !unstarted(&mut app, 0) && !unstarted(&mut app, 1),
            "a tab's program didn't start"
        );
        assert!(!said.contains("copy"), "it says it is a copy: {said:?}");
    });
}

#[test]
fn a_session_its_gone_spyc_saved_again_comes_back_as_saved_last() {
    comes_back_with_both_tabs(5);
}

/// A record says when it was saved in seconds, and a spyc can save twice in
/// one: the second save is a newer record all the same.
#[test]
fn a_session_its_gone_spyc_saved_twice_in_a_second_comes_back_as_saved_last() {
    comes_back_with_both_tabs(0);
}

/// The jars asked are those of the last save, off spyc's loop, whatever the
/// older record's said: one of a tab the picker never read of that doesn't
/// answer is left alone, its tab kept saved for a later restore.
#[test]
fn a_session_saved_again_has_the_jars_of_its_last_save_asked() {
    let dir = super::super::jar_start::short_dir();
    crate::state::with_state_root(dir.path(), || {
        let (_first, jars) = crashed_jars(dir.path(), 1);
        let (id, socket, pid) = &jars[0];
        let mut app = super::super::jar_start::jar_app(
            dir.path(),
            super::super::jar_start::built_jar(),
            crate::pane::jar::place::HOLD,
        );
        let plain = elsewhere::plain_tab("cat", crate_root());
        let tabs = vec![plain.clone()];
        elsewhere::save_here(1, "SAVED_AGAIN_TEST", crate_root(), tabs);
        app.show_session_picker();
        let tabs = vec![plain, elsewhere::tab("cat", crate_root(), id, socket)];
        elsewhere::save_here(1, "SAVED_AGAIN_TEST", crate_root(), tabs);
        send_signal(*pid, rustix::process::Signal::STOP);
        press(&mut app, KeyCode::Enter);
        let waited = !restored(&app);
        settle_pick(&mut app);
        send_signal(*pid, rustix::process::Signal::CONT);
        let said = app.flash_text().unwrap_or_default().to_owned();
        assert!(waited, "it restored before the stopped jar said anything");
        assert!(restored(&app), "it never came back: {said:?}");
        assert!(
            said.contains("didn't answer"),
            "it doesn't say a jar didn't answer: {said:?}"
        );
        settle_tabs(&mut app);
        assert!(
            !tab_ids(&mut app).contains(id),
            "the tab of a jar that didn't answer was opened"
        );
        app.save_session();
        assert!(
            named_by(1, "after the restore").contains(socket),
            "record 1 no longer names the jar that didn't answer"
        );
    });
}

/// Saved again on another machine since, where this spyc can't tell whether
/// that spyc runs, it comes back as a copy, its file left as it is.
#[test]
fn a_session_saved_again_on_another_machine_is_restored_as_a_copy() {
    let tmp = short_dir();
    super::super::manifest_v2::in_temp_home(tmp.path(), |_| {
        let dir = std::fs::canonicalize(tmp.path()).expect("canonical tempdir");
        let (mut app, saved) = read_by_a_picker(&tmp, &dir);
        let tabs = vec![elsewhere::plain_tab("cat", &dir)];
        elsewhere::save_with(1, "SAVED_AGAIN_TEST", crate_root(), tabs);
        let theirs = std::fs::read(&saved).expect("read the other machine's save");
        press(&mut app, KeyCode::Enter);
        settle_pick(&mut app);
        assert!(restored(&app), "premise: the session was restored");
        assert_ne!(app.state.session_id, Some(1), "it took another machine's");
        assert!(unstarted(&mut app, 0), "its program started again here");
        app.save_session();
        let now = std::fs::read(&saved).expect("read the other machine's save");
        assert_eq!(now, theirs, "the other machine's save was rewritten");
    });
}

/// Session 1 as saved on this machine by a spyc that has gone, its project
/// at `home`.
fn saved_at(home: &std::path::Path) -> crate::state::sessions::Manifest {
    let tabs = vec![elsewhere::plain_tab("cat", crate_root())];
    elsewhere::save_here(1, "CLAIM_TEST", home, tabs);
    (crate::state::sessions::load_manifests().into_iter())
        .find(|m| m.id == 1)
        .expect("premise: `-r` reads the session")
}

/// A restore that claims a session, then stops before it opens anything,
/// gives its claim up: another spyc can take the session.
#[test]
fn a_restore_that_stops_leaves_no_claim() {
    let tmp = tempfile::tempdir().expect("tempdir");
    super::super::manifest_v2::in_temp_home(tmp.path(), |_| {
        let session = saved_at(&tmp.path().join("removed"));
        let mut app = App::test_app(tmp.path().to_path_buf());
        let _ = app.restore_session(&session);
        let said = app.flash_text().unwrap_or_default().to_owned();
        assert!(
            said.contains("session folder gone"),
            "premise: the restore stopped: {said:?}"
        );
        assert_eq!(claims(), Vec::<String>::new(), "it kept its claim");
    });
}

/// A copy of a session another spyc runs claims nothing: that session is
/// not the copy's to keep from a later restore, once its spyc has gone.
#[test]
fn a_copy_of_a_running_session_claims_nothing() {
    let tmp = tempfile::tempdir().expect("tempdir");
    super::super::manifest_v2::in_temp_home(tmp.path(), |_| {
        let session = saved_at(crate_root());
        let mut app = App::test_app(tmp.path().to_path_buf());
        let running = crate::state::sessions::Judged::running(&session);
        let _ = app.restore_session_judged(
            &session,
            &running,
            &std::collections::HashSet::new(),
            crate::pane::jar::start_mark::AskedMarks::default(),
        );
        assert!(restored(&app), "premise: the session was restored");
        assert_ne!(app.state.session_id, Some(1), "premise: it is a copy");
        assert_eq!(claims(), Vec::<String>::new(), "a copy claimed the session");
    });
}

/// A session no claim can be made on, as in a state directory spyc can't
/// write to, comes back as a copy that says so: another spyc may be
/// restoring the same session, and nothing would keep the two apart.
#[test]
fn a_session_no_claim_can_be_made_on_is_restored_as_a_copy() {
    let tmp = tempfile::tempdir().expect("tempdir");
    super::super::manifest_v2::in_temp_home(tmp.path(), |_| {
        let session = saved_at(crate_root());
        let claims =
            (crate::state::sessions::sessions_dir().expect("a sessions directory")).join("claims");
        std::fs::write(&claims, "not a directory").expect("block the claims directory");
        let mut app = App::test_app(tmp.path().to_path_buf());
        let _ = app.restore_session(&session);
        let said = app.flash_text().unwrap_or_default().to_owned();
        assert!(
            restored(&app),
            "premise: the session was restored: {said:?}"
        );
        assert_ne!(
            app.state.session_id,
            Some(1),
            "it took the session: {said:?}"
        );
        assert!(
            unstarted(&mut app, 0),
            "its program started again: {said:?}"
        );
        assert!(
            said.contains("no claim on it could be made"),
            "it doesn't say why it is a copy: {said:?}"
        );
    });
}

/// #2380 with #1882: as the picker asked, a running spyc held a jar of the
/// session, and by the pick both had gone. Winning the claim looks again at
/// what running spycs have, and what the picker found still counts: the pick
/// names the program as ended.
#[test]
fn a_jar_another_spyc_held_as_the_picker_asked_is_named_ended_once_gone() {
    let tmp = short_dir();
    super::super::manifest_v2::in_temp_home(tmp.path(), |_| {
        let gone = tmp.path().join("gone.sock");
        let mut tab = elsewhere::plain_tab("cat", crate_root());
        tab.jar_socket = Some(gone.clone());
        elsewhere::save_here(1, "HELD_TEST", crate_root(), vec![tab]);
        let session = (crate::state::sessions::load_manifests().into_iter())
            .find(|m| m.id == 1)
            .expect("premise: `-r` reads the session");
        let held = crate::state::sessions::Judged {
            held: std::iter::once(gone).collect(),
            ..Default::default()
        };
        let mut app = App::test_app_in_jars(tmp.path().to_path_buf(), &tmp);
        let _ = app.restore_session_judged(
            &session,
            &held,
            &std::collections::HashSet::new(),
            crate::pane::jar::start_mark::AskedMarks::default(),
        );
        let said = app.flash_text().unwrap_or_default().to_owned();
        app.land_starting_tabs();
        assert!(
            said.contains("ended, not by this spyc"),
            "the pick doesn't name the program: {said:?}"
        );
    });
}
