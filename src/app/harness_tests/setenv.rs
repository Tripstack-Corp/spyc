//! `:setenv`: given `NAME=VALUE` it sets the variable for the project in
//! view, bare it asks, and with `-p` a saved session keeps it. What a program
//! started there sees is the evidence, so each test reads the variable back
//! from a tab.

use std::path::Path;
use std::time::Duration;

use super::jar_start::{end_stand_ins, short_dir};
use super::manifest_v2::read_manifest;
use super::projects_open::with_three;
use super::*;

/// What a tab started in `dir`, in the project in view, sees as `$name`:
/// `unset` when it has none.
fn seen_by_a_tab(app: &mut App, dir: &Path, name: &str) -> String {
    let out = dir.join(format!("{name}.seen"));
    let _ = std::fs::remove_file(&out);
    let cmd = seen_command(dir, name);
    assert!(app.open_landed_tab_in(&cmd, dir), "{:?}", app.flash_text());
    read_when_written(&out)
}

/// A command that writes what it sees as `$name` to `dir/<name>.seen`.
fn seen_command(dir: &Path, name: &str) -> String {
    let out = dir.join(format!("{name}.seen"));
    let script = format!(
        "printf %s \"${{{name}-unset}}\" > {tmp} && mv {tmp} {out}",
        tmp = crate::shell::shell_quote(&format!("{}.tmp", out.display())),
        out = crate::shell::shell_quote(&out.display().to_string()),
    );
    format!("sh -c {}", crate::shell::shell_quote(&script))
}

/// The file a [`crate::test_programs::writes_a_variable_leaving_a_job`]'s
/// job runs while it exists, made.
fn hold_in(dir: &Path) -> std::path::PathBuf {
    let hold = dir.join("hold");
    std::fs::write(&hold, "").unwrap();
    hold
}

fn read_when_written(out: &Path) -> String {
    let mut patience = crate::patience::Patience::new(format!("{} to be written", out.display()));
    loop {
        if let Ok(seen) = std::fs::read_to_string(out) {
            return seen;
        }
        patience.tick(|| format!("nothing wrote {}", out.display()));
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// [`read_when_written`], for a tab of `app`: if nothing writes `out`, the
/// hang guard says what the tab in view shows, where a start that was
/// refused says why.
fn read_when_shown(app: &mut App, out: &Path) -> String {
    let mut patience = crate::patience::Patience::new(format!("{} to be written", out.display()));
    loop {
        if let Ok(seen) = std::fs::read_to_string(out) {
            return seen;
        }
        app.drain_pane_output();
        patience.tick(|| {
            format!(
                "nothing wrote {}; the tab shows:\n{}",
                out.display(),
                shown(app)
            )
        });
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// The program of the tab in view, as a save names it.
fn first_program(app: &App) -> crate::pane::jar::JarProcess {
    let tabs = app.runtime.project().pane_tabs.as_ref().expect("a tab");
    let pid = tabs
        .active()
        .process_id()
        .expect("premise: the program runs");
    crate::pane::jar::process_of(pid).expect("premise: the program's start reads")
}

/// Wait for the exit of the program of the tab in view to be seen: by then
/// every process that held its terminal has closed it.
fn ended(app: &mut App) {
    crate::patience::until(
        "the tab's program to end",
        Duration::from_millis(20),
        || {
            app.drain_pane_output();
            app.runtime
                .project()
                .pane_tabs
                .as_ref()
                .is_some_and(|tabs| tabs.active().exit_status().is_some())
        },
    );
}

/// What the tab in view shows.
fn shown(app: &App) -> String {
    app.runtime.project().pane_tabs.as_ref().map_or_else(
        || "no tab".to_string(),
        |tabs| {
            tabs.active()
                .with_screen(crate::pane::engine::TerminalScreen::contents)
        },
    )
}

fn with_dir(test: impl FnOnce(&mut App, &Path)) {
    let tmp = short_dir();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        let mut app = App::test_app_in_jars(dir.clone(), &tmp);
        test(&mut app, &dir);
    });
}

#[test]
fn setenv_with_an_assignment_sets_it_without_asking() {
    with_dir(|app, dir| {
        let fx = app.dispatch_command("setenv SPYC_SETENV_ARG_TEST=1");
        assert!(fx.is_empty(), "{fx:?}");
        assert!(
            !matches!(app.state.mode, Mode::Prompting(_)),
            "a prompt opened for a value already given"
        );
        assert_eq!(app.flash_text(), Some("setenv SPYC_SETENV_ARG_TEST"));
        assert_eq!(seen_by_a_tab(app, dir, "SPYC_SETENV_ARG_TEST"), "1");
    });
}

/// The value is everything after the first `=`, spaces and `=` included.
#[test]
fn setenv_keeps_the_whole_value() {
    with_dir(|app, dir| {
        app.dispatch_command("setenv SPYC_SETENV_VALUE_TEST=a b=c");
        assert_eq!(seen_by_a_tab(app, dir, "SPYC_SETENV_VALUE_TEST"), "a b=c");
    });
}

#[test]
fn bare_setenv_asks_for_the_assignment() {
    let mut app = App::test_app(std::env::temp_dir());
    app.dispatch_command("setenv");
    assert!(
        matches!(
            app.state.mode,
            Mode::Prompting(Prompt {
                kind: PromptKind::SetEnv,
                ..
            })
        ),
        "no setenv prompt"
    );
}

#[test]
fn setenv_without_an_equals_sign_says_so() {
    with_dir(|app, dir| {
        app.dispatch_command("setenv SPYC_SETENV_NO_VALUE_TEST");
        assert!(!matches!(app.state.mode, Mode::Prompting(_)));
        assert_eq!(app.flash_text(), Some("setenv: expected NAME=VALUE"));
        assert_eq!(
            seen_by_a_tab(app, dir, "SPYC_SETENV_NO_VALUE_TEST"),
            "unset"
        );
    });
}

/// A variable is the project's: a tab in another project doesn't get it, and
/// one in its own still does after a trip away.
#[test]
fn a_variable_set_in_one_project_stays_out_of_another() {
    with_three(|t| {
        t.app.dispatch_command("setenv SPYC_SETENV_PROJECT_TEST=x");
        t.app.switch_project(t.y);
        let (y_home, x_home) = (t.y_home.clone(), t.x_home.clone());
        assert_eq!(
            seen_by_a_tab(&mut t.app, &y_home, "SPYC_SETENV_PROJECT_TEST"),
            "unset",
            "project y never set it"
        );
        t.app.switch_project(t.x);
        assert_eq!(
            seen_by_a_tab(&mut t.app, &x_home, "SPYC_SETENV_PROJECT_TEST"),
            "x"
        );
    });
}

/// The saved session file of `t`'s app, as JSON.
fn saved(t: &mut super::projects_open::Three) -> serde_json::Value {
    t.app.state.session_id = Some(9311);
    t.app.save_session();
    read_manifest(&t.home.parent().unwrap().join("state"), 9311)
}

/// The saved project homed at `home`.
fn saved_project<'a>(saved: &'a serde_json::Value, home: &Path) -> &'a serde_json::Value {
    saved["projects"]
        .as_array()
        .and_then(|ps| ps.iter().find(|p| p["home"] == serde_json::json!(home)))
        .unwrap_or_else(|| panic!("{} not saved: {saved:#}", home.display()))
}

