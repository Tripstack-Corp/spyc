//! #2677: an error stays on the flash line until a frame has shown it. A notice
//! that comes before that is kept in `:events` alone.

use super::clicks::drawn;
use super::*;
use crate::mcp_cmd::McpCommand;

const FAILED: &str = "put: no space left on device";

fn with_app(test: impl FnOnce(&mut App, &std::path::Path)) {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        let mut app = App::test_app(dir.clone());
        app.view.term_size = (100, 30);
        test(&mut app, &dir);
    });
}

/// A frame as the loop draws one. Returns what it shows.
fn frame(app: &mut App) -> String {
    let buf = drawn(app);
    app.note_flash_drawn();
    let cells = (0..buf.area.height).flat_map(|y| (0..buf.area.width).map(move |x| (x, y)));
    cells.map(|at| buf[at].symbol().to_owned()).collect()
}

fn noted(app: &mut App) -> Vec<String> {
    app.settle_events();
    app.state.events.iter().map(|e| e.text.clone()).collect()
}

/// Each kind of notice leaves an error no frame has shown, and takes its place
/// once one has.
#[test]
fn a_notice_waits_for_the_error_to_be_drawn() {
    type Raise = fn(&mut state::AppState);
    let notices: [(&str, Raise); 3] = [
        ("a notice", |s| s.flash_info("a notice")),
        ("a hint", |s| s.flash_hint("a hint")),
        ("work starting", |s| s.flash_progress("work starting")),
    ];
    for (says, raise) in notices {
        with_app(|app, _| {
            app.state.flash_error(FAILED);
            raise(&mut app.state);
            assert_eq!(app.flash_text(), Some(FAILED), "{says}");
            assert!(frame(app).contains(FAILED), "{says}: the error is drawn");
            raise(&mut app.state);
            assert_eq!(app.flash_text(), Some(says), "drawn once, it gives way");
        });
    }
}

/// The notice that didn't show is in `:events`, after the error.
#[test]
fn the_notice_that_did_not_show_is_in_the_event_log() {
    with_app(|app, _| {
        app.state.flash_error(FAILED);
        app.state.flash_info("a notice");
        assert_eq!(app.flash_text(), Some(FAILED));
        assert_eq!(noted(app), [FAILED, "a notice"]);
    });
}

/// An error still up as the loop starts is noted once, and one from before
/// there was a session to note it in is too.
#[test]
fn an_error_from_the_start_is_in_the_event_log_once() {
    with_app(|app, _| {
        app.state.flash_error(FAILED);
        app.state.flash_info("a notice");
        app.start_event_log();
        assert_eq!(noted(app), [FAILED, "a notice"]);

        app.state.events = state::EventLog::starting("spyc started", Some(FAILED));
        assert_eq!(noted(app), ["spyc started", FAILED]);
    });
}

/// The notices #2677 names, as the loop raises them.
#[test]
fn the_named_notices_leave_the_error() {
    let large = || crate::app::watch::WatchNote::TooLarge("/srv/large".into());
    with_app(|app, _| {
        app.state.flash_error(FAILED);
        app.runtime.watch_notes.land(large());
        app.apply_watch_notes();
        assert_eq!(app.flash_text(), Some(FAILED), "too many folders");
    });
    let calls: [fn() -> McpCommand; 2] = [
        || McpCommand::ClearPicks,
        || McpCommand::SetFilter {
            pattern: Some("*.rs".into()),
        },
    ];
    for call in calls {
        with_app(|app, _| {
            app.state.flash_error(FAILED);
            app.execute_mcp_command(call());
            assert_eq!(app.flash_text(), Some(FAILED));
            assert!(
                noted(app).iter().any(|e| e.starts_with("[mcp]")),
                "the note is kept"
            );
        });
    }
}

