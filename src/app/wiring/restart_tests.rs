//! #2726: an agent that was running when it was connected finds spyc's tools
//! only once it restarts, so spyc offers that, and the user says.

use std::path::Path;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use super::tests::{shell_running_claude, with_app};
use super::*;
use crate::app::Effect;
use crate::pane::tabs::AgentActivity;
use crate::pane::{Pane, PaneTabs, TabEntry, TabInfo};
use crate::wiring::Part;

/// A tab of `kind`'s own, a `cat` standing in for the agent.
fn agent_tab(app: &mut App, dir: &Path, kind: AgentKind) -> TabEntry {
    let wake = app.make_pane_wake();
    let context = &app.view.project().context_path;
    let pane = Pane::spawn("cat", 24, 80, dir, context, wake).expect("spawn cat");
    let mut info = TabInfo::new("cat", dir);
    info.agent_hint = Some(kind);
    TabEntry::new(pane, info)
}

fn with_tabs(app: &mut App, tabs: Vec<TabEntry>) {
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
/// loop makes its offers.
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

fn question(app: &App) -> Option<String> {
    match &app.state.mode {
        Mode::Prompting(prompt) => Some(prompt.prefix.clone()),
        Mode::Normal => None,
    }
}

/// `c` typed once what is up has been drawn.
fn typed(app: &mut App, c: char) -> Vec<Effect> {
    use std::sync::atomic::Ordering::SeqCst;
    app.note_frame_drawn(app.runtime.inputs_read.load(SeqCst));
    app.runtime.inputs_handled = app.runtime.inputs_read.fetch_add(1, SeqCst) + 1;
    app.handle_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE))
        .unwrap()
}

/// The offer names the agent and why, once, and `n` leaves the agent running.
#[test]
fn an_agent_running_as_it_is_connected_is_offered_a_restart() {
    for kind in wiring::KINDS {
        with_app(|app, root| {
            let tab = agent_tab(app, root, kind);
            with_tabs(app, vec![tab]);
            let id = front_id(app);
            connected(app, kind, Part::Absent);
            let asked = question(app).unwrap_or_else(|| panic!("{kind:?}: nothing offered"));
            assert!(asked.contains("spyc's tools"), "{asked}");
            assert!(asked.contains("Restart"), "{asked}");
            assert!(!asked.contains("is working"), "{asked}");
            // It has reported nothing yet, so spyc only guesses it is idle.
            assert!(asked.contains("ends any turn"), "{asked}");
            typed(app, 'n');
            assert_eq!(question(app), None);
            assert!(!app.offer_waiting_wiring(), "offered twice");
            assert_eq!(front_id(app), id, "restarted on `n`");
        });
    }
}

/// An agent started by a wrapper has a conversation a restart leaves: the
/// offer says why it would start fresh, not that there is none.
#[test]
fn the_offer_says_why_a_conversation_would_not_come_back() {
    with_app(|app, root| {
        let tab = agent_tab(app, root, AgentKind::Codex);
        with_tabs(app, vec![tab]);
        connected(app, AgentKind::Codex, Part::Absent);
        let asked = question(app).expect("the offer");
        assert!(asked.contains("runs through its own command"), "{asked}");
        assert!(!asked.contains("no conversation"), "{asked}");
    });
}

/// A codex whose home isn't known yet can't be restarted, so its offer waits.
#[test]
fn a_codex_is_offered_its_restart_once_its_home_is_known() {
    with_app(|app, root| {
        let mut tab = agent_tab(app, root, AgentKind::Codex);
        tab.info.command = "codex".into();
        with_tabs(app, vec![tab]);
        connected(app, AgentKind::Codex, Part::Absent);
        assert_eq!(question(app), None, "it can't be restarted yet");
        tabs(app).active_info_mut().codex_home = Some(root.join("home/.codex"));
        assert!(app.offer_waiting_wiring());
        assert!(question(app).is_some());
    });
}

/// `y` restarts that tab, in its place.
#[test]
fn yes_restarts_the_agent() {
    with_app(|app, root| {
        let two = [(); 2].map(|()| agent_tab(app, root, AgentKind::Claude));
        with_tabs(app, two.into());
        let behind = tabs(app).tabs()[1].info.id.clone();
        let id = front_id(app);
        connected(app, AgentKind::Claude, Part::Absent);
        assert!(question(app).is_some(), "premise");
        typed(app, 'y');
        assert_ne!(front_id(app), id, "{:?}", app.flash_text());
        assert_eq!(tabs(app).tabs().len(), 2);
        assert_eq!(tabs(app).tabs()[1].info.id, behind, "the other one too");
    });
}

