//! What happens while a smaller size is held back from a program (`Pane::fit`): what the
//! pane shows, and what else the user does meanwhile.

use super::jar_start::{built_jar, eventually, jar_app, land, short_dir, shows, tabs};
use super::pane_sizes::{SPLIT, frame, shown, told, with_tabs};
use super::*;
use crate::state::sessions::AgentKind;
use ratatui::layout::Position;
use ratatui::{Terminal, backend::TestBackend};
use std::path::Path;
use std::time::Duration;

/// Have `app` hold smaller sizes, as one whose loop runs does.
fn holds_sizes(app: &mut App) {
    let (loop_wake, _) = std::sync::mpsc::channel();
    app.runtime.pane_wake_tx = Some(loop_wake);
}

/// Every size held by now is told.
fn tell_held(app: &mut App) {
    let later = RunCtx::for_test().last_refresh + Duration::from_secs(1);
    app.tell_rested_sizes(later);
}

/// The size tab `index`'s program was last told.
fn has(app: &mut App, index: usize) -> (u16, u16) {
    tabs(app).tabs()[index].pane.host.last_size
}

/// The pane's rows as a frame draws them, and where that puts the cursor.
fn drawn(app: &mut App) -> (Vec<String>, Position) {
    let (cols, rows) = app.view.term_size;
    let mut terminal = Terminal::new(TestBackend::new(cols, rows)).unwrap();
    terminal.draw(|f| app.render(f)).unwrap();
    let cursor = terminal.get_cursor_position().unwrap();
    let area = ratatui::layout::Rect::new(0, 0, cols, rows);
    let pane = app.frame_layout(area).pane.expect("a pane is drawn");
    let buffer = terminal.backend().buffer();
    let row = |y| {
        let cells = (pane.left()..pane.right()).map(|x| buffer[(x, y)].symbol());
        cells.collect::<String>().trim_end().to_string()
    };
    ((pane.top()..pane.bottom()).map(row).collect(), cursor)
}

/// The rows shown as a size is held are those the pane has once it is told, so a drag
/// doesn't take a prompt on the last row away and bring it back.
#[test]
fn a_pane_whose_size_is_held_shows_the_rows_it_keeps() {
    let screens = [
        (99, ""),
        (99, "\x1b[H"),
        (3, ""),
        (3, "\x1b[H"),
        (3, "\x1b[20H"),
    ];
    for start in ["\x1b[?1049h", ""] {
        for (lines, end) in screens {
            with_tabs(|app, dir| {
                holds_sizes(app);
                app.state.active_project_mut().vsplit = None;
                app.state.active_project_mut().focus = state::Focus::Pane;
                let (rows, _) = app.tab_start_size(AgentKind::Other, false);
                let lines: Vec<_> = (0..rows.min(lines)).map(|n| format!("row {n}")).collect();
                let screen = format!("{start}{}{end}", lines.join("\r\n"));
                std::fs::write(dir.join("screen"), screen).unwrap();
                assert!(app.open_landed_tab_in("cat screen -", dir), "it opens");
                shows(app, lines.last().unwrap());
                frame(app);
                app.handle_resize(120, 30);
                let held = drawn(app);
                assert_eq!(has(app, 2).0, rows, "premise: held");
                tell_held(app);
                let kept = drawn(app);
                assert_eq!(has(app, 2), shown(app));
                let what = format!("{start:?}, {} lines, {end:?}", lines.len());
                assert_eq!(held.0, kept.0, "{what}");
                if end.is_empty() {
                    assert_eq!(held.1, kept.1, "{what}: the cursor");
                }
            });
        }
    }
}

