//! A command's settings, the `FOO=token` it opens with or hands a program, are
//! in no message and so not in the session's event log, on disk: a task or a
//! tab made of a `!` command is named by its program.

use super::jar_start::short_dir;
use super::*;

const COMMAND: &str = "TOKEN=hunter2 cat";

fn in_jars(test: impl FnOnce(&mut App)) {
    let tmp = short_dir();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        test(&mut App::test_app_in_jars(dir, &tmp));
    });
}

/// What the log holds, no setting's value in it.
fn log(app: &mut App) -> Vec<String> {
    app.settle_events();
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
        let noted = log(app);
        for said in ["task #1 → tab '! cat'", "tab '! cat' → task #2"] {
            assert!(noted.iter().any(|e| e.starts_with(said)), "{noted:?}");
        }
    });
}

#[test]
fn a_task_that_cant_be_restored_is_named_by_its_program() {
    let task = crate::state::sessions::SavedTask {
        title: format!("! {COMMAND}"),
        cmd_display: COMMAND.into(),
        jar_socket: "/no/such/jar.sock".into(),
    };
    let why = anyhow::anyhow!("no room");
    assert_eq!(
        crate::app::jarred_tasks::not_restored(&task, &why),
        "restore: task ! cat: no room"
    );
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

/// A line that can't be split into its settings and its program, whose first
/// word the shell would read as a setting.
#[test]
fn a_tabs_own_label_shows_no_setting() {
    for cmd in [
        "TOKEN=hunter2; cat",
        "TOKEN=hunter2 && cat",
        "TOKEN+=hunter2 cat",
        "(TOKEN=hunter2 cat)",
        "TOKEN=hunter2\ncat",
        "TOKEN[0]=hunter2 cat",
        "'TOKEN=hunter2' cat",
        "TOKEN=\"$(echo \"one hunter2\")\" cat",
    ] {
        let info = crate::pane::tabs::TabInfo::new(cmd, "/");
        let given = info.label.as_given(crate::pane::tabs::AsGiven::ForTest);
        assert!(!given.contains("hunter2"), "{cmd:?}: {given}");
    }
    in_jars(|app| {
        assert!(app.open_landed_tab("TOKEN=hunter2 && cat"));
        app.demote_pane_to_task();
        let noted = log(app);
        let said = "tab 'TOKEN=…' → task";
        assert!(noted.iter().any(|e| e.starts_with(said)), "{noted:?}");
    });
}

/// A tab an earlier spyc labelled with the setting its command opens with.
#[test]
fn a_restored_tab_labelled_with_a_setting_shows_none() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        let saved = parsed(serde_json::json!({
            "id": 991, "name": "OLD_LABEL", "saved_at": "", "epoch_secs": 0,
            "cwd": env!("CARGO_MANIFEST_DIR"),
            "tabs": [
                {"command": "TOKEN=hunter2; cat", "label": "TOKEN=hunter2;", "cwd": dir},
                {"command": "TOKEN=hunter2; cat", "label": "mine=1", "cwd": dir},
            ],
            "active_tab": 0, "pane_height_pct": 75, "pane_focused": true
        }));
        let mut app = App::test_app(dir);
        app.restore_session(&saved);
        let tabs = app.runtime.project().pane_tabs.as_ref().expect("the tabs");
        let shown: Vec<String> = tabs.tabs().iter().map(|t| t.info.shown_label()).collect();
        assert_eq!(shown, ["TOKEN=…", "mine=1"]);
        // What a later restore runs is whole.
        assert_eq!(tabs.tabs()[0].info.command, "TOKEN=hunter2; cat");
    });
}

/// A command typed at `:` with its `!` forgotten.
#[test]
fn an_unknown_command_is_named_without_its_settings() {
    in_jars(|app| {
        app.dispatch_command("TOKEN=hunter2 make");
        assert_eq!(app.flash_text(), Some("unknown command: TOKEN=… make"));
        log(app);
    });
}

/// What spyc says of `typed` at `:`, the log checked to hold no value.
fn said_of(typed: &str) -> String {
    let mut said = String::new();
    in_jars(|app| {
        app.dispatch_command(typed);
        said = app.flash_text().unwrap_or_default().to_string();
        let noted = log(app);
        assert!(noted.contains(&said), "{typed:?}: {noted:?}");
    });
    said
}

/// A command typed after a `:` command that takes something else.
#[test]
fn a_refused_argument_is_named_without_its_settings() {
    for (typed, said) in [
        ("fg", "fg: expected task id (got \"TOKEN=… claude\")"),
        ("pause", "pause: expected task id (got \"TOKEN=… claude\")"),
        (
            "pane-to-task",
            "pane-to-task: expected tab number (got \"TOKEN=… claude\")",
        ),
        (
            "sort",
            "unknown sort mode: TOKEN=… claude (name|size|mtime|ext|reverse)",
        ),
        ("mouse", "usage: :mouse on|off|auto  (got `TOKEN=… claude`)"),
        (
            "startup-tabs",
            "usage: :startup-tabs [forget]  (got `TOKEN=… claude`)",
        ),
    ] {
        assert_eq!(said_of(&format!("{typed} TOKEN=hunter2 claude")), said);
    }
    for typed in [
        "activity TOKEN=hunter2 x",
        "archive TOKEN=hunter2",
        "attach TOKEN=hunter2",
        "detach TOKEN=hunter2",
        "detach project TOKEN=hunter2",
        "detach tab TOKEN=hunter2",
        "hooks TOKEN=hunter2 claude",
        "lua TOKEN=hunter2",
        "remote connect TOKEN=hunter2",
        "skill TOKEN=hunter2",
    ] {
        said_of(typed);
    }
}

/// `:unsetenv` takes a name alone, and says so where a value follows it.
#[test]
fn unsetenv_names_no_value() {
    for typed in ["unsetenv TOKEN=hunter2", "unsetenv TOKEN hunter2"] {
        assert_eq!(said_of(typed), "unsetenv: expected NAME, with no value");
    }
    let said = said_of("unsetenv TOKEN");
    assert_eq!(said, "unsetenv: :setenv set no TOKEN in this project");
}

/// A mistyped `:setenv` takes the rest of the line for its value, as `:setenv`
/// does.
#[test]
fn a_mistyped_setenv_is_named_up_to_its_variable() {
    for (typed, said) in [
        ("setnv TOKEN=hunter2", "setnv TOKEN"),
        ("setnv TOKEN=my hunter2 pass", "setnv TOKEN"),
        ("setnv TOKEN hunter2", "setnv TOKEN"),
        ("setnv -p TOKEN my hunter2", "setnv -p TOKEN"),
        ("SETENV TOKEN=my hunter2", "SETENV TOKEN"),
        ("setenv\tTOKEN=my hunter2", "setenv TOKEN"),
        ("unsetnv TOKEN hunter2", "unsetnv TOKEN"),
        ("export TOKEN=my hunter2", "export TOKEN"),
        ("nosuch some words", "nosuch some words"),
    ] {
        assert_eq!(said_of(typed), format!("unknown command: {said}"));
    }
}

/// A `=` in a value typed after the name alone, as base64 ends in, doesn't make
/// the value part of the name.
#[test]
fn a_setenv_with_no_equals_sign_after_its_name_is_refused() {
    let expected = "setenv: expected NAME=VALUE";
    for typed in ["setenv TOKEN hunter2==", "setenv -p TOKEN hunter2=="] {
        assert_eq!(said_of(typed), expected);
    }
    assert_eq!(said_of("set TOKEN hunter2=="), "unknown setting: TOKEN");
}