/// A key typed to the agent as the offer comes up is the agent's (#326), and
/// restarts nothing.
#[test]
fn any_other_key_goes_on_and_restarts_nothing() {
    with_app(|app, root| {
        let tab = agent_tab(app, root, AgentKind::Claude);
        with_tabs(app, vec![tab]);
        app.state.active_project_mut().focus = crate::app::state::Focus::Pane;
        let id = front_id(app);
        connected(app, AgentKind::Claude, Part::Absent);
        assert!(question(app).is_some(), "premise");
        let effects = typed(app, 'h');
        assert!(
            matches!(effects.as_slice(), [Effect::SendToPane { .. }]),
            "`h` didn't go to the agent"
        );
        assert_eq!(question(app), None);
        assert_eq!(front_id(app), id);
    });
}

/// An agent in a turn is said to be working. One that began a turn under the
/// offer is asked about again: `y` was given for an idle one.
#[test]
fn a_working_agent_is_never_offered_as_if_it_were_idle() {
    use AgentActivity::{Blocked, Idle, Waiting, Working};
    for turn in [Working, Blocked, Waiting] {
        with_app(|app, root| {
            let tab = agent_tab(app, root, AgentKind::Claude);
            with_tabs(app, vec![tab]);
            tabs(app).active_info_mut().activity = turn;
            connected(app, AgentKind::Claude, Part::Absent);
            let asked = question(app).expect("the offer");
            assert!(asked.contains("is working"), "{turn:?}: {asked}");
        });
        with_app(|app, root| {
            let tab = agent_tab(app, root, AgentKind::Claude);
            with_tabs(app, vec![tab]);
            let id = front_id(app);
            tabs(app).active_info_mut().activity = Idle;
            connected(app, AgentKind::Claude, Part::Absent);
            assert!(!question(app).expect("the offer").contains("is working"));
            tabs(app).active_info_mut().activity = turn;
            typed(app, 'y');
            assert_eq!(front_id(app), id, "{turn:?}: its turn was ended");
            let asked = question(app).expect("asked again");
            assert!(asked.contains("is working"), "{turn:?}: {asked}");
            typed(app, 'y');
            assert_ne!(front_id(app), id, "{turn:?}: told, and still not");
        });
    }
}

/// An agent in a tab behind is offered its restart as its tab comes to the
/// front, not in the name of the tab in view.
#[test]
fn an_agent_in_a_tab_behind_is_asked_about_in_front() {
    with_app(|app, root| {
        let shell = agent_tab(app, root, AgentKind::Other);
        let claude = agent_tab(app, root, AgentKind::Claude);
        with_tabs(app, vec![shell, claude]);
        connected(app, AgentKind::Claude, Part::Absent);
        assert_eq!(question(app), None);
        tabs(app).switch_to(1);
        assert!(app.offer_waiting_wiring());
        assert!(question(app).expect("the offer").contains("spyc's tools"));
    });
}

/// The offer takes no other question's place.
#[test]
fn the_offer_waits_for_another_question() {
    with_app(|app, root| {
        let tab = agent_tab(app, root, AgentKind::Claude);
        with_tabs(app, vec![tab]);
        let other = Prompt::simple(PromptKind::RemoveConfirm, "remove? ");
        app.state.mode = Mode::Prompting(other);
        connected(app, AgentKind::Claude, Part::Absent);
        assert_eq!(question(app).as_deref(), Some("remove? "));
        app.state.mode = Mode::Normal;
        assert!(app.offer_waiting_wiring());
    });
}

/// Nothing is offered where a restart would bring nothing: the tools were
/// there already, the agent has ended, or it was taken out again meanwhile.
/// Nor is a shell offered a restart for the agent in it: spyc only says so.
#[test]
fn nothing_is_offered_where_a_restart_would_not_help() {
    with_app(|app, root| {
        let tab = agent_tab(app, root, AgentKind::Claude);
        with_tabs(app, vec![tab]);
        connected(app, AgentKind::Claude, Part::Current);
        assert_eq!(question(app), None, "it had them");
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
        assert_eq!(question(app), None, "it has ended");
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
        assert_eq!(question(app), None, "it was unwired");
    });
    with_app(|app, root| {
        let shell = shell_running_claude(app, root);
        with_tabs(app, vec![shell]);
        connected(app, AgentKind::Claude, Part::Absent);
        assert_eq!(question(app), None, "it runs in a shell");
        let said = app.flash_text().unwrap_or_default();
        assert!(said.contains("restart claude"), "{said}");
    });
}
