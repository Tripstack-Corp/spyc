//! #1868: a tab's label a program supplied, hostile here: escapes, format
//! characters and hundreds of columns. It is kept as given, and each place
//! that shows it shows it escaped and cut.

use super::jar_start::{built_jar, end, end_stand_ins, jar_app, land, short_dir, tabs};
use super::*;
use crate::pane::jar::test_dir::TestDir;

/// Escapes, a C1 CSI, a bidi override, a zero-width space, an isolate,
/// combining marks and wide characters.
const HOSTILE: &str = "\u{1b}]0;pwn\u{7}\u{1b}[2J\u{9b}31m\u{202e}\u{200b}\u{2066}evil e\u{301}\u{301} \u{6f22}\u{5b57}\u{6f22}\u{5b57}";

/// [`HOSTILE`] and 220 more columns.
fn hostile() -> String {
    format!("{HOSTILE}{}", "x".repeat(220))
}

/// A character shown text never holds as itself.
fn raw(c: char) -> bool {
    c.is_control() || spyc_jar::clean::unseen(c)
}

/// `text` shows [`hostile`] escaped, never as itself, and cut.
fn shown_cleaned(text: &str) {
    assert!(!text.chars().any(raw), "the label shows raw: {text:?}");
    assert!(
        text.contains(r"\u{1b}]0;pwn"),
        "the label shows escaped: {text:?}"
    );
    assert!(
        !text.contains(&"x".repeat(80)),
        "the label shows uncut: {text:?}"
    );
}

/// An app with a `cat` tab in `dir`, labelled `label`.
fn relabelled(jars: &TestDir, dir: &std::path::Path, label: &str) -> App {
    let mut app = App::test_app_in_jars(dir.to_path_buf(), jars);
    assert!(app.open_landed_tab_in("cat", dir));
    relabel(&mut app, label);
    app
}

/// Label the active tab `label`.
fn relabel(app: &mut App, label: &str) {
    app.runtime
        .project_mut()
        .pane_tabs
        .as_mut()
        .unwrap()
        .active_info_mut()
        .relabel(label);
}

/// A path holding [`HOSTILE`], hundreds of columns long, ending in its
/// program's name.
fn hostile_path() -> String {
    format!("/tmp/{HOSTILE}/{}/bin/\u{202e}tool", "d".repeat(220))
}

fn width(text: &str) -> usize {
    unicode_width::UnicodeWidthStr::width(text)
}

/// The rows of `app` drawn `w` by `h`.
fn screen(app: &mut App, w: u16, h: u16) -> Vec<String> {
    let mut terminal =
        ratatui::Terminal::new(ratatui::backend::TestBackend::new(w, h)).expect("a terminal");
    terminal.draw(|f| app.render(f)).expect("a frame");
    let buf = terminal.backend().buffer();
    (0..h)
        .map(|y| (0..w).map(|x| buf[(x, y)].symbol().to_string()).collect())
        .collect()
}

/// A report from spyc's status hook on Claude's `payload`.
fn hook(app: &mut App, status: &str, payload: &serde_json::Value) {
    let kept = crate::agent::status_hook::read_payload(payload.to_string().as_bytes())
        .expect("a hook payload");
    let answer = app.execute_mcp_command(crate::mcp_cmd::McpCommand::ReportStatus {
        pane_id: None,
        pane: None,
        status: status.into(),
        ttl_ms: None,
        note: None,
        session_id: Some("session-1".into()),
        claude_home: None,
        claude_credential: None,
        hook_event: crate::agent::status_hook::StatusHookEvent::from_payload(&kept),
    });
    assert!(
        matches!(answer, crate::mcp_cmd::McpResponse::Ok { .. }),
        "{answer:?}"
    );
}

/// `:detach tab` refused for want of a save names the tab cleaned.
#[test]
fn detach_tab_names_the_tab_cleaned() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        assert!(app.open_pane_tab_in("cat", dir.path()));
        land(&mut app);
        tabs(&mut app).active_info_mut().relabel(&hostile());
        // A file where the sessions directory goes, so the save fails.
        std::fs::write(dir.path().join("sessions"), "in the way").unwrap();
        app.detach_tab("");
        let flash = app.flash_text().unwrap_or_default().to_string();
        end(&mut app);
        shown_cleaned(&flash);
    });
}

