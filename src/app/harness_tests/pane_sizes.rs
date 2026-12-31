//! A program is told a new size once for each change of its pane, and never
//! one its pane doesn't have. Told a second size while it draws for the first,
//! it writes lines its screen can't hold; told one and then its old one again,
//! one that draws only at a new size draws nothing, and its screen stays as it
//! was left.

use super::jar_start::{built_jar, eventually, jar_app, land, short_dir, shows, tabs};
use super::*;
use crate::config::AgentHudMode;
use crate::state::sessions::AgentKind;
use crate::test_programs::{draws_only_at_a_new_size, notes_each_size_in, sh_c};
use ratatui::{Terminal, backend::TestBackend, layout::Rect};
use std::path::Path;
use std::time::Duration;

/// A full-height split, which narrows the pane below column `a`.
pub(super) const SPLIT: state::VSplit = state::VSplit {
    width_pct: 50,
    mode: state::VsplitMode::FullHeight,
    focus: state::Side::Left,
};

/// Draw a frame, as the loop does after each change.
pub(super) fn frame(app: &mut App) {
    let (cols, rows) = app.view.term_size;
    let mut terminal = Terminal::new(TestBackend::new(cols, rows)).unwrap();
    terminal.draw(|f| app.render(f)).unwrap();
}

/// The pane the active tab is drawn in, as (rows, cols).
pub(super) fn shown(app: &App) -> (u16, u16) {
    let (cols, rows) = app.view.term_size;
    let pane = app.frame_layout(Rect::new(0, 0, cols, rows)).pane;
    let pane = pane.expect("a pane is drawn");
    (pane.height, pane.width)
}

/// The sizes tab `index`'s program was told since this was last asked.
pub(super) fn told(app: &mut App, index: usize) -> Vec<(u16, u16)> {
    std::mem::take(&mut tabs(app).tabs_mut()[index].pane.host.told)
}

fn open(app: &mut App, dir: &Path, agent: bool) {
    assert!(app.open_landed_tab_in("cat", dir), "the tab opens");
    if agent {
        tabs(app).active_info_mut().agent_hint = Some(AgentKind::Claude);
    }
}

/// An app in a 120 by 40 window with a split and the agent strip on, a shell
/// tab, then an agent's, drawn once.
pub(super) fn with_tabs(test: impl FnOnce(&mut App, &Path)) {
    let tmp = short_dir();
    let dir = std::fs::canonicalize(tmp.path()).unwrap();
    crate::state::with_state_root(&dir.join("state"), || {
        let mut app = App::test_app_in_jars(dir.clone(), &tmp);
        app.view.term_size = (120, 40);
        let project = app.state.active_project_mut();
        project.config.pane.agent_hud = Some(AgentHudMode::Compact);
        project.vsplit = Some(SPLIT);
        project.pane.pane_height_pct = 60;
        open(&mut app, &dir, false);
        open(&mut app, &dir, true);
        frame(&mut app);
        for index in 0..2 {
            tabs(&mut app).switch_to(index);
            frame(&mut app);
            told(&mut app, index);
        }
        test(&mut app, &dir);
    });
}

/// An attach at another size, or the window resized: each tab, in view or
/// not, is told the one size it is shown at, the split and the strip off it.
#[test]
fn a_window_resize_tells_each_program_one_size() {
    with_tabs(|app, _| {
        app.handle_resize(100, 30);
        frame(app);
        let agents = shown(app);
        assert_eq!(told(app, 1), [agents], "the agent's tab, in view");
        tabs(app).switch_to(0);
        frame(app);
        let shells = shown(app);
        assert_ne!(shells, agents, "premise: only the agent's has a strip");
        assert_eq!(told(app, 0), [shells], "the shell's tab, then shown");
    });
}

/// A frame drawn at the window's new size before spyc reads that it changed:
/// ratatui asks the terminal itself.
#[test]
fn a_frame_drawn_before_the_resize_is_read_tells_the_same_size() {
    with_tabs(|app, _| {
        let mut terminal = Terminal::new(TestBackend::new(100, 30)).unwrap();
        terminal.draw(|f| app.render(f)).unwrap();
        app.handle_resize(100, 30);
        frame(app);
        assert_eq!(told(app, 1), [shown(app)]);
    });
}

