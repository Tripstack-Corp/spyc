//! #2726: an agent that was running when it was connected finds spyc's tools
//! only once it restarts. spyc says so in a line and asks nothing: no key,
//! paste or click restarts it.

use std::path::Path;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use super::tests::{shell_running_claude, with_app};
use super::*;
use crate::app::Effect;
use crate::pane::tabs::AgentActivity;
use crate::pane::{Pane, PaneTabs, TabEntry, TabInfo};
use crate::wiring::Part;

/// A tab of `kind`'s own, a `cat` standing in for the agent.
pub(super) fn agent_tab(app: &mut App, dir: &Path, kind: AgentKind) -> TabEntry {
    let wake = app.make_pane_wake();
    let context = &app.view.project().context_path;
    let pane = Pane::spawn("cat", 24, 80, dir, context, wake).expect("spawn cat");
    let mut info = TabInfo::new("cat", dir);
    info.agent_hint = Some(kind);
    TabEntry::new(pane, info)
}

pub(super) fn with_tabs(app: &mut App, tabs: Vec<TabEntry>) {
    let mut tabs = tabs.into_iter();
    let mut all = PaneTabs::new(tabs.next().expect("a tab"));
    tabs.for_each(|tab| all.push(tab));
    all.switch_to(0);
    app.runtime.project_mut().pane_tabs = Some(all);
}

fn tabs(app: &mut App) -> &mut PaneTabs {
    let tabs = app.runtime.project_mut().pane_tabs.as_mut();
    tabs.expect("the tabs")
}

fn front_id(app: &mut App) -> String {
    tabs(app).active_info().id.clone()
}

/// `kind`'s wiring, its MCP entry `mcp`.
fn wired(kind: AgentKind, mcp: Part) -> Status {
    let env = Env::current().expect("the test's env");
    let mut status = wiring::status(kind, &env).expect("an agent spyc wires");
    status.hooks = Part::Current;
    status.mcp = mcp;
    status
}

/// An install of `kind`'s wiring lands, its MCP entry `before` it, and the
/// loop says what waits to be said.
fn connected(app: &mut App, kind: AgentKind, before: Part) {
    app.runtime.wiring.results.land(WiringOutcome {
        kind,
        op: WiringOp::Install { restart: None },
        before: Some(wired(kind, before)),
        after: Ok(wired(kind, Part::Current)),
    });
    assert!(app.apply_wiring_outcomes());
    app.offer_waiting_wiring();
}

/// A frame, as the loop draws one and notes it.
pub(super) fn frame(app: &mut App) -> String {
    use std::sync::atomic::Ordering::SeqCst;
    let (width, height) = app.view.term_size;
    let backend = ratatui::backend::TestBackend::new(width, height);
    let mut terminal = ratatui::Terminal::new(backend).unwrap();
    terminal.draw(|f| app.render(f)).unwrap();
    app.note_frame_drawn(app.runtime.inputs_read.load(SeqCst));
    app.note_flash_drawn();
    let buf = terminal.backend().buffer();
    let row = |y| (0..width).map(move |x| buf[(x, y)].symbol()).collect();
    (0..height).map(row).collect::<Vec<String>>().join("\n")
}

/// The line on the flash row that says how to restart, which asks nothing.
fn told(app: &App) -> Option<String> {
    assert!(matches!(app.state.mode, Mode::Normal), "it asks");
    let said = app.flash_text().filter(|said| said.contains("^a R"));
    said.map(str::to_owned)
}

/// `c` typed once what is up has been drawn.
pub(super) fn typed(app: &mut App, c: char) -> Vec<Effect> {
    use std::sync::atomic::Ordering::SeqCst;
    frame(app);
    app.runtime.inputs_handled = app.runtime.inputs_read.fetch_add(1, SeqCst) + 1;
    app.handle_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE))
        .unwrap()
}

/// The user is in the tab.
pub(super) fn in_the_pane(app: &mut App) {
    app.state.active_project_mut().focus = crate::app::state::Focus::Pane;
}

pub(super) fn reaches_the_agent(effects: &[Effect]) -> bool {
    matches!(effects, [Effect::SendToPane { .. }])
}