/// A status report's answer names the tab whole, as given: nothing in an
/// MCP answer is cut, and `mcp::answer` cleans it on its way out (#1977,
/// `app::harness_tests::mcp_answers`).
#[test]
fn a_status_reports_answer_names_the_tab_whole() {
    let tmp = short_dir();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        let label = hostile();
        let mut app = relabelled(&tmp, &dir, &label);
        let answer = app.execute_mcp_command(crate::mcp_cmd::McpCommand::ReportStatus {
            pane_id: None,
            pane: None,
            status: "working".into(),
            ttl_ms: None,
            note: None,
            session_id: None,
            claude_home: None,
            claude_credential: None,
            hook_event: None,
        });
        let crate::mcp_cmd::McpResponse::Ok { message } = answer else {
            panic!("{answer:?}");
        };
        assert!(message.contains(&label), "{message:?}");
    });
}

/// A scope claim keeps its tab's label as given, and `:agent registry`
/// shows it cleaned.
#[test]
fn agent_registry_shows_a_claims_tab_cleaned() {
    let tmp = short_dir();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        let label = hostile();
        let mut app = relabelled(&tmp, &dir, &label);
        let answer = app.execute_mcp_command(crate::mcp_cmd::McpCommand::RegisterScope {
            pane_id: None,
            pane: None,
            paths: vec!["src/lib.rs".into()],
            intent: "editing".into(),
            pr: None,
            note: None,
        });
        assert!(
            matches!(answer, crate::mcp_cmd::McpResponse::Ok { .. }),
            "{answer:?}"
        );
        assert_eq!(
            app.state.scope_registry[0].owner_label, label,
            "stored as given"
        );
        let _ = super::super::commands::cmd_agent(&mut app, "registry");
        let view = app.view.project().pager.as_ref().expect("a pager opened");
        let lines: Vec<String> = view.lines.iter().map(ToString::to_string).collect();
        let claim = lines
            .iter()
            .find(|l| l.starts_with("[1] "))
            .unwrap_or_else(|| panic!("no claim listed: {lines:#?}"));
        shown_cleaned(claim);
    });
}

/// A tab's label is kept as given and shown only cleaned and cut.
#[test]
fn a_tab_label_is_kept_as_given_and_shown_cleaned() {
    let label = crate::pane::tabs::TabLabel::new(hostile());
    assert_eq!(
        label.as_given(crate::pane::tabs::AsGiven::ForTest),
        hostile(),
        "kept as given"
    );
    shown_cleaned(&label.shown());
}

/// `^a j` names the tab it gives the keyboard to cleaned and cut.
#[test]
fn a_focus_hint_names_the_tab_cleaned() {
    let tmp = short_dir();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        let mut app = relabelled(&tmp, &dir, &hostile());
        app.set_pane_focus(false);
        app.state.flash = None;
        app.apply(&crate::keymap::Action::PaneFocusDown)
            .expect("`^a j` applies");
        assert!(
            app.state.pane_focused(),
            "premise: the pane has the keyboard"
        );
        let flash = app.flash_text().unwrap_or_default().to_string();
        assert!(flash.starts_with("focus: "), "premise: {flash:?}");
        shown_cleaned(&flash);
    });
}

/// `^a .` titles the tab's menu with its label cleaned and cut.
#[test]
fn a_tabs_menu_is_titled_with_its_label_cleaned() {
    let tmp = short_dir();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        let mut app = relabelled(&tmp, &dir, &hostile());
        app.view.term_size = (200, 50);
        app.open_tab_menu();
        let title = app
            .view
            .chord_hint
            .as_ref()
            .map_or_default(|hint| hint.title.clone());
        assert!(title.ends_with(" · ? all keys"), "premise: {title:?}");
        shown_cleaned(&title);
    });
}

/// What a quit says of each jar names its tab cleaned and cut.
#[test]
fn a_quit_names_each_jars_tab_cleaned() {
    let tmp = short_dir();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        let app = relabelled(&tmp, &dir, &hostile());
        let named: Vec<String> = app.jar_hosts().map(|(what, _)| what).collect();
        assert_eq!(named.len(), 1, "{named:?}");
        shown_cleaned(&named[0]);
    });
}