/// Whatever else is done as a size is held, each program ends up with its pane's.
#[test]
fn each_program_has_its_panes_size_whatever_is_done_during_a_hold() {
    type Change = fn(&mut App, &Path);
    let changes: [(&str, Change); 9] = [
        ("nothing", |_, _| {}),
        ("the pane zoomed", |app, _| {
            app.state.active_project_mut().focus = state::Focus::Pane;
            app.toggle_pane_zoom();
        }),
        ("the split closed", |app, _| {
            app.state.active_project_mut().vsplit = None;
        }),
        ("a narrower split", |app, _| {
            let split = app.state.active_project_mut().vsplit.as_mut();
            split.expect("a split").width_pct = SPLIT.width_pct - 20;
        }),
        ("an overlay opened", |app, _| {
            app.spawn_top_overlay("cat", Path::new("a.txt"));
        }),
        ("the tab closed", |app, _| app.close_active_tab_now()),
        ("a tab opened", |app, dir| {
            assert!(app.open_landed_tab_in("cat", dir));
        }),
        ("the tab started again", |app, dir| {
            assert!(app.spawn_agent_into_tab(1, "cat", dir, None));
            land(app);
        }),
        ("the pane hidden", |app, _| app.toggle_pane()),
    ];
    for (what, change) in changes {
        with_tabs(|app, dir| {
            holds_sizes(app);
            let was = has(app, 0);
            app.handle_resize(100, 30);
            frame(app);
            assert_eq!(has(app, 0), was, "premise: held");
            change(app, dir);
            frame(app);
            tell_held(app);
            app.state.active_project_mut().pane.pane_hidden = false;
            for index in 0..tabs(app).tabs().len() {
                tabs(app).switch_to(index);
                assert_eq!(has(app, index), shown(app), "{what}: tab {index}");
            }
        });
    }
}

/// A project left as a size is held: its programs are told all the same.
#[test]
fn a_project_left_during_a_hold_has_its_programs_told() {
    with_tabs(|app, dir| {
        holds_sizes(app);
        let home = dir.join("other");
        std::fs::create_dir_all(&home).unwrap();
        let here = app.state.active;
        let there = app.add_test_project(&home);
        app.handle_resize(100, 30);
        app.make_active(there);
        tell_held(app);
        app.make_active(here);
        assert_eq!(told(app, 1), [shown(app)]);
    });
}

/// A tab whose jar ended its lease, taken back as a size is held: in a project out of
/// view no frame would put a wrong size right.
#[test]
fn a_tab_taken_back_during_a_hold_has_the_size_held() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        app.view.term_size = (120, 40);
        assert!(app.open_pane_tab_in("cat", dir.path()));
        land(&mut app);
        frame(&mut app);
        holds_sizes(&mut app);
        tabs(&mut app).active().host.sever_jar();
        eventually("the tab's lease lapsed", || {
            app.drain_pane_output();
            tabs(&mut app).active().lease_lapsed()
        });
        let was = has(&mut app, 0);
        app.handle_resize(100, 30);
        assert_eq!(has(&mut app, 0), was, "premise: held");
        assert!(app.retake_lapsed_tabs(), "the tab is taken back");
        assert_eq!(has(&mut app, 0), shown(&app), "as it is asked for");
        land(&mut app);
        assert_eq!(has(&mut app, 0), shown(&app), "as it is back");
        super::jar_start::end(&mut app);
    });
}

/// spyc gone as a size is held, as by `^d` or `:upgrade`: the jar has the size before, and
/// the spyc that takes the tab back tells it the pane's.
#[test]
fn a_program_let_go_during_a_hold_has_its_size_once_taken_back() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        app.view.term_size = (120, 40);
        assert!(app.open_pane_tab_in("cat", dir.path()));
        land(&mut app);
        frame(&mut app);
        holds_sizes(&mut app);
        let was = has(&mut app, 0);
        app.handle_resize(100, 30);
        assert_eq!(has(&mut app, 0), was, "premise: held");
        super::default_strip::taken_back(&mut app, |id, socket| {
            serde_json::from_value(serde_json::json!({
                "command": "cat", "label": "cat", "cwd": dir.path(), "pane_id": id,
                "jar_socket": socket,
            }))
            .unwrap()
        });
        let (rows, cols) = shown(&app);
        assert_eq!(has(&mut app, 0), (rows, cols));
        let socket = tabs(&mut app).active().jar_socket().unwrap().to_path_buf();
        eventually("the jar to have the pane's size", || {
            super::jar_start::jar_says(&socket, "size") == Some(format!("{rows}x{cols}"))
        });
        super::jar_start::end(&mut app);
    });
}