/// The line names the agent, what it lacks, the key and what that costs, in
/// one row of 80 columns, and is said once.
#[test]
fn an_agent_running_as_it_is_connected_is_told_of_once() {
    for kind in wiring::KINDS {
        with_app(|app, root| {
            app.view.term_size = (80, 24);
            let tab = agent_tab(app, root, kind);
            with_tabs(app, vec![tab]);
            let id = front_id(app);
            connected(app, kind, Part::Absent);
            let said = told(app).unwrap_or_else(|| panic!("{kind:?}: nothing said"));
            for part in [
                wiring::name(kind),
                "spyc's tools",
                "in its tab",
                "ends any turn",
            ] {
                assert!(said.contains(part), "{said}");
            }
            assert!(frame(app).contains(&said), "cut short: {said}");
            assert!(!app.offer_waiting_wiring(), "said twice");
            typed(app, 'j');
            assert!(!app.offer_waiting_wiring(), "said again after a key");
            assert_eq!(told(app), None, "the next key takes it away");
            assert_eq!(front_id(app), id);
        });
    }
}

/// `why does it fail?` typed to the agent, the line drawn after `wh`: every
/// letter reaches the agent, in a turn or not, and nothing restarts.
#[test]
fn an_ordinary_y_reaches_the_agent_and_restarts_nothing() {
    for turn in [AgentActivity::Idle, AgentActivity::Working] {
        with_app(|app, root| {
            let tab = agent_tab(app, root, AgentKind::Claude);
            with_tabs(app, vec![tab]);
            in_the_pane(app);
            tabs(app).active_info_mut().activity = turn;
            let id = front_id(app);
            for c in "wh".chars() {
                assert!(reaches_the_agent(&typed(app, c)));
            }
            connected(app, AgentKind::Claude, Part::Absent);
            for c in "y yes no Y N".chars() {
                assert!(reaches_the_agent(&typed(app, c)), "{c:?} was taken");
            }
            assert_eq!(front_id(app), id, "restarted by a letter");
        });
    }
}

/// A paste made as the line is up is the agent's, and a click on the row
/// answers nothing.
#[test]
fn a_paste_and_a_click_restart_nothing() {
    use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
    with_app(|app, root| {
        let tab = agent_tab(app, root, AgentKind::Claude);
        with_tabs(app, vec![tab]);
        in_the_pane(app);
        let id = front_id(app);
        connected(app, AgentKind::Claude, Part::Absent);
        assert!(told(app).is_some(), "premise");
        let shown = frame(app);
        let row = shown.lines().position(|line| line.contains("^a R"));
        let row = u16::try_from(row.expect("its row")).unwrap();
        assert!(reaches_the_agent(&app.handle_paste("yes, do it".into())));
        let left = MouseButton::Left;
        for kind in [MouseEventKind::Down(left), MouseEventKind::Up(left)] {
            let click = MouseEvent {
                kind,
                column: 2,
                row,
                modifiers: KeyModifiers::NONE,
            };
            app.handle_mouse(click);
        }
        assert_eq!(front_id(app), id);
        assert!(matches!(app.state.mode, Mode::Normal));
    });
}

/// A key handled between the line and its frame takes away a line nobody has
/// seen: it is said again, and kept once in `:events`.
#[test]
fn a_line_no_frame_has_shown_is_said_again() {
    with_app(|app, root| {
        let tab = agent_tab(app, root, AgentKind::Claude);
        with_tabs(app, vec![tab]);
        in_the_pane(app);
        connected(app, AgentKind::Claude, Part::Absent);
        assert!(told(app).is_some(), "premise");
        app.handle_key(KeyEvent::new(KeyCode::Char('h'), KeyModifiers::NONE))
            .unwrap();
        assert_eq!(told(app), None, "premise: the key took it");
        assert!(app.offer_waiting_wiring());
        assert!(told(app).is_some());
        typed(app, 'h');
        assert!(!app.offer_waiting_wiring(), "it has been drawn");
        app.settle_events();
        let events = app.state.events.iter();
        assert_eq!(events.filter(|e| e.text.contains("^a R")).count(), 1);
    });
}

/// An error on the row, and a pager over it, are left to be read first.
#[test]
fn the_line_waits_for_an_error_and_a_pager() {
    with_app(|app, root| {
        let tab = agent_tab(app, root, AgentKind::Claude);
        with_tabs(app, vec![tab]);
        in_the_pane(app);
        app.state.flash_error("no disk");
        frame(app);
        connected(app, AgentKind::Claude, Part::Absent);
        app.state.flash_error("no disk");
        assert!(!app.offer_waiting_wiring());
        assert_eq!(app.flash_text(), Some("no disk"));
        typed(app, 'h');
        app.open_about();
        assert!(app.modal_pager_open(), "premise");
        app.offer_waiting_wiring();
        assert_eq!(told(app), None, "said under the pager");
        app.view.project_mut().pager = None;
        assert!(app.offer_waiting_wiring());
        assert!(told(app).is_some());
    });
}