/// A tab's end is noted with its label cleaned and cut, and how it ended.
#[test]
fn a_tabs_end_is_noted_with_its_label_cleaned() {
    let tmp = short_dir();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        let mut app = App::test_app_in_jars(dir.clone(), &tmp);
        assert!(app.open_landed_tab_in("true", &dir));
        app.runtime
            .project_mut()
            .pane_tabs
            .as_mut()
            .unwrap()
            .active_info_mut()
            .relabel(&hostile());
        let ended = |app: &App| {
            app.state
                .events
                .iter()
                .find(|e| e.text.starts_with("tab ended"))
                .map(|e| e.text.clone())
        };
        super::jar_start::eventually("the tab's end is noted", || {
            app.drain_pane_output();
            app.settle_events();
            ended(&app).is_some()
        });
        let noted = ended(&app).expect("noted");
        shown_cleaned(&noted);
        assert!(noted.ends_with(" (exited 0)"), "{noted}");
    });
}

/// The tab bar shows a hostile label, and a path's, escaped and cut to 60
/// columns, a path keeping its end, in scroll mode's capitals too.
#[test]
fn the_tab_bar_shows_a_hostile_label_cleaned_and_cut() {
    let tmp = short_dir();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        for label in [hostile(), hostile_path()] {
            let mut app = relabelled(&tmp, &dir, &label);
            let tabs = app.runtime.project().pane_tabs.as_ref().unwrap();
            assert_eq!(
                tabs.active_info()
                    .label
                    .as_given(crate::pane::tabs::AsGiven::ForTest),
                label,
                "stored as given"
            );
            for scrolling in [false, true] {
                let cell =
                    &crate::app::mouse::tab_hit::tab_layout(tabs, scrolling, 400, |_| false)[0];
                let drawn = cell.label_text.trim().to_owned();
                assert!(!drawn.chars().any(raw), "shown raw: {drawn:?}");
                assert!(width(&drawn) <= 60, "{} columns: {drawn}", width(&drawn));
                assert!(
                    drawn.to_lowercase().contains(r"\u{"),
                    "not escaped: {drawn}"
                );
            }
            let rows = screen(&mut app, 200, 40);
            assert!(!rows.concat().chars().any(raw), "drawn raw");
            let bar = rows
                .iter()
                .find(|row| row.contains("[1]"))
                .expect("the tab bar's row");
            assert!(bar.contains(r"\u{"), "{bar}");
            if label.contains('/') {
                assert!(bar.contains(r"\u{202e}tool"), "a path keeps its end: {bar}");
            }
        }
    });
}

/// A saved session keeps the label as given, in the manifest and the file,
/// and the `-r` picker's row shows it cleaned and cut.
#[test]
fn a_saved_session_keeps_the_label_and_the_picker_shows_it_cleaned() {
    let tmp = short_dir();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        let label = hostile();
        let mut app = relabelled(&tmp, &dir, &label);
        let mut saved = app.build_manifest();
        left_by_a_gone_spyc(&mut saved);
        assert_eq!(saved.projects[0].tabs[0].label, label, "the manifest");
        crate::state::sessions::save_session(&saved).unwrap();
        let newest = crate::state::sessions::load_manifests()
            .into_iter()
            .max_by_key(|m| m.epoch_secs)
            .expect("saved");
        assert_eq!(newest.projects[0].tabs[0].label, label, "the file");
        let mut viewer = App::test_app(dir);
        viewer.view.term_size = (200, 40);
        viewer.show_session_picker();
        let lines: Vec<String> = viewer
            .view
            .project()
            .pager
            .as_ref()
            .expect("the picker")
            .lines
            .iter()
            .map(ToString::to_string)
            .collect();
        let row = lines
            .iter()
            .find(|line| line.contains(r"\u{1b}"))
            .unwrap_or_else(|| panic!("no row shows the label escaped: {lines:#?}"));
        assert!(!row.contains(&"x".repeat(80)), "shown uncut: {row}");
        for line in &lines {
            assert!(!line.chars().any(raw), "shown raw: {line:?}");
            assert!(width(line) <= 200, "{} columns", width(line));
        }
        assert!(!screen(&mut viewer, 200, 40).concat().chars().any(raw));
    });
}

