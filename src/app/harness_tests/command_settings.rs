//! A command's settings, the `FOO=token` it opens with or hands a program, are
//! in no message and so not in the session's event log, on disk: a task or a
//! tab made of a `!` command is named by its program.

use super::jar_start::short_dir;
use super::*;
use crate::app::landing::tests::with_no_threads;
use crate::state::sessions::SavedTask;

const COMMAND: &str = "TOKEN=hunter2 cat";

fn in_jars(test: impl FnOnce(&mut App)) {
    let tmp = short_dir();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        test(&mut App::test_app_in_jars(dir, &tmp));
    });
}

/// What the log holds, no setting's value in it.
fn log(app: &App) -> Vec<String> {
    let noted: Vec<String> = app.state.events.iter().map(|e| e.text.clone()).collect();
    assert!(
        !noted.iter().any(|e| e.contains("hunter2")),
        "a setting is in the event log: {noted:?}"
    );
    noted
}

#[test]
fn a_task_made_a_tab_and_back_is_named_by_its_program() {
    in_jars(|app| {
        app.start_landed_capture(COMMAND, COMMAND, COMMAND);
        app.background_capture();
        app.promote_task_to_pane(None);
        assert_eq!(app.flash_text(), Some("task #1 → tab '! cat'"));
        app.demote_pane_to_task();
        let said = app.flash_text().unwrap_or_default().to_string();
        assert!(said.starts_with("tab '! cat' → task #2"), "{said}");
        assert_eq!(log(app).len(), 3, "premise: each is noted");
    });
}

#[test]
fn a_task_that_cant_be_restored_is_named_by_its_program() {
    in_jars(|app| {
        let task = SavedTask {
            title: format!("! {COMMAND}"),
            cmd_display: COMMAND.into(),
            jar_socket: "/no/such/jar.sock".into(),
        };
        with_no_threads(|| app.restore_tasks(&[task]));
        let noted = log(app);
        assert!(
            noted.iter().any(|e| e.starts_with("restore: task ! cat: ")),
            "{noted:?}"
        );
    });
}

/// A tab an earlier spyc made of a task, saved with the whole command as its
/// label.
#[test]
fn a_tab_saved_with_a_whole_command_as_its_label_shows_no_setting() {
    let shown = crate::pane::tabs::shown_label("! TOKEN=hunter2 make -j4 KEY=hunter2");
    assert_eq!(shown, "! TOKEN=… make -j4 KEY=…");
    assert_eq!(crate::pane::tabs::shown_label("! my tab"), "! my tab");
}

#[test]
fn a_capture_that_holds_up_a_handover_is_named_by_its_program() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let mut app = App::test_app(tmp.path().to_path_buf());
        app.start_capture(COMMAND, COMMAND, COMMAND);
        let refused = app.unjarred().expect("a capture outside a jar");
        assert_eq!(refused.said("", ""), "the capture ! cat runs outside a jar");
    });
}

/// `:activity dump` goes into bug reports.
#[test]
fn the_activity_dump_shows_no_setting() {
    in_jars(|app| {
        assert!(app.open_landed_tab(COMMAND));
        let dump = crate::app::activity_diagnostics::activity_dump_lines(app).join("\n");
        assert!(dump.contains("command: TOKEN=… cat"), "{dump}");
        assert!(!dump.contains("hunter2"), "{dump}");
    });
}