/// A codex whose home isn't known yet can't be restarted, so its line waits.
#[test]
fn a_codex_is_told_of_once_its_home_is_known() {
    with_app(|app, root| {
        let mut tab = agent_tab(app, root, AgentKind::Codex);
        tab.info.command = "codex".into();
        with_tabs(app, vec![tab]);
        connected(app, AgentKind::Codex, Part::Absent);
        assert_eq!(told(app), None, "`^a R` would be refused");
        tabs(app).active_info_mut().codex_home = Some(root.join("home/.codex"));
        assert!(app.offer_waiting_wiring());
        assert!(told(app).is_some());
    });
}

/// Each tab that ran the agent is told of as it comes to the front, once, and
/// never in the name of the tab in view.
#[test]
fn an_agent_in_a_tab_behind_is_told_of_in_front() {
    with_app(|app, root| {
        let shell = agent_tab(app, root, AgentKind::Other);
        let first = agent_tab(app, root, AgentKind::Claude);
        let second = agent_tab(app, root, AgentKind::Claude);
        with_tabs(app, vec![shell, first, second]);
        connected(app, AgentKind::Claude, Part::Absent);
        assert_eq!(told(app), None);
        for at in [1, 2] {
            app.state.flash = None;
            tabs(app).switch_to(at);
            assert!(app.offer_waiting_wiring(), "tab {at}");
            assert!(told(app).is_some());
            frame(app);
        }
        app.state.flash = None;
        tabs(app).switch_to(1);
        assert!(!app.offer_waiting_wiring(), "said twice");
    });
}

/// The line takes the place of the install's own note, so it says too that one
/// more of the agent runs in a shell.
#[test]
fn an_agent_in_a_shell_beside_it_is_told_of_too() {
    with_app(|app, root| {
        app.view.term_size = (120, 24);
        let claude = agent_tab(app, root, AgentKind::Claude);
        let shell = shell_running_claude(app, root);
        with_tabs(app, vec![claude, shell]);
        connected(app, AgentKind::Claude, Part::Absent);
        let said = told(app).expect("the line");
        assert!(said.contains("in a shell"), "{said}");
        assert!(frame(app).contains(&said), "cut short: {said}");
    });
}

/// The line waits for a question that is up.
#[test]
fn the_line_waits_for_a_question() {
    with_app(|app, root| {
        let tab = agent_tab(app, root, AgentKind::Claude);
        with_tabs(app, vec![tab]);
        let other = Prompt::simple(PromptKind::RemoveConfirm, "remove? ");
        app.state.mode = Mode::Prompting(other);
        connected(app, AgentKind::Claude, Part::Absent);
        assert!(!app.flash_text().unwrap_or_default().contains("^a R"));
        app.state.mode = Mode::Normal;
        assert!(app.offer_waiting_wiring());
        assert!(told(app).is_some());
    });
}

/// Nothing is said where a restart would bring nothing: the tools were there
/// already, the agent has ended, or it was taken out again meanwhile. Of an
/// agent in a shell the install's own note says it needs one, with no key:
/// `^a R` would start the shell again.
#[test]
fn nothing_is_said_where_a_restart_would_not_help() {
    with_app(|app, root| {
        let tab = agent_tab(app, root, AgentKind::Claude);
        with_tabs(app, vec![tab]);
        connected(app, AgentKind::Claude, Part::Current);
        assert_eq!(told(app), None, "it had them");
    });
    with_app(|app, root| {
        let tab = agent_tab(app, root, AgentKind::Claude);
        with_tabs(app, vec![tab]);
        tabs(app).active_mut().end_for_restart();
        let mut patience = crate::patience::Patience::new("the program to end");
        while !tabs(app).active().is_closed() {
            patience.tick(String::new);
            tabs(app).active_mut().drain_output();
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        connected(app, AgentKind::Claude, Part::Absent);
        assert_eq!(told(app), None, "it has ended");
    });
    with_app(|app, root| {
        let shell = agent_tab(app, root, AgentKind::Other);
        let claude = agent_tab(app, root, AgentKind::Claude);
        with_tabs(app, vec![shell, claude]);
        connected(app, AgentKind::Claude, Part::Absent);
        app.start_wiring(AgentKind::Claude, WiringOp::Remove);
        app.apply_wiring_outcomes();
        tabs(app).switch_to(1);
        app.offer_waiting_wiring();
        assert_eq!(told(app), None, "it was unwired");
    });
    with_app(|app, root| {
        let shell = shell_running_claude(app, root);
        with_tabs(app, vec![shell]);
        connected(app, AgentKind::Claude, Part::Absent);
        assert_eq!(told(app), None, "it runs in a shell");
        let said = app.flash_text().unwrap_or_default();
        assert!(said.contains("restart claude"), "{said}");
    });
}