/// `-p` saves the variable with its project, and says it is saved as plain
/// text; a project that saved none has no variables in the file.
#[test]
fn setenv_p_saves_the_variable_with_its_project() {
    with_three(|t| {
        t.app
            .dispatch_command("setenv -p SPYC_SETENV_SAVED_TEST=kept");
        let flash = t.app.flash_text().unwrap_or_default().to_owned();
        assert!(
            flash.starts_with("setenv SPYC_SETENV_SAVED_TEST: saved"),
            "{flash}"
        );
        assert!(flash.contains("plain text"), "{flash}");
        let x_home = t.x_home.clone();
        assert_eq!(
            seen_by_a_tab(&mut t.app, &x_home, "SPYC_SETENV_SAVED_TEST"),
            "kept"
        );
        let saved = saved(t);
        assert_eq!(
            saved_project(&saved, &t.x_home)["env"],
            serde_json::json!({"SPYC_SETENV_SAVED_TEST": "kept"}),
        );
        assert!(saved_project(&saved, &t.y_home).get("env").is_none());
    });
}

/// Without `-p` nothing reaches the file, and a plain `:setenv` of a saved
/// variable takes it back out: the last one says.
#[test]
fn plain_setenv_is_never_saved() {
    with_three(|t| {
        let x_home = t.x_home.clone();
        assert!(t.app.open_landed_tab_in("cat", &x_home));
        t.app.dispatch_command("setenv SPYC_SETENV_RUN_TEST=secret");
        t.app
            .dispatch_command("setenv -p SPYC_SETENV_FLIP_TEST=one");
        t.app.dispatch_command("setenv SPYC_SETENV_FLIP_TEST=two");
        let saved = saved(t);
        assert!(
            saved_project(&saved, &t.x_home).get("env").is_none(),
            "{saved:#}"
        );
        assert!(!saved.to_string().contains("secret"), "{saved:#}");
    });
}

