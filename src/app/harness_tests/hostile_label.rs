//! #1868: a tab's label a program supplied, hostile here: escapes, format
//! characters and hundreds of columns. It is kept as given, and each place
//! that shows it shows it escaped and cut.

use super::jar_start::{built_jar, end, jar_app, land, short_dir, tabs};
use super::*;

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
fn relabelled(dir: &std::path::Path, label: &str) -> App {
    let mut app = App::test_app(dir.to_path_buf());
    assert!(app.open_pane_tab_in("cat", dir));
    app.runtime
        .project_mut()
        .pane_tabs
        .as_mut()
        .unwrap()
        .active_info_mut()
        .relabel(label);
    app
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

/// A status report's answer names the tab cleaned.
#[test]
fn a_status_reports_answer_names_the_tab_cleaned() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        let mut app = relabelled(&dir, &hostile());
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
        shown_cleaned(&message);
    });
}

/// A scope claim keeps its tab's label as given, and `:agent registry`
/// shows it cleaned.
#[test]
fn agent_registry_shows_a_claims_tab_cleaned() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        let label = hostile();
        let mut app = relabelled(&dir, &label);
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

/// What a quit says of each jar names its tab cleaned and cut.
#[test]
fn a_quit_names_each_jars_tab_cleaned() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        let app = relabelled(&dir, &hostile());
        let named: Vec<String> = app.jar_hosts().map(|(what, _)| what).collect();
        assert_eq!(named.len(), 1, "{named:?}");
        shown_cleaned(&named[0]);
    });
}

/// A tab's end is noted with its label cleaned and cut, and how it ended.
#[test]
fn a_tabs_end_is_noted_with_its_label_cleaned() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        let mut app = App::test_app(dir.clone());
        assert!(app.open_pane_tab_in("true", &dir));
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
        assert!(noted.contains(" [exited "), "{noted}");
    });
}