/// A program that prints full rows, leans on the wrap and draws only at a new
/// size, told a size, a wider one, then the first again: it draws for the first
/// onto the wider pane, where its rows don't wrap, then finds its size as it
/// last read it and draws nothing. The screen would stay wrong.
#[test]
fn a_program_that_draws_only_a_new_size_is_left_drawn_right() {
    with_tabs(|app, dir| {
        let program = sh_c(&draws_only_at_a_new_size(dir));
        assert!(app.open_landed_tab_in(&program, dir), "the tab opens");
        frame(app);
        let made = |name: &str| dir.join(name).exists();
        eventually("the program to start", || made("ready"));
        let mut terminal = Terminal::new(TestBackend::new(100, 30)).unwrap();
        terminal.draw(|f| app.render(f)).unwrap();
        eventually("the program to read its new size", || made("read"));
        app.handle_resize(100, 30);
        std::fs::write(dir.join("go"), "").unwrap();
        eventually("the program to draw", || made("drawn"));
        shows(app, "row3");
        frame(app);
        std::fs::write(dir.join("on"), "").unwrap();
        // Two more turns of its loop: any size told by now has been looked at.
        let beats = || std::fs::read_to_string(dir.join("beats")).map_or(0, |b| b.lines().count());
        let seen = beats();
        eventually("the program to go round", || beats() > seen + 2);
        app.drain_pane_output();
        let screen = tabs(app)
            .active()
            .with_screen(crate::pane::engine::TerminalScreen::contents);
        let rows: Vec<_> = screen.lines().map(str::trim_end).take(4).collect();
        assert_eq!(rows, ["row0", "row1", "row2", "row3"]);
    });
}

/// The list zoomed and back leaves the pane as it was: nothing to tell.
#[test]
fn the_list_zoomed_and_back_tells_no_size() {
    with_tabs(|app, _| {
        app.state.active_project_mut().focus = state::Focus::FileList;
        for _ in 0..2 {
            app.toggle_pane_zoom();
            frame(app);
        }
        assert_eq!(told(app, 1), []);
    });
}

/// The pane zoomed, and back: one size each way.
#[test]
fn the_pane_zoomed_and_back_tells_one_size_each_way() {
    with_tabs(|app, _| {
        app.state.active_project_mut().focus = state::Focus::Pane;
        let before = shown(app);
        app.toggle_pane_zoom();
        frame(app);
        assert_eq!(told(app, 1), [shown(app)]);
        app.toggle_pane_zoom();
        frame(app);
        assert_eq!(told(app, 1), [before]);
    });
}

/// A split closed and opened, and the strip turned off and on: one size each,
/// also for a tab out of view, which then has nothing to hear when shown.
#[test]
fn a_split_or_strip_that_comes_or_goes_tells_one_size() {
    with_tabs(|app, _| {
        let changes: [fn(&mut state::Project); 4] = [
            |p| p.vsplit = None,
            |p| p.vsplit = Some(SPLIT),
            |p| p.config.pane.agent_hud = Some(AgentHudMode::Off),
            |p| p.config.pane.agent_hud = Some(AgentHudMode::Full),
        ];
        for (n, change) in changes.iter().enumerate() {
            change(app.state.active_project_mut());
            frame(app);
            assert_eq!(told(app, 1), [shown(app)], "change {n}");
            let had = told(app, 0);
            tabs(app).switch_to(0);
            frame(app);
            assert_eq!(told(app, 0), [], "change {n}: told as it came into view");
            // The strip is the agent's alone.
            assert_eq!(had.len(), usize::from(n < 2), "change {n}: {had:?}");
            tabs(app).switch_to(1);
            frame(app);
            assert_eq!(told(app, 1), [], "change {n}: told as it came back");
        }
    });
}

/// A window resized with the pane hidden: the size it is shown at, once.
#[test]
fn a_hidden_pane_is_told_the_size_it_comes_back_at() {
    with_tabs(|app, _| {
        app.state.active_project_mut().pane.pane_hidden = true;
        frame(app);
        app.handle_resize(100, 30);
        frame(app);
        app.state.active_project_mut().pane.pane_hidden = false;
        frame(app);
        assert_eq!(told(app, 1), [shown(app)]);
    });
}

/// A tab opened, or started again, beside a split starts at the size it is
/// drawn at, an agent's with its strip taken off.
#[test]
fn a_program_starts_at_the_size_its_pane_has() {
    for hint in [None, Some(AgentKind::Claude)] {
        with_tabs(|app, dir| {
            assert!(app.open_pane_tab_as("cat", dir, hint), "the tab opens");
            land(app);
            frame(app);
            assert_eq!(told(app, 2), [], "a new tab, {hint:?}");
            assert!(app.spawn_agent_into_tab(2, "cat", dir, None), "it starts");
            land(app);
            frame(app);
            assert_eq!(told(app, 2), [], "a tab started again, {hint:?}");
        });
    }
}

