//! #2477: a restore's claim goes with its spyc's quit, once the session's record has moved
//! on. Wherever another spyc could still be told something by it, it stays.

use super::*;
use crate::state::sessions::claim::Claimant;

/// Session 1 of a spyc that has gone, restored here as this spyc's own: `app`, the session as
/// it was read and its file. Then `test`.
fn restored_here(test: impl FnOnce(App, &crate::state::sessions::Manifest, &std::path::Path)) {
    let tmp = tempfile::tempdir().expect("tempdir");
    crate::state::with_state_root(tmp.path(), || {
        let saved = elsewhere::save_here(1, "CLAIMS_GO_TEST", crate_root(), Vec::new());
        let read = crate::state::sessions::load_manifests().remove(0);
        let mut app = App::test_app(tmp.path().to_path_buf());
        let _ = app.restore_session(&read);
        assert_eq!(app.state.session_id, Some(1), "premise: it is its own");
        test(app, &read, &saved);
    });
}

/// The generation of `read`, which the restore claimed.
fn claimed(read: &crate::state::sessions::Manifest) -> String {
    crate::state::sessions::claim::generation(read)
}

/// `who`'s claim in `slot` of `generation`, written as it links it.
fn put_a_claim(generation: &str, slot: u32, who: &Claimant) {
    let dir = crate::state::sessions::sessions_dir().unwrap();
    let name = match slot {
        0 => generation.to_owned(),
        n => format!("{generation}.{n}"),
    };
    let text = serde_json::to_vec(who).unwrap();
    crate::state::private::write(&dir.join("claims").join(name), &text).unwrap();
}

fn gone() -> Claimant {
    Claimant {
        pid: Some(elsewhere::ended_pid()),
        ..Claimant::this_spyc()
    }
}

/// `app` quits: its session is saved, and its teardown follows.
fn quit(app: &mut App) {
    app.save_session();
    app.run_teardown();
}

/// The claim is there for as long as its spyc runs, and goes as it quits.
#[test]
fn a_quit_takes_its_restores_claim_with_it() {
    restored_here(|mut app, read, _| {
        app.save_session();
        assert_ne!(generation_now(), claimed(read), "premise: it moved on");
        assert_eq!(slots(&claimed(read)), [0], "premise: claimed");
        app.run_teardown();
        assert_eq!(claims(), [""; 0], "the claim was left behind");
    });
}

/// So do the claims it was made past, of spycs that have gone.
#[test]
fn a_quit_takes_the_claims_of_gone_spycs_below_its_own() {
    let tmp = tempfile::tempdir().expect("tempdir");
    crate::state::with_state_root(tmp.path(), || {
        elsewhere::save_here(1, "CLAIMS_GO_TEST", crate_root(), Vec::new());
        let read = crate::state::sessions::load_manifests().remove(0);
        put_a_claim(&claimed(&read), 0, &gone());
        let mut app = App::test_app(tmp.path().to_path_buf());
        let _ = app.restore_session(&read);
        assert_eq!(slots(&claimed(&read)), [0, 1], "premise: claimed past");
        quit(&mut app);
        assert_eq!(claims(), [""; 0], "a claim was left behind");
    });
}

/// A spyc that read the session before it was claimed, and claims it after the claim went,
/// takes nothing of what it read. It has a copy while the spyc that quits is still there, and
/// once that one has gone the session as it was saved last.
#[test]
fn a_restore_that_read_the_session_before_the_claim_went_takes_nothing_of_it() {
    let late_after = |saver: u32, started: Option<u64>| {
        let mut had = None;
        restored_here(|mut app, read, saved| {
            quit(&mut app);
            assert_eq!(claims(), [""; 0], "premise: the claim went");
            // The one that quit is a spyc of its own, not this process.
            elsewhere::set(saved, "pid", saver.into());
            elsewhere::set(saved, "process_started", started.into());
            for exact in ["process_start_ticks", "process_start_us"] {
                elsewhere::set(saved, exact, serde_json::Value::Null);
            }
            elsewhere::set(saved, "name", "SAVED_LAST".into());
            let mut late = App::test_app(crate_root().to_path_buf());
            let _ = late.restore_session(read);
            had = Some((late.state.session_id, late.state.session_name));
        });
        had.expect("a restore")
    };
    let live = std::os::unix::process::parent_id();
    let started = super::super::manifest_v2::started_at(live);
    let (id, _) = late_after(live, started.into());
    assert_ne!(id, Some(1), "it took a running spyc's session");
    let (id, name) = late_after(elsewhere::ended_pid(), None);
    assert_eq!(
        (id, name.as_deref()),
        (Some(1), Some("SAVED_LAST")),
        "it took what it had read"
    );
}

/// It stays where the record that was claimed is still the one saved, or there is none: a
/// spyc that claims it next would take the session.
#[test]
fn a_claim_whose_record_didnt_move_on_stays() {
    restored_here(|mut app, read, saved| {
        crate::state::sessions::save_session(read).expect("the record as it was");
        assert_eq!(generation_now(), claimed(read), "premise: not moved on");
        app.run_teardown();
        assert_eq!(slots(&claimed(read)), [0], "its claim went");
        assert!(saved.exists());
    });
    restored_here(|mut app, read, saved| {
        std::fs::remove_file(saved).expect("no record");
        app.run_teardown();
        assert_eq!(slots(&claimed(read)), [0], "its claim went");
    });
}

/// It stays beneath a later one: that spyc was told of it.
#[test]
fn a_claim_another_was_made_past_stays() {
    restored_here(|mut app, read, _| {
        put_a_claim(&claimed(read), 1, &Claimant::default());
        quit(&mut app);
        assert_eq!(slots(&claimed(read)), [0, 1], "a claim went");
    });
}

/// A claim in its place that isn't its own any more stays.
#[test]
fn another_tables_claim_in_its_place_stays() {
    restored_here(|mut app, read, _| {
        put_a_claim(&claimed(read), 0, &Claimant::default());
        quit(&mut app);
        assert_eq!(slots(&claimed(read)), [0], "another table's claim went");
    });
}

/// The programs of a session let go to another spyc run on, so its claim stays.
#[test]
fn a_claim_on_a_session_let_go_to_another_spyc_stays() {
    restored_here(|mut app, read, _| {
        app.runtime.released = true;
        quit(&mut app);
        assert_eq!(slots(&claimed(read)), [0], "its claim went");
    });
}

/// A record that doesn't say where it was saved may be another table's.
#[test]
fn a_claim_on_a_record_that_names_no_table_stays() {
    let tmp = tempfile::tempdir().expect("tempdir");
    crate::state::with_state_root(tmp.path(), || {
        elsewhere::save_here(1, "CLAIMS_GO_TEST", crate_root(), Vec::new());
        let mut read = crate::state::sessions::load_manifests().remove(0);
        read.process_table = crate::proc_group::table::Table::default();
        crate::state::sessions::save_session(&read).expect("save it so");
        let mut app = App::test_app(tmp.path().to_path_buf());
        let _ = app.restore_session(&read);
        app.save_session();
        assert_eq!(slots(&claimed(&read)), [0], "premise: claimed");
        app.run_teardown();
        assert_eq!(slots(&claimed(&read)), [0], "its claim went");
    });
}