/// `spyc -r` brings the label back as given, however long, and
/// `get_spyc_context` answers it so.
#[test]
fn a_restore_brings_the_label_back_as_given() {
    let tmp = short_dir();
    let dir = std::fs::canonicalize(tmp.path()).unwrap();
    for (i, label) in [hostile(), hostile_path(), "x".repeat(5000)]
        .into_iter()
        .enumerate()
    {
        crate::state::with_state_root(&dir.join(format!("state-{i}")), || {
            let mut app = App::test_app_in_jars(dir.clone(), &tmp);
            assert!(app.open_landed_tab_in("cat", &dir));
            relabel(&mut app, &label);
            let mut saved = app.build_manifest();
            left_by_a_gone_spyc(&mut saved);
            crate::state::sessions::save_session(&saved).unwrap();
            let mut newest = crate::state::sessions::load_manifests()
                .into_iter()
                .max_by_key(|m| m.epoch_secs)
                .expect("saved");
            end_stand_ins(app, &mut newest.projects[0].tabs);
            // A restore reads the file again: one that differs is a newer save.
            crate::state::sessions::save_session(&newest).unwrap();
            let mut back = App::test_app_in_jars(dir.clone(), &tmp);
            back.restore_session(&newest);
            back.land_starting_tabs();
            let tabs = back.runtime.project().pane_tabs.as_ref().expect("restored");
            assert_eq!(
                tabs.tabs()[0]
                    .info
                    .label
                    .as_given(crate::pane::tabs::AsGiven::ForTest),
                label,
                "restored as given"
            );
            let id = tabs.tabs()[0].info.id.clone();
            let project = back.state.active;
            let answer = back.execute_mcp_command(crate::mcp_cmd::McpCommand::CallerContext {
                pane_id: Some(id),
                project,
            });
            let crate::mcp_cmd::McpResponse::Ok { message } = answer else {
                panic!("{answer:?}");
            };
            let context: serde_json::Value = serde_json::from_str(&message).unwrap();
            assert_eq!(
                context["pane"]["label"],
                label.as_str(),
                "answered as given"
            );
        });
    }
}

/// When the active tab's report landed.
fn reported_at(app: &mut App) -> std::time::Instant {
    tabs(app)
        .active_info()
        .reported
        .as_ref()
        .expect("a report")
        .at
}

/// A blocked agent's ping names its tab cleaned.
#[test]
fn a_ping_names_the_tab_cleaned() {
    let tmp = short_dir();
    crate::state::with_state_root(tmp.path(), || {
        let mut app = super::agent_readiness::agent_app(&tmp, tmp.path(), "claude");
        tabs(&mut app).active_info_mut().relabel(&hostile());
        let prompt = serde_json::json!({"hook_event_name": "UserPromptSubmit", "prompt": "p"});
        hook(&mut app, "working", &prompt);
        let at = reported_at(&mut app);
        let _ = app.settle_agent_activity(at, &mut RunCtx::for_test());
        let asks = serde_json::json!({"hook_event_name": "PermissionRequest", "tool_name": "Bash"});
        hook(&mut app, "blocked", &asks);
        let at = reported_at(&mut app);
        let (_, effects) = app.settle_agent_activity(at, &mut RunCtx::for_test());
        let ping = effects
            .iter()
            .find_map(|fx| match fx {
                Effect::Notify {
                    system: Some((summary, _)),
                    ..
                } => Some(summary.clone()),
                Effect::Notify {
                    osc9: Some(line), ..
                } => Some(line.clone()),
                _ => None,
            })
            .expect("a ping");
        shown_cleaned(&ping);
    });
}

/// An agent's MCP connection is noted with its tab cleaned and cut.
#[test]
fn an_mcp_connection_is_noted_with_its_tab_cleaned() {
    let tmp = short_dir();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        let mut app = relabelled(&tmp, &dir, &hostile());
        let id = tabs(&mut app).active_info().id.clone();
        app.execute_mcp_command(crate::mcp_cmd::McpCommand::ConnectionInitialized {
            conn: 7,
            pane_id: Some(id),
        });
        app.settle_events();
        let noted = app
            .state
            .events
            .iter()
            .find(|e| e.text.starts_with("MCP: "))
            .map(|e| e.text.clone())
            .expect("the connection is noted");
        shown_cleaned(&noted);
    });
}

/// [`HOSTILE`] and 100 more columns, short enough to name a file.
fn hostile_file() -> String {
    format!("{HOSTILE}{}", "x".repeat(100))
}