/// A task moved to a pane is told its size once, before its output is drawn
/// again on a screen of that size.
#[test]
fn a_task_moved_to_a_pane_is_told_its_panes_size_once() {
    with_tabs(|app, _| {
        app.start_landed_capture("cat", "cat", "cat");
        app.background_capture();
        app.promote_task_to_pane(None);
        let moved = told(app, 2);
        frame(app);
        assert_eq!(moved, [shown(app)], "as it moved");
        assert_eq!(told(app, 2), [], "as it was drawn");
    });
}

/// Another project's tabs hear of a resize at the size its own layout gives
/// them, so switching to it tells them nothing.
#[test]
fn a_project_out_of_view_is_told_its_own_size_once() {
    with_tabs(|app, dir| {
        let home = dir.join("other");
        std::fs::create_dir_all(&home).unwrap();
        let here = app.state.active;
        let there = app.add_test_project(&home);
        app.make_active(there);
        app.state.active_project_mut().vsplit = None;
        open(app, &home, false);
        frame(app);
        told(app, 0);
        app.handle_resize(100, 30);
        frame(app);
        assert_eq!(told(app, 0), [shown(app)], "the project in view");
        app.make_active(here);
        frame(app);
        assert_eq!(told(app, 1), [shown(app)], "the project switched to");
    });
}

/// A saved split is there before the saved tabs start or are taken back.
#[test]
fn a_restored_tab_starts_at_the_size_its_split_leaves_it() {
    let tmp = short_dir();
    let dir = std::fs::canonicalize(tmp.path()).unwrap();
    crate::state::with_state_root(&dir.join("state"), || {
        std::fs::write(dir.join("a.md"), "# A").unwrap();
        for right in [
            serde_json::json!({"preview_path": dir.join("a.md")}),
            serde_json::json!({"right_cwd": dir}),
        ] {
            let mut split = serde_json::json!(
                {"width_pct": 40, "full_height": true, "focus_right": false}
            );
            let fields = split.as_object_mut().unwrap();
            fields.extend(right.as_object().unwrap().clone());
            let saved = parsed(serde_json::json!({
                "id": 992, "name": "SPLIT_FIRST", "saved_at": "", "epoch_secs": 0,
                "cwd": env!("CARGO_MANIFEST_DIR"),
                "tabs": [{"command": "cat", "label": "cat", "cwd": dir}],
                "active_tab": 0, "pane_height_pct": 50, "pane_focused": true,
                "vsplit": split
            }));
            let mut app = App::test_app_in_jars(dir.clone(), &tmp);
            app.view.term_size = (120, 40);
            app.restore_session(&saved);
            land(&mut app);
            assert!(app.state.active_project().vsplit.is_some(), "{right}");
            assert!(app.state.pane_focused(), "{right}");
            frame(&mut app);
            assert_eq!(told(&mut app, 0), [], "{right}");
        }
    });
}

/// An editor over the list is told one size too.
#[test]
fn an_overlay_is_told_one_size() {
    with_tabs(|app, _| {
        app.state.active_project_mut().focus = state::Focus::FileList;
        app.spawn_top_overlay("cat", std::path::Path::new("a.txt"));
        frame(app);
        let sizes = |app: &mut App| {
            let overlay = app.runtime.project_mut().top_overlay.as_mut();
            std::mem::take(&mut overlay.expect("an overlay").host.told)
        };
        assert_eq!(sizes(app), [], "as it starts");
        app.handle_resize(100, 30);
        frame(app);
        assert_eq!(sizes(app).len(), 1, "the window resized");
    });
}

