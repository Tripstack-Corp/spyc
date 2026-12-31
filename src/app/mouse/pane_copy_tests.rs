//! Real PTY output, application mouse routing, rendered text and clipboard payloads.

use crate::app::{App, Effect};
use crate::config::AgentHudMode;
use crate::pane::jar::test_dir::TestDir;
use crossterm::event::{KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::{Terminal, backend::TestBackend, layout::Rect};
use std::time::{Duration, Instant};

const COMMAND: &str = "cargo test --locked";
const LAST_COL: u16 = 2 + COMMAND.len() as u16 - 1;

struct Capture;
impl Capture {
    fn new() -> Self {
        crate::set_mouse_capture_for_test(true);
        Self
    }
}
impl Drop for Capture {
    fn drop(&mut self) {
        crate::set_mouse_capture_for_test(false);
    }
}

fn fixture(dir: &TestDir, mouse: bool) -> App {
    let script = dir.join("question.sh");
    let modes = if mouse { r"\033[?1002h\033[?1006h" } else { "" };
    std::fs::write(&script, format!(r"stty -echo -icanon min 1 time 0
printf '\033[?1049h\033[?25l{modes}\033[2J\033[HQueued follow-up inputs\033[3;3H{COMMAND}\033[5;3H1. Continue\033[6;3H2. Other'
dd bs=1 count=1 >/dev/null 2>&1
printf '\033[3;3H\033[2Kreplacement command'
dd bs=1 count=1 >/dev/null 2>&1
")).unwrap();
    let mut app = App::test_app_in_jars(dir.to_path_buf(), dir);
    app.view.term_size = (60, 24);
    app.open_landed_tab(&format!("/bin/sh {}", script.display()));
    wait_for(&mut app, COMMAND);
    app
}

/// Land the pane's output until the PTY has painted `text`, through
/// [`crate::patience`].
fn wait_for(app: &mut App, text: &str) {
    use crate::pane::engine::TerminalScreen as _;
    let mut patience = crate::patience::Patience::new(format!("the PTY to paint {text:?}"));
    loop {
        let found = app
            .runtime
            .project()
            .pane_tabs
            .as_ref()
            .unwrap()
            .active()
            .with_screen(|s| s.contents().contains(text));
        app.drain_pane_output();
        if found {
            return;
        }
        patience.tick(String::new);
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn render(app: &mut App) -> (Rect, String) {
    let mut terminal = Terminal::new(TestBackend::new(60, 24)).unwrap();
    terminal.draw(|f| app.render(f)).unwrap();
    let pane = app.frame_layout(Rect::new(0, 0, 60, 24)).pane.unwrap();
    let row = (0..pane.width)
        .map(|x| {
            terminal
                .backend()
                .buffer()
                .cell((pane.x + x, pane.y + 2))
                .unwrap()
                .symbol()
        })
        .collect();
    (pane, row)
}

fn event(pane: Rect, kind: MouseEventKind, col: u16, modifiers: KeyModifiers) -> MouseEvent {
    MouseEvent {
        kind,
        column: pane.x + col,
        row: pane.y + 2,
        modifiers,
    }
}

fn copied(effects: &[Effect]) -> Option<&str> {
    effects.iter().find_map(|e| match e {
        Effect::CopyToClipboard { text, .. } => Some(text.as_str()),
        _ => None,
    })
}

fn repaint(app: &mut App) {
    app.runtime
        .project_mut()
        .pane_tabs
        .as_mut()
        .unwrap()
        .active_mut()
        .send_bytes(b"r")
        .unwrap();
    wait_for(app, "replacement command");
}

#[test]
fn ctrl_drag_copies_question_text_without_forwarding_even_during_redraw() {
    let _lock = crate::mouse_test_lock();
    let _capture = Capture::new();
    let dir = TestDir::new("js");
    crate::state::with_state_root(dir.path(), || {
        let mut app = fixture(&dir, true);
        let (pane, row) = render(&mut app);
        assert!(row.contains(COMMAND));
        assert!(
            app.runtime
                .project()
                .pane_tabs
                .as_ref()
                .unwrap()
                .active()
                .wants_mouse()
        );
        let press = app.handle_mouse(event(
            pane,
            MouseEventKind::Down(MouseButton::Left),
            2,
            KeyModifiers::CONTROL,
        ));
        assert!(
            press.is_empty(),
            "Ctrl+press must belong to spyc, not the child: {press:?}"
        );
        app.handle_mouse(event(
            pane,
            MouseEventKind::Drag(MouseButton::Left),
            LAST_COL,
            KeyModifiers::NONE,
        ));
        repaint(&mut app);
        assert!(
            render(&mut app).1.contains(COMMAND),
            "a held drag must still show the command it selects"
        );
        let release = app.handle_mouse(event(
            pane,
            MouseEventKind::Up(MouseButton::Left),
            LAST_COL,
            KeyModifiers::NONE,
        ));
        assert_eq!(copied(&release), Some(COMMAND));
        assert!(
            render(&mut app).1.contains("replacement command"),
            "release resumes the live view"
        );
    });
}

#[test]
fn ordinary_spyc_drag_copies_the_text_it_held_before_redraw() {
    let _lock = crate::mouse_test_lock();
    let _capture = Capture::new();
    let dir = TestDir::new("js");
    crate::state::with_state_root(dir.path(), || {
        let mut app = fixture(&dir, false);
        let (pane, _) = render(&mut app);
        app.handle_mouse(event(
            pane,
            MouseEventKind::Down(MouseButton::Left),
            2,
            KeyModifiers::NONE,
        ));
        app.handle_mouse(event(
            pane,
            MouseEventKind::Drag(MouseButton::Left),
            LAST_COL,
            KeyModifiers::NONE,
        ));
        repaint(&mut app);
        let release = app.handle_mouse(event(
            pane,
            MouseEventKind::Up(MouseButton::Left),
            LAST_COL,
            KeyModifiers::NONE,
        ));
        assert_eq!(copied(&release), Some(COMMAND));
    });
}

#[test]
fn normal_drag_still_forwards_the_whole_gesture_to_a_mouse_child() {
    let _lock = crate::mouse_test_lock();
    let _capture = Capture::new();
    let dir = TestDir::new("js");
    crate::state::with_state_root(dir.path(), || {
        let mut app = fixture(&dir, true);
        let (pane, _) = render(&mut app);
        for kind in [
            MouseEventKind::Down(MouseButton::Left),
            MouseEventKind::Drag(MouseButton::Left),
            MouseEventKind::Up(MouseButton::Left),
        ] {
            let effects = app.handle_mouse(event(pane, kind, 2, KeyModifiers::NONE));
            assert!(matches!(effects.as_slice(), [Effect::SendToPane { .. }]));
            assert!(copied(&effects).is_none());
        }
    });
}

/// The mouse fixture's child, hosted as a Claude tab.
fn agent_fixture(dir: &TestDir) -> App {
    let mut app = fixture(dir, true);
    app.runtime
        .project_mut()
        .pane_tabs
        .as_mut()
        .expect("a tab")
        .active_info_mut()
        .agent_hint = Some(crate::state::sessions::AgentKind::Claude);
    app
}

fn sent(effects: &[Effect]) -> Vec<u8> {
    effects
        .iter()
        .filter_map(|e| match e {
            Effect::SendToPane {
                input: crate::app::effect::PaneInput::Bytes(bytes),
                ..
            } => Some(bytes.as_slice()),
            _ => None,
        })
        .flatten()
        .copied()
        .collect()
}

/// In an agent tab a plain drag is spyc's, as Ctrl+drag is elsewhere: the
/// child hears none of it, the pane holds the text under the pointer while
/// its output moves on, release copies what was there at the press, and the
/// live grid comes back.
#[test]
fn a_plain_drag_in_an_agent_tab_holds_and_copies_the_press_time_text() {
    let _lock = crate::mouse_test_lock();
    let _capture = Capture::new();
    let dir = TestDir::new("js");
    crate::state::with_state_root(dir.path(), || {
        let mut app = agent_fixture(&dir);
        let (pane, _) = render(&mut app);
        let mut heard = Vec::new();
        for (kind, col) in [
            (MouseEventKind::Down(MouseButton::Left), 2),
            (MouseEventKind::Drag(MouseButton::Left), LAST_COL),
        ] {
            heard.extend(sent(&app.handle_mouse(event(
                pane,
                kind,
                col,
                KeyModifiers::NONE,
            ))));
        }
        repaint(&mut app);
        assert!(
            render(&mut app).1.contains(COMMAND),
            "the held drag shows the text it selects, not the new output"
        );
        let release = app.handle_mouse(event(
            pane,
            MouseEventKind::Up(MouseButton::Left),
            LAST_COL,
            KeyModifiers::NONE,
        ));
        heard.extend(sent(&release));
        assert!(heard.is_empty(), "the child heard the drag: {heard:?}");
        assert_eq!(copied(&release), Some(COMMAND));
        assert!(
            render(&mut app).1.contains("replacement command"),
            "release resumes the live view"
        );
    });
}

/// A plain click that never moves still reaches an agent tab's child, its
/// press and its release both, once the release shows it wasn't a drag.
#[test]
fn a_plain_click_in_an_agent_tab_reaches_the_child_on_release() {
    let _lock = crate::mouse_test_lock();
    let _capture = Capture::new();
    let dir = TestDir::new("js");
    crate::state::with_state_root(dir.path(), || {
        let mut app = agent_fixture(&dir);
        let (pane, _) = render(&mut app);
        let press = app.handle_mouse(event(
            pane,
            MouseEventKind::Down(MouseButton::Left),
            2,
            KeyModifiers::NONE,
        ));
        assert!(sent(&press).is_empty(), "the press waits: {press:?}");
        let release = app.handle_mouse(event(
            pane,
            MouseEventKind::Up(MouseButton::Left),
            2,
            KeyModifiers::NONE,
        ));
        assert_eq!(
            String::from_utf8(sent(&release)).unwrap(),
            "\x1b[<0;3;3M\x1b[<0;3;3m",
            "the click reaches the child whole"
        );
        assert!(copied(&release).is_none());
    });
}

/// What would give an agent's pane another size during a drag, here a config
/// reload that turns its strip on, tells its program nothing until the release:
/// a program told of it would draw the text under the pointer elsewhere (#1098).
#[test]
fn a_held_drag_keeps_its_program_from_hearing_a_new_size() {
    let _lock = crate::mouse_test_lock();
    let _capture = Capture::new();
    let dir = TestDir::new("js");
    crate::state::with_state_root(dir.path(), || {
        let mut app = agent_fixture(&dir);
        let project = app.state.active_project_mut();
        project.config.pane.agent_hud = Some(AgentHudMode::Off);
        // Tall enough for a strip.
        project.pane.pane_height_pct = 70;
        let (pane, _) = render(&mut app);
        let told = |app: &mut App| {
            let tabs = app.runtime.project_mut().pane_tabs.as_mut();
            std::mem::take(&mut tabs.expect("a tab").active_mut().host.told)
        };
        told(&mut app);
        for (kind, col) in [
            (MouseEventKind::Down(MouseButton::Left), 2),
            (MouseEventKind::Drag(MouseButton::Left), LAST_COL),
        ] {
            app.handle_mouse(event(pane, kind, col, KeyModifiers::NONE));
        }
        app.state.active_project_mut().config.pane.agent_hud = Some(AgentHudMode::Compact);
        let (held, row) = render(&mut app);
        assert_eq!(told(&mut app), [], "told a size under the drag");
        assert_eq!(held, pane);
        assert!(row.contains(COMMAND), "{row}");
        let up = MouseEventKind::Up(MouseButton::Left);
        let release = app.handle_mouse(event(pane, up, LAST_COL, KeyModifiers::NONE));
        assert_eq!(copied(&release), Some(COMMAND));
        let (after, _) = render(&mut app);
        assert_ne!(after, pane, "premise: the strip takes rows");
        assert_eq!(told(&mut app), [(after.height, after.width)]);
    });
}

/// A live drag that hears nothing for `HELD_DRAG_LIMIT`, its release lost,
/// lets the pane go: the live grid comes back and a late release copies
/// nothing. Until then the hold stands, and the loop is told when to look.
#[test]
fn a_held_drag_with_no_release_lets_go_after_its_limit() {
    let _lock = crate::mouse_test_lock();
    let _capture = Capture::new();
    let dir = TestDir::new("js");
    crate::state::with_state_root(dir.path(), || {
        let mut app = agent_fixture(&dir);
        let (pane, _) = render(&mut app);
        let start = Instant::now();
        for (kind, col) in [
            (MouseEventKind::Down(MouseButton::Left), 2),
            (MouseEventKind::Drag(MouseButton::Left), LAST_COL),
        ] {
            app.handle_mouse(event(pane, kind, col, KeyModifiers::NONE));
        }
        repaint(&mut app);
        let limit = super::HELD_DRAG_LIMIT;
        let (dropped, due) = app.expire_held_drag(start);
        assert!(!dropped);
        assert!(due.is_some_and(|due| due >= start + limit), "{due:?}");
        assert!(render(&mut app).1.contains(COMMAND), "still held");
        let (dropped, due) = app.expire_held_drag(Instant::now() + limit);
        assert!(dropped && due.is_none());
        assert!(render(&mut app).1.contains("replacement command"));
        let release = app.handle_mouse(event(
            pane,
            MouseEventKind::Up(MouseButton::Left),
            LAST_COL,
            KeyModifiers::NONE,
        ));
        assert!(copied(&release).is_none());
    });
}

#[test]
fn ctrl_click_copies_nothing_and_resumes_the_live_grid() {
    let _lock = crate::mouse_test_lock();
    let _capture = Capture::new();
    let dir = TestDir::new("js");
    crate::state::with_state_root(dir.path(), || {
        let mut app = fixture(&dir, true);
        let (pane, _) = render(&mut app);
        app.handle_mouse(event(
            pane,
            MouseEventKind::Down(MouseButton::Left),
            2,
            KeyModifiers::CONTROL,
        ));
        repaint(&mut app);
        let release = app.handle_mouse(event(
            pane,
            MouseEventKind::Up(MouseButton::Left),
            2,
            KeyModifiers::NONE,
        ));
        assert!(release.is_empty());
        assert!(render(&mut app).1.contains("replacement command"));
    });
}

#[test]
fn a_key_cancels_the_held_grid_and_a_late_release_does_not_copy() {
    let _lock = crate::mouse_test_lock();
    let _capture = Capture::new();
    let dir = TestDir::new("js");
    crate::state::with_state_root(dir.path(), || {
        let mut app = fixture(&dir, true);
        let (pane, _) = render(&mut app);
        app.handle_mouse(event(
            pane,
            MouseEventKind::Down(MouseButton::Left),
            2,
            KeyModifiers::CONTROL,
        ));
        app.handle_mouse(event(
            pane,
            MouseEventKind::Drag(MouseButton::Left),
            LAST_COL,
            KeyModifiers::CONTROL,
        ));
        repaint(&mut app);
        app.handle_key(crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Char('x'),
            KeyModifiers::NONE,
        ))
        .unwrap();
        assert!(render(&mut app).1.contains("replacement command"));
        let release = app.handle_mouse(event(
            pane,
            MouseEventKind::Up(MouseButton::Left),
            LAST_COL,
            KeyModifiers::NONE,
        ));
        assert!(copied(&release).is_none());
    });
}

#[test]
fn changing_tabs_cancels_the_old_panes_drag() {
    let _lock = crate::mouse_test_lock();
    let _capture = Capture::new();
    let dir = TestDir::new("js");
    crate::state::with_state_root(dir.path(), || {
        let mut app = fixture(&dir, true);
        let (pane, _) = render(&mut app);
        app.handle_mouse(event(
            pane,
            MouseEventKind::Down(MouseButton::Left),
            2,
            KeyModifiers::CONTROL,
        ));
        app.handle_mouse(event(
            pane,
            MouseEventKind::Drag(MouseButton::Left),
            LAST_COL,
            KeyModifiers::CONTROL,
        ));
        app.open_landed_tab("/bin/sh -c 'exec tail -f /dev/null'");
        render(&mut app);
        let release = app.handle_mouse(event(
            pane,
            MouseEventKind::Up(MouseButton::Left),
            LAST_COL,
            KeyModifiers::NONE,
        ));
        assert!(
            copied(&release).is_none(),
            "the old tab's grid must not be copied from the new tab"
        );
    });
}

/// A change to the pane's rect while a drag is held waits for the release, so
/// the text under the pointer stays put; the new rect follows it.
#[test]
fn changing_pane_geometry_waits_for_the_drag() {
    let _lock = crate::mouse_test_lock();
    let _capture = Capture::new();
    let dir = TestDir::new("js");
    crate::state::with_state_root(dir.path(), || {
        let mut app = fixture(&dir, true);
        let (pane, _) = render(&mut app);
        app.handle_mouse(event(
            pane,
            MouseEventKind::Down(MouseButton::Left),
            2,
            KeyModifiers::CONTROL,
        ));
        app.handle_mouse(event(
            pane,
            MouseEventKind::Drag(MouseButton::Left),
            LAST_COL,
            KeyModifiers::CONTROL,
        ));
        app.state.active_project_mut().pane.pane_height_pct = 75;
        let (held, row) = render(&mut app);
        assert_eq!(held, pane, "the pane keeps its rect while the drag is held");
        assert!(row.contains(COMMAND), "and its text: {row:?}");
        let release = app.handle_mouse(event(
            pane,
            MouseEventKind::Up(MouseButton::Left),
            LAST_COL,
            KeyModifiers::NONE,
        ));
        assert_eq!(copied(&release), Some(COMMAND));
        let (after, _) = render(&mut app);
        assert_ne!(after, pane, "the deferred geometry lands on release");
    });
}

#[test]
fn a_paste_or_wheel_cancels_a_drag_without_copying() {
    let _lock = crate::mouse_test_lock();
    let _capture = Capture::new();
    let dir = TestDir::new("js");
    crate::state::with_state_root(dir.path(), || {
        for paste in [false, true] {
            let mut app = fixture(&dir, true);
            let (pane, _) = render(&mut app);
            app.handle_mouse(event(
                pane,
                MouseEventKind::Down(MouseButton::Left),
                2,
                KeyModifiers::CONTROL,
            ));
            app.handle_mouse(event(
                pane,
                MouseEventKind::Drag(MouseButton::Left),
                LAST_COL,
                KeyModifiers::CONTROL,
            ));
            repaint(&mut app);
            if paste {
                app.handle_paste("input".into());
            } else {
                app.handle_mouse(event(
                    pane,
                    MouseEventKind::ScrollDown,
                    2,
                    KeyModifiers::NONE,
                ));
            }
            assert!(render(&mut app).1.contains("replacement command"));
            let release = app.handle_mouse(event(
                pane,
                MouseEventKind::Up(MouseButton::Left),
                LAST_COL,
                KeyModifiers::NONE,
            ));
            assert!(copied(&release).is_none());
        }
    });
}

#[test]
fn a_backwards_drag_copies_the_same_command() {
    let _lock = crate::mouse_test_lock();
    let _capture = Capture::new();
    let dir = TestDir::new("js");
    crate::state::with_state_root(dir.path(), || {
        let mut app = fixture(&dir, true);
        let (pane, _) = render(&mut app);
        app.handle_mouse(event(
            pane,
            MouseEventKind::Down(MouseButton::Left),
            LAST_COL,
            KeyModifiers::CONTROL,
        ));
        let release = app.handle_mouse(event(
            pane,
            MouseEventKind::Up(MouseButton::Left),
            2,
            KeyModifiers::NONE,
        ));
        assert_eq!(copied(&release), Some(COMMAND));
        assert!(render(&mut app).1.contains(COMMAND));
    });
}

#[test]
fn disabling_mouse_capture_cancels_the_held_grid() {
    let _lock = crate::mouse_test_lock();
    let _capture = Capture::new();
    let dir = TestDir::new("js");
    crate::state::with_state_root(dir.path(), || {
        let mut app = fixture(&dir, true);
        let (pane, _) = render(&mut app);
        app.handle_mouse(event(
            pane,
            MouseEventKind::Down(MouseButton::Left),
            2,
            KeyModifiers::CONTROL,
        ));
        app.handle_mouse(event(
            pane,
            MouseEventKind::Drag(MouseButton::Left),
            LAST_COL,
            KeyModifiers::CONTROL,
        ));
        repaint(&mut app);
        crate::set_mouse_capture_for_test(false);
        assert!(render(&mut app).1.contains("replacement command"));
        crate::set_mouse_capture_for_test(true);
        let release = app.handle_mouse(event(
            pane,
            MouseEventKind::Up(MouseButton::Left),
            LAST_COL,
            KeyModifiers::NONE,
        ));
        assert!(copied(&release).is_none());
    });
}

fn command_is_highlighted(app: &mut App) -> bool {
    let mut terminal = Terminal::new(TestBackend::new(60, 24)).unwrap();
    terminal.draw(|f| app.render(f)).unwrap();
    let pane = app.frame_layout(Rect::new(0, 0, 60, 24)).pane.unwrap();
    (2..=LAST_COL).all(|col| {
        terminal
            .backend()
            .buffer()
            .cell((pane.x + col, pane.y + 2))
            .unwrap()
            .modifier
            .contains(ratatui::style::Modifier::REVERSED)
    })
}

#[test]
fn a_released_highlight_does_not_move_to_different_live_text() {
    let _lock = crate::mouse_test_lock();
    let _capture = Capture::new();
    let dir = TestDir::new("js");
    crate::state::with_state_root(dir.path(), || {
        let mut app = fixture(&dir, true);
        let (pane, _) = render(&mut app);
        app.handle_mouse(event(
            pane,
            MouseEventKind::Down(MouseButton::Left),
            2,
            KeyModifiers::CONTROL,
        ));
        app.handle_mouse(event(
            pane,
            MouseEventKind::Drag(MouseButton::Left),
            LAST_COL,
            KeyModifiers::NONE,
        ));
        let release = app.handle_mouse(event(
            pane,
            MouseEventKind::Up(MouseButton::Left),
            LAST_COL,
            KeyModifiers::NONE,
        ));
        assert_eq!(copied(&release), Some(COMMAND));
        assert!(command_is_highlighted(&mut app));
        app.runtime
            .project_mut()
            .pane_tabs
            .as_mut()
            .unwrap()
            .active_mut()
            .send_bytes(b"r")
            .unwrap();
        // Let the parser repaint before the application lands its output wake.
        // The render must validate the old band under the same lock as the grid.
        let mut patience = crate::patience::Patience::new(
            "the wait in a_released_highlight_does_not_move_to_different_live_text",
        );
        loop {
            use crate::pane::engine::TerminalScreen as _;
            if app
                .runtime
                .project()
                .pane_tabs
                .as_ref()
                .unwrap()
                .active()
                .with_screen(|s| s.contents().contains("replacement command"))
            {
                break;
            }
            patience.tick(|| "PTY did not repaint after release".to_string());
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(
            !command_is_highlighted(&mut app),
            "a released band must identify only the copied bytes"
        );
    });
}

/// A press on a pane whose smaller size is still held (`Pane::fit`) does what it does on
/// any other: it begins a selection, or goes to the program. The program is told its size
/// first, as the press is at a cell of that.
#[test]
fn a_press_as_a_smaller_size_is_held_is_taken() {
    let _lock = crate::mouse_test_lock();
    let _capture = Capture::new();
    for mouse in [false, true] {
        let dir = TestDir::new("hs");
        crate::state::with_state_root(dir.path(), || {
            let mut app = fixture(&dir, mouse);
            render(&mut app);
            let (loop_wake, _) = std::sync::mpsc::channel();
            app.runtime.pane_wake_tx = Some(loop_wake);
            let size = |app: &App| {
                let tabs = app.runtime.project().pane_tabs.as_ref().unwrap();
                tabs.active().host.last_size
            };
            let was = size(&app);
            app.handle_resize(60, 18);
            let mut terminal = Terminal::new(TestBackend::new(60, 18)).unwrap();
            terminal.draw(|f| app.render(f)).unwrap();
            assert_eq!(size(&app), was, "premise: held");

            let area = Rect::new(0, 0, 60, 18);
            let pane = app.frame_layout(area).pane.unwrap();
            let press = MouseEventKind::Down(MouseButton::Left);
            let sent = app.handle_mouse(event(pane, press, 2, KeyModifiers::NONE));
            let selects = app.view.pane_selection.is_some();
            assert_eq!((selects, sent.is_empty()), (!mouse, !mouse), "{mouse}");
            assert_eq!(size(&app), (pane.height, pane.width), "{mouse}");
        });
    }
}