/// A `-p` variable is reason enough to save a session, and autosave notices
/// it.
#[test]
fn a_saved_variable_alone_is_saved_and_autosaved() {
    with_three(|t| {
        let before = t.app.session_fingerprint();
        t.app.dispatch_command("setenv -p SPYC_SETENV_ALONE_TEST=1");
        assert_ne!(
            t.app.session_fingerprint(),
            before,
            "autosave would miss it"
        );
        let saved = saved(t);
        assert_eq!(
            saved_project(&saved, &t.x_home)["env"],
            serde_json::json!({"SPYC_SETENV_ALONE_TEST": "1"}),
        );
    });
}

/// spyc's own reads (`$EDITOR`, `$SHELL`, …) follow the project in view.
#[test]
fn spycs_own_reads_follow_the_project_in_view() {
    with_three(|t| {
        t.app.dispatch_command("setenv SPYC_SETENV_OWN_TEST=x");
        t.app.settle_env();
        assert_eq!(
            crate::envset::var("SPYC_SETENV_OWN_TEST").as_deref(),
            Some("x")
        );
        t.app.switch_project(t.y);
        assert_eq!(crate::envset::var("SPYC_SETENV_OWN_TEST"), None);
        t.app.switch_project(t.x);
        assert_eq!(
            crate::envset::var("SPYC_SETENV_OWN_TEST").as_deref(),
            Some("x")
        );
    });
}

/// `-r` gives a project its variables back before its tabs start, so a
/// restored tab sees them. The first spyc's tab leaves a job running past
/// its own end, as a program can, and the test lets it go and waits for the
/// program's end before it saves: a restore starts no tab beside what its
/// saved program left (#2034).
#[test]
fn a_restored_project_starts_its_tabs_with_its_variables() {
    let tmp = short_dir();
    let state_root = tmp.path().join("state");
    crate::state::with_state_root(&state_root, || {
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        let name = "SPYC_SETENV_RESTORED_TEST";
        let seen = dir.join(format!("{name}.seen"));
        let hold = hold_in(&dir);
        let mut app = App::test_app_in_jars(dir.clone(), &tmp);
        app.state.session_id = Some(9312);
        let command = crate::test_programs::writes_a_variable_leaving_a_job(name, &seen, &hold);
        assert!(app.open_landed_tab_in(&command, &dir));
        assert_eq!(read_when_written(&seen), "unset");
        let program = first_program(&app);
        std::fs::remove_file(&hold).unwrap();
        ended(&mut app);
        assert_eq!(
            crate::proc_group::left_of_exactly(program.pid, program.started, program.exact).pids,
            Vec::<u32>::new(),
            "premise: nothing of the first program runs"
        );
        app.save_session();
        std::fs::remove_file(&seen).unwrap();

        let mut saved = read_manifest(&state_root, 9312);
        saved["projects"][0]["env"] = serde_json::json!({ name: "back" });
        // As a quit that ended it says: one that ended by itself isn't run
        // again (#2788).
        saved["projects"][0]["tabs"][0]["program_state"] = "told_to_end".into();
        let mut manifest = crate::state::sessions::parse_manifest(saved).expect("parses");
        end_stand_ins(app, &mut manifest.projects[0].tabs);
        // A restore reads the file again: one that differs is a newer save.
        crate::state::sessions::save_session(&manifest).unwrap();
        let mut again = App::test_app_in_jars(dir.clone(), &tmp);
        again.restore_session(&manifest);
        again.land_starting_tabs();
        assert_eq!(read_when_shown(&mut again, &seen), "back");
        again.save_session();
        assert_eq!(
            read_manifest(&state_root, 9312)["projects"][0]["env"],
            serde_json::json!({ name: "back" }),
            "a restored variable stays saved"
        );
    });
}

/// `:unsetenv NAME` takes a variable back out of the project.
#[test]
fn unsetenv_removes_the_variable() {
    with_dir(|app, dir| {
        app.dispatch_command("setenv SPYC_SETENV_UNSET_TEST=1");
        app.dispatch_command("unsetenv SPYC_SETENV_UNSET_TEST");
        assert_eq!(app.flash_text(), Some("unsetenv SPYC_SETENV_UNSET_TEST"));
        assert_eq!(seen_by_a_tab(app, dir, "SPYC_SETENV_UNSET_TEST"), "unset");
    });
}

/// A tab whose program runs in a jar gets them too: the jar starts it.
#[test]
fn a_jarred_tab_gets_the_projects_variables() {
    use super::jar_start::{built_jar, jar_app};
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        app.dispatch_command("setenv SPYC_SETENV_JAR_TEST=jarred");
        assert_eq!(
            seen_by_a_tab(&mut app, dir.path(), "SPYC_SETENV_JAR_TEST"),
            "jarred"
        );
    });
}