/// Column `b`'s editor starts at that column's size, and hears of the window's
/// new one with its project out of view, so coming back tells it nothing.
#[test]
fn an_overlay_in_column_b_is_told_that_columns_size() {
    with_tabs(|app, dir| {
        app.open_second_commander_at(dir);
        let split = app.state.active_project_mut().vsplit.as_mut().unwrap();
        // Wider than `a`, and taller.
        (split.width_pct, split.mode) = (70, state::VsplitMode::FullHeight);
        app.spawn_top_overlay("cat", std::path::Path::new("a.txt"));
        let sizes = |app: &mut App| {
            let overlay = app.runtime.project_mut().top_overlay_right.as_mut();
            std::mem::take(&mut overlay.expect("an overlay in b").host.told)
        };
        frame(app);
        assert_eq!(sizes(app), [], "as it starts");

        let home = dir.join("other");
        std::fs::create_dir_all(&home).unwrap();
        let here = app.state.active;
        let there = app.add_test_project(&home);
        app.make_active(there);
        app.handle_resize(100, 30);
        frame(app);
        app.make_active(here);
        let b = app.frame_layout(Rect::new(0, 0, 100, 30)).right;
        let b = b.expect("column b is drawn");
        assert_eq!(sizes(app), [(b.height, b.width)], "the window resized");
        frame(app);
        assert_eq!(sizes(app), [], "its project back in view");
    });
}

/// #2638: a tab that starts out of view, the window at another size as it
/// starts than as it lands, has the size it is shown at before any frame draws
/// it: its jar was asked for the first, and is told the second.
#[test]
fn a_tab_started_out_of_view_has_the_windows_size_as_it_lands() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let gate = super::jar_start::gated_jar(dir.path());
        let mut app = jar_app(dir.path(), gate, crate::pane::jar::place::HOLD);
        app.view.term_size = (100, 30);
        assert!(app.open_pane_tab_in("cat", dir.path()));
        eventually("the jar to be asked for", || {
            dir.path().join("began").exists()
        });
        app.toggle_pane();
        assert!(
            app.state.active_project().pane.pane_hidden,
            "premise: out of view"
        );
        app.handle_resize(120, 40);
        std::fs::write(dir.path().join("go"), "").unwrap();
        land(&mut app);
        let socket = tabs(&mut app).active().jar_socket().unwrap().to_path_buf();
        app.toggle_pane();
        let (rows, cols) = shown(&app);
        let has = || {
            let says = spyc_jar::client::describe(&socket).unwrap_or_default();
            says.into_iter().find(|(k, _)| k == "size").map(|(_, v)| v)
        };
        crate::patience::until_seen(
            "the jar to have the size the tab is shown at",
            Duration::from_millis(20),
            || has() == Some(format!("{rows}x{cols}")),
            || format!("it has {:?}, not {rows}x{cols}", has()),
        );
        super::jar_start::end(&mut app);
    });
}

/// With a real jar: what the program itself reads at each `SIGWINCH`.
#[test]
fn a_jarred_program_reads_one_size_for_each_resize() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        app.view.term_size = (120, 40);
        app.state.active_project_mut().vsplit = Some(SPLIT);
        let log = dir.path().join("sizes");
        let program = sh_c(&notes_each_size_in(&log));
        assert!(app.open_pane_tab_in(&program, dir.path()));
        land(&mut app);
        frame(&mut app);
        shows(&mut app, "ready");
        let read = || std::fs::read_to_string(&log).unwrap_or_default();
        // A size told as it started is the start's, not a resize's.
        let mut want = read();
        for (cols, rows) in [(100, 30), (140, 44)] {
            app.handle_resize(cols, rows);
            // Read before the frame, so two sizes can't pass for one.
            eventually("the program to read its new size", || {
                read().len() > want.len()
            });
            frame(&mut app);
            let (r, c) = shown(&app);
            want = format!("{want}{r} {c}\n");
            assert_eq!(read(), want, "{cols} by {rows}");
        }
        tabs(&mut app)
            .active_mut()
            .shutdown_reporting(Duration::from_millis(500), || {});
    });
}

/// Each row of the active tab's screen.
fn on_screen(app: &mut App) -> Vec<String> {
    app.drain_pane_output();
    let screen = (tabs(app).active()).with_screen(crate::pane::engine::TerminalScreen::contents);
    screen
        .lines()
        .map(|row| row.trim_end().to_string())
        .collect()
}

/// A tab whose program has drawn each row of its pane as wide as that is, on the
/// alternate screen or the primary one with the cursor at the top, and draws nothing
/// more. Returns the rows. The app is one whose loop runs.
fn drawn_once(app: &mut App, dir: &Path, start: &str) -> Vec<String> {
    let (loop_wake, _) = std::sync::mpsc::channel();
    app.runtime.pane_wake_tx = Some(loop_wake);
    let (rows, cols) = app.tab_start_size(AgentKind::Other, false);
    let row = |n: u16| format!("row {n} {}", "x".repeat(usize::from(cols) - 7));
    let rows: Vec<String> = (10..10 + rows).map(row).collect();
    let file = dir.join("screen");
    std::fs::write(&file, format!("{start}{}\x1b[H", rows.join("\r\n"))).unwrap();
    assert!(app.open_landed_tab_in("cat screen -", dir), "the tab opens");
    frame(app);
    shows(app, rows.last().unwrap());
    assert_eq!(on_screen(app), rows, "premise: drawn");
    let index = tabs(app).active_index();
    told(app, index);
    rows
}

