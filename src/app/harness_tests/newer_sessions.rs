//! `spyc -r` with sessions a newer spyc saved: it says how many there are and
//! that a newer spyc restores them, whether or not any session here can be
//! restored, and says nothing new when there are none.

use super::manifest_v2::{crate_root, manifest, project, write_manifest};
use super::*;
use serde_json::Value;
use std::path::Path;

/// A session a newer spyc saved (see `state::sessions::trim_tests`).
const NEWER: &str = include_str!("../../../tests/fixtures/session-newer-spyc.json");

/// The picker's title with nothing more to say.
const PLAIN_TITLE: &str = "sessions — j/k navigate, Enter restore, n new, q close";

fn write_newer(state_root: &Path, id: u64) {
    let mut value: Value = serde_json::from_str(NEWER).expect("the fixture is JSON");
    value["id"] = serde_json::json!(id);
    write_manifest(state_root, id, &value);
}

fn write_restorable(state_root: &Path, id: u64, name: &str) {
    let root = crate_root();
    let project_id = "0192f0e4-7c3a-7b2e-9a51-3c1d2e4f5a70";
    write_manifest(
        state_root,
        id,
        &manifest(
            id,
            name,
            1_700_000_000,
            project_id,
            vec![project(project_id, &root, &root, Vec::new())],
        ),
    );
}

fn write_broken(state_root: &Path, id: u64) {
    let dir = state_root.join("sessions");
    std::fs::create_dir_all(&dir).expect("the sessions dir");
    std::fs::write(dir.join(format!("{id}.json")), "{\"version\": 2, \"id\"").expect("written");
}

fn picker_title(app: &App) -> Option<String> {
    app.view.project().pager.as_ref().map(|p| p.title.clone())
}

/// With only a newer spyc's sessions, `-r` says there are two and that a
/// newer spyc restores them, not only that there are none.
#[test]
fn only_newer_sessions_are_counted_and_sent_to_a_newer_spyc() {
    let tmp = tempfile::tempdir().expect("tempdir");
    crate::state::with_state_root(tmp.path(), || {
        write_newer(tmp.path(), 1);
        write_newer(tmp.path(), 2);
        let mut app = App::test_app(tmp.path().to_path_buf());
        app.show_session_picker();
        assert_eq!(picker_title(&app), None, "nothing here to pick");
        let flash = app.flash_text().unwrap_or_default().to_owned();
        assert!(flash.contains("2 sessions"), "says how many: {flash}");
        assert!(
            flash.contains("newer spyc restores them"),
            "says what restores them: {flash}"
        );

        write_broken(tmp.path(), 3);
        std::fs::remove_file(tmp.path().join("sessions/2.json")).expect("removed");
        let mut app = App::test_app(tmp.path().to_path_buf());
        app.show_session_picker();
        let flash = app.flash_text().unwrap_or_default().to_owned();
        assert!(
            flash.contains("1 session ") && flash.contains("newer spyc restores it"),
            "one, and a file that doesn't parse isn't a newer spyc's: {flash}"
        );
    });
}

/// With both kinds, the picker lists what this spyc restores, and beside it
/// says how many a newer spyc saved.
#[test]
fn the_picker_lists_what_it_restores_and_counts_the_newer_ones() {
    let tmp = tempfile::tempdir().expect("tempdir");
    crate::state::with_state_root(tmp.path(), || {
        write_restorable(tmp.path(), 10, "HERE_ONE");
        write_newer(tmp.path(), 1);
        write_newer(tmp.path(), 2);
        write_newer(tmp.path(), 3);
        let mut app = App::test_app(tmp.path().to_path_buf());
        app.show_session_picker();
        let title = picker_title(&app).expect("the picker opens");
        assert!(title.contains("3 sessions"), "says how many: {title}");
        assert!(
            title.contains("newer spyc restores them"),
            "says what restores them: {title}"
        );
        let lines: Vec<String> = app
            .view
            .project()
            .pager
            .as_ref()
            .expect("the picker")
            .lines
            .iter()
            .map(ToString::to_string)
            .collect();
        assert_eq!(lines.len(), 2, "[n] and the one session: {lines:#?}");
        assert!(lines[1].contains("HERE_ONE"), "{lines:#?}");
    });
}

/// With no newer spyc's sessions, `-r` says what it always said.
#[test]
fn with_no_newer_sessions_the_words_are_unchanged() {
    let tmp = tempfile::tempdir().expect("tempdir");
    crate::state::with_state_root(tmp.path(), || {
        let mut app = App::test_app(tmp.path().to_path_buf());
        app.show_session_picker();
        assert_eq!(app.flash_text(), Some("no saved sessions"));

        write_broken(tmp.path(), 3);
        let mut app = App::test_app(tmp.path().to_path_buf());
        app.show_session_picker();
        assert_eq!(app.flash_text(), Some("no saved sessions"));

        write_restorable(tmp.path(), 10, "HERE_ONE");
        let mut app = App::test_app(tmp.path().to_path_buf());
        app.show_session_picker();
        assert_eq!(picker_title(&app).as_deref(), Some(PLAIN_TITLE));
    });
}