/// No value reaches the session's event log on disk: not a plain
/// `:setenv`'s, not a `-p` one's, and not an assignment's that opens a tab's
/// command, whether the tab starts or restarts. The log keeps what happened,
/// so the names are there.
#[test]
fn no_value_reaches_the_event_log() {
    with_dir(|app, dir| {
        app.state.session_name = Some("setenv-log".into());
        app.start_event_log();
        app.dispatch_command("setenv SPYC_SETENV_LOG_PLAIN=hush-plain");
        app.dispatch_command("setenv -p SPYC_SETENV_LOG_SAVED=hush-saved");
        assert!(
            app.open_landed_tab_in("SPYC_SETENV_LOG_TAB=hush-tab cat", dir),
            "{:?}",
            app.flash_text()
        );
        app.restart_tab_now(0);
        app.land_started_pane();
        app.close_event_log();

        let log = dir.join("state/events/setenv-log.log");
        let text =
            std::fs::read_to_string(&log).unwrap_or_else(|e| panic!("{}: {e:#}", log.display()));
        for said in [
            "setenv SPYC_SETENV_LOG_PLAIN",
            "setenv SPYC_SETENV_LOG_SAVED",
            "tab started: SPYC_SETENV_LOG_TAB=",
            "restarted SPYC_SETENV_LOG_TAB=",
        ] {
            assert!(text.contains(said), "the log lost {said:?}:\n{text}");
        }
        assert!(!text.contains("hush"), "a value reached the log:\n{text}");
    });
}

/// Type `text` and Enter, each character a key, as the user does.
fn type_line(app: &mut App, text: &str) {
    for c in text.chars() {
        app.handle_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE))
            .unwrap();
    }
    app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE))
        .unwrap();
}

/// Every prompt history of `dir`'s state, as one text.
fn histories(dir: &Path) -> String {
    [
        "harness_h",
        "harness_ph",
        "harness_pch",
        "harness_jh",
        "harness_prh",
        "harness_ch",
    ]
    .iter()
    .map(|name| std::fs::read_to_string(dir.join("state").join(name)).unwrap_or_default())
    .collect()
}

/// A `:setenv` typed on the `:` line is kept in that line's history by
/// its name, so Up still finds it, and its value is in no file.
#[test]
fn the_command_history_keeps_a_setenv_without_its_value() {
    with_dir(|app, dir| {
        type_line(app, ":setenv SPYC_SETENV_HIST_CMD=hush-cmd");
        assert_eq!(seen_by_a_tab(app, dir, "SPYC_SETENV_HIST_CMD"), "hush-cmd");
        let kept = histories(dir);
        assert!(kept.contains("setenv SPYC_SETENV_HIST_CMD"), "{kept:?}");
        assert!(
            !kept.contains("hush"),
            "a value reached a history: {kept:?}"
        );
    });
}

/// Up on the `:` line recalls a kept `:setenv` by its name, which Enter
/// can't run as an assignment: the variable keeps its value.
#[test]
fn a_recalled_setenv_never_sets_its_placeholder() {
    with_dir(|app, dir| {
        type_line(app, ":setenv SPYC_SETENV_RECALL=hush-recall");
        let key = |code| KeyEvent::new(code, KeyModifiers::NONE);
        app.handle_key(key(KeyCode::Char(':'))).unwrap();
        app.handle_key(key(KeyCode::Up)).unwrap();
        let recalled = if let Mode::Prompting(p) = &app.state.mode {
            p.buffer.clone()
        } else {
            String::new()
        };
        assert!(
            recalled.starts_with("setenv SPYC_SETENV_RECALL"),
            "Up recalled {recalled:?}"
        );
        app.handle_key(key(KeyCode::Enter)).unwrap();
        assert_eq!(seen_by_a_tab(app, dir, "SPYC_SETENV_RECALL"), "hush-recall");
    });
}

/// What is typed at a bare `:setenv`'s prompt is kept in no history: the
/// prompt has no line editor, so nothing records it.
#[test]
fn a_bare_setenvs_answer_is_kept_in_no_history() {
    with_dir(|app, dir| {
        type_line(app, ":setenv");
        assert!(matches!(app.state.mode, Mode::Prompting(_)), "no prompt");
        type_line(app, "SPYC_SETENV_HIST_BARE=hush-bare");
        assert_eq!(
            seen_by_a_tab(app, dir, "SPYC_SETENV_HIST_BARE"),
            "hush-bare"
        );
        let kept = histories(dir);
        assert!(
            !kept.contains("hush"),
            "a value reached a history: {kept:?}"
        );
    });
}