/// A notice from work done in another project, open or closed, waits too, and
/// an error from there is seen before the notice that follows it.
#[test]
fn a_landing_elsewhere_leaves_the_error() {
    with_app(|app, dir| {
        let other = dir.join("other");
        std::fs::create_dir(&other).unwrap();
        let other = app.add_test_project(&other);
        app.state.flash_error(FAILED);
        app.land_in(other, |app| app.state.flash_info("copied"));
        assert_eq!(app.flash_text(), Some(FAILED), "from an open project");
        app.land_closed(other, |app| app.state.flash_info("copied"));
        assert_eq!(app.flash_text(), Some(FAILED), "from a closed one");

        app.land_in(other, |app| app.state.flash_error("copy: it is gone"));
        app.state.flash_info("a notice");
        let shown = app.flash_text().unwrap_or_default();
        assert!(shown.ends_with("copy: it is gone"), "{shown}");
    });
}

/// A pager over the flash line keeps an error from being seen, and one that
/// leaves the line in sight doesn't.
#[test]
fn an_error_behind_a_pager_has_not_been_drawn() {
    for covers in [true, false] {
        with_app(|app, _| {
            let mut pager = PagerView::new_plain("log", vec!["x".into()]);
            pager.full_width = covers;
            app.view.project_mut().pager = Some(pager);
            app.state.flash_error(FAILED);
            assert_eq!(frame(app).contains(FAILED), !covers, "premise");
            app.state.flash_info("a notice");
            let shown = if covers { FAILED } else { "a notice" };
            assert_eq!(app.flash_text(), Some(shown));
        });
    }
}

/// A question on the flash line, or a terminal too small for one, hides it.
#[test]
fn an_error_with_no_line_to_show_on_has_not_been_drawn() {
    with_app(|app, _| {
        let asks = Prompt::simple(PromptKind::PatternPick, "pick: ");
        app.state.mode = Mode::Prompting(asks);
        app.state.flash_error(FAILED);
        assert!(
            !frame(app).contains(FAILED),
            "premise: the question is there"
        );
        app.state.mode = Mode::Normal;
        app.state.flash_info("a notice");
        assert_eq!(app.flash_text(), Some(FAILED), "behind a question");

        app.view.term_size = (8, 2);
        assert!(!frame(app).contains(FAILED), "premise: too small");
        app.view.term_size = (100, 30);
        app.state.flash_info("a notice");
        assert_eq!(app.flash_text(), Some(FAILED), "too small a terminal");
    });
}

/// An error too long for its row, or of two lines, is drawn all the same.
#[test]
fn an_error_cut_by_its_row_has_been_drawn() {
    for error in [format!("{FAILED} {}", "x".repeat(300)), "a\nb".into()] {
        with_app(|app, _| {
            app.state.flash_error(error);
            frame(app);
            app.state.flash_info("a notice");
            assert_eq!(app.flash_text(), Some("a notice"));
        });
    }
}

/// The next error takes an error's place at once, and a key clears one.
#[test]
fn another_error_replaces_it_and_a_key_clears_it() {
    with_app(|app, _| {
        app.state.flash_error(FAILED);
        app.state.flash_error("the next");
        assert_eq!(app.flash_text(), Some("the next"));
        app.handle_key(key('j')).unwrap();
        assert_ne!(app.flash_text(), Some("the next"));
        app.state.flash_info("a notice");
        assert_eq!(app.flash_text(), Some("a notice"));
    });
}

/// The loop's own frame counts: `render_frame` says that it drew the flash.
#[test]
fn the_loops_frame_counts_as_one() {
    let run = crate::guard_support::production_half(include_str!("../run.rs"));
    let at = run.find("fn render_frame(").expect("render_frame");
    let body = &run[at..];
    let body = &body[..body.find("\n    }\n").expect("its end")];
    let flushed = body.find("terminal.backend_mut())?;").expect("its flush");
    assert!(
        body[flushed..].contains("self.note_flash_drawn();"),
        "a frame that is written marks the flash drawn"
    );
}