/// #2644: the pane made smaller and put back at once, by the window or a split. The
/// program finds its size as it was and draws nothing, so its rows have to be there.
#[test]
fn a_pane_smaller_for_a_moment_keeps_its_programs_rows() {
    type Change = fn(&mut App);
    let ways: [(&str, Change, Change); 3] = [
        (
            "the window",
            |app| app.handle_resize(100, 30),
            |app| app.handle_resize(120, 40),
        ),
        (
            "the window in steps",
            |app| {
                for (cols, rows) in [(110, 36), (90, 30), (70, 24)] {
                    app.handle_resize(cols, rows);
                    frame(app);
                }
            },
            |app| app.handle_resize(120, 40),
        ),
        (
            "a split",
            |app| app.state.active_project_mut().vsplit = Some(SPLIT),
            |app| app.state.active_project_mut().vsplit = None,
        ),
    ];
    for (screen, start) in [("alternate", "\x1b[?1049h"), ("primary", "")] {
        for (how, smaller, back) in ways {
            with_tabs(|app, dir| {
                app.state.active_project_mut().vsplit = None;
                frame(app);
                let rows = drawn_once(app, dir, start);
                smaller(app);
                frame(app);
                back(app);
                frame(app);
                assert_eq!(on_screen(app), rows, "{screen}, {how}");
                assert_eq!(told(app, 2), [], "{screen}, {how}: nothing changed");
            });
        }
    }
}

/// #2644: a smaller size that stays is told once, to the programs in view and out of it,
/// and the loop is woken for it.
#[test]
fn a_smaller_size_that_stays_is_told_once() {
    use crate::app::scheduler::Deadline;

    with_tabs(|app, _| {
        let (loop_wake, _) = std::sync::mpsc::channel();
        app.runtime.pane_wake_tx = Some(loop_wake);
        app.state.active_project_mut().vsplit = None;
        frame(app);
        app.spawn_top_overlay("cat", Path::new("a.txt"));
        frame(app);
        let over = |app: &mut App| {
            let overlay = app.runtime.project_mut().top_overlay.as_mut();
            std::mem::take(&mut overlay.expect("an overlay").host.told)
        };
        let _ = (told(app, 0), told(app, 1), over(app));

        let mut ctx = RunCtx::for_test();
        app.handle_resize(100, 30);
        frame(app);
        let before = ctx.last_refresh;
        assert!(!app.settle_pane_sizes(before, &mut ctx), "none is due");
        let due = ctx.scheduler.at(Deadline::PaneSize).expect("a wake");
        assert_eq!(
            (told(app, 0), told(app, 1), over(app)),
            (vec![], vec![], vec![])
        );

        assert!(app.settle_pane_sizes(due + Duration::from_secs(1), &mut ctx));
        assert_eq!(ctx.scheduler.at(Deadline::PaneSize), None);
        frame(app);
        for index in 0..2 {
            let sizes = told(app, index);
            assert_eq!(sizes.len(), 1, "tab {index}: {sizes:?}");
            assert_eq!(sizes[0].1, 100);
        }
        let sizes = over(app);
        assert_eq!(sizes, [app.overlay_start_size(None)]);
        assert!(!app.settle_pane_sizes(due + Duration::from_secs(2), &mut ctx));
    });
}

/// A size that grows while a smaller one is held is told at once, and that one never.
#[test]
fn a_larger_size_takes_the_place_of_one_held() {
    with_tabs(|app, _| {
        let (loop_wake, _) = std::sync::mpsc::channel();
        app.runtime.pane_wake_tx = Some(loop_wake);
        app.handle_resize(100, 30);
        frame(app);
        app.handle_resize(140, 50);
        frame(app);
        let index = tabs(app).active_index();
        assert_eq!(told(app, index).len(), 1);
        let later = RunCtx::for_test().last_refresh + Duration::from_secs(1);
        assert_eq!(app.tell_rested_sizes(later), (false, None));
        assert_eq!(told(app, index), []);
    });
}