/// The title of the menu open in `app`.
fn menu_title(app: &App) -> String {
    app.view
        .chord_hint
        .as_ref()
        .map_or_default(|hint| hint.title.clone())
}

/// #1976: `.` titles a file's menu with its name cleaned and cut, and a click
/// on the bar's project its menu with the project's.
#[test]
fn a_files_and_a_projects_menu_are_titled_with_their_names_cleaned() {
    use crate::ui::status_segments::StatusSegment;
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let dir = std::fs::canonicalize(tmp.path())
            .unwrap()
            .join(hostile_file());
        std::fs::create_dir(&dir).unwrap();
        // A file's name is cut to its end, where the extension is.
        let file = format!("{}\u{1b}]0;pwn\u{202e}", "x".repeat(100));
        std::fs::write(dir.join(file), "").unwrap();
        let mut app = App::test_app(dir);
        app.view.term_size = (200, 50);
        app.state.refresh_listing();
        app.open_entry_menu();
        shown_cleaned(&menu_title(&app));
        app.open_status_menu(StatusSegment::Project);
        shown_cleaned(&menu_title(&app));
    });
}

/// #1978: a flash from a project out of view leads with that project's name
/// cleaned and cut: a worker's result, one for a project closed since, and a
/// result dropped.
#[test]
fn a_flash_from_another_project_names_it_cleaned() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let base = std::fs::canonicalize(tmp.path()).unwrap();
        let home = base.join(hostile_file());
        std::fs::create_dir(&home).unwrap();
        let mut app = App::test_app(base);
        let other = app.add_test_project(&home);
        let flash = |app: &App| app.flash_text().unwrap_or_default().to_owned();

        app.land_in(other, |app| app.state.flash_info("done"));
        assert!(flash(&app).ends_with(": done"), "premise: {}", flash(&app));
        shown_cleaned(&flash(&app));

        app.drop_landing(other, "nothing was sent");
        shown_cleaned(&flash(&app));
        app.state.note_flash_drawn();

        app.remove_test_project(other);
        app.land_closed(other, |app| app.state.flash_info("done"));
        assert!(flash(&app).ends_with(": done"), "premise: {}", flash(&app));
        shown_cleaned(&flash(&app));
    });
}

/// A joined emoji (woman technologist) and a Persian word, as names hold them.
const JOINED: &str =
    "\u{1F469}\u{200D}\u{1F4BB} \u{645}\u{6CC}\u{200C}\u{62E}\u{648}\u{627}\u{647}\u{645}";

/// A zero-width joiner between letters or emoji is part of the name: a file's
/// and a project's menu titles, and the project a flash leads with, show it as
/// it is.
#[test]
fn a_joiner_inside_a_name_shows_as_it_is() {
    use crate::ui::status_segments::StatusSegment;
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let base = std::fs::canonicalize(tmp.path()).unwrap();
        let dir = base.join(JOINED);
        std::fs::create_dir(&dir).unwrap();
        let file = format!("{JOINED}.txt");
        std::fs::write(dir.join(&file), "").unwrap();
        let mut app = App::test_app(dir.clone());
        app.view.term_size = (200, 50);
        app.state.refresh_listing();
        let mut raw = Vec::new();
        app.open_entry_menu();
        raw.push((menu_title(&app), file));
        app.open_status_menu(StatusSegment::Project);
        raw.push((menu_title(&app), JOINED.to_owned()));

        let mut app = App::test_app(base);
        let other = app.add_test_project(&dir);
        let flash = |app: &App| app.flash_text().unwrap_or_default().to_owned();
        app.land_in(other, |app| app.state.flash_info("done"));
        raw.push((flash(&app), format!("{JOINED}: done")));
        app.drop_landing(other, "nothing was sent");
        raw.push((flash(&app), format!("{JOINED}: nothing was sent")));
        app.state.note_flash_drawn();
        app.remove_test_project(other);
        app.land_closed(other, |app| app.state.flash_info("done"));
        raw.push((flash(&app), format!("{JOINED}: done")));

        // A menu's title goes on after the name.
        raw.retain(|(shown, name)| !shown.starts_with(name));
        assert!(raw.is_empty(), "(shown, name): {raw:?}");
    });
}
