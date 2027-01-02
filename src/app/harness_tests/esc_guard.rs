//! The `Esc` guard (#925). With Claude Code's `/vim` on, an `Esc` in NORMAL
//! mode interrupts the running turn, so a bare `Esc` to a working Claude tab
//! whose prompt isn't in INSERT mode is dropped and flashed, while `Shift-Esc`
//! and `^a Esc` send a plain `Esc`. Each case presses its keys through
//! `handle_key`, with the mode landed as `spyc --statusline` forwards it.
//!
//! The statusline is late: a second `Esc` can follow the one that leaves
//! INSERT mode before it says NORMAL. So that first `Esc` moves the mode
//! itself, and it ends no turn.

use super::agent_readiness::agent_app;
use super::jar_start::short_dir;
use super::*;
use crate::agent::claude_statusline::{Statusline, project_bytes};
use crate::agent::status_hook::StatusHookEvent;
use crate::app::effect::{PaneInput, PaneTarget};
use crate::mcp_cmd::McpCommand;
use crate::pane::AgentActivity;
use crate::pane::engine::{ProgramEvent, ProgramState, ProgramStatus};
use crate::pane::jar::test_dir::TestDir;
use serde_json::{Value, json};
use std::time::Duration;

mod handed_over;

fn esc() -> KeyEvent {
    KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)
}

fn shift_esc() -> KeyEvent {
    KeyEvent::new(KeyCode::Esc, KeyModifiers::SHIFT)
}

fn ctrl_a() -> KeyEvent {
    KeyEvent::new(KeyCode::Char('a'), KeyModifiers::CONTROL)
}

pub(super) fn active(app: &App) -> &crate::pane::tabs::TabInfo {
    app.runtime
        .project()
        .pane_tabs
        .as_ref()
        .expect("a pane tab")
        .active_info()
}

fn ctrl(letter: char) -> KeyEvent {
    KeyEvent::new(KeyCode::Char(letter), KeyModifiers::CONTROL)
}

/// Settle the tab's dot as it would be `after` from now.
fn settle(app: &mut App, after: Duration) {
    app.settle_agent_activity(std::time::Instant::now() + after, &mut RunCtx::for_test());
}

/// A tab running `agent` with the keyboard, its `status` reported and
/// settled. `cat` is no agent: it takes no report.
fn agent_tab(jars: &TestDir, dir: &std::path::Path, agent: &str, status: &str) -> App {
    let mut app = agent_app(jars, dir, agent);
    app.set_pane_focus(true);
    app.execute_mcp_command(McpCommand::ReportStatus {
        pane_id: None,
        pane: None,
        status: status.into(),
        ttl_ms: Some(120_000),
        note: Some("a build".into()),
        session_id: None,
        claude_home: None,
        claude_credential: None,
        hook_event: None,
    });
    settle(&mut app, Duration::ZERO);
    let expected = if agent == "cat" {
        AgentActivity::Unknown
    } else {
        AgentActivity::reportable(status).expect("a reportable status")
    };
    assert_eq!(active(&app).activity, expected, "premise: {agent} {status}");
    app
}

/// A Claude tab with the keyboard, its `status` reported and settled.
pub(super) fn claude(jars: &TestDir, dir: &std::path::Path, status: &str) -> App {
    agent_tab(jars, dir, "claude", status)
}

/// Claude Code's statusline `input` on the active tab, as `spyc --statusline`
/// forwards it: projected, across the socket, and landed.
pub(super) fn statusline(app: &mut App, input: &Value) {
    let projected = project_bytes(input.to_string().as_bytes());
    let wire = serde_json::to_value(&projected).expect("the projection serializes");
    let received: Statusline = serde_json::from_value(wire).expect("the server reads it");
    let pane_id = active(app).id.clone();
    app.execute_mcp_command(McpCommand::Statusline {
        pane_id,
        statusline: received.bounded(),
    });
}

/// A statusline input with vim mode on, in `mode`.
pub(super) fn vim(mode: &str) -> Value {
    json!({"context_window": {"context_window_size": 200_000}, "vim": {"mode": mode}})
}

/// A statusline input with vim mode off.
fn no_vim() -> Value {
    json!({"context_window": {"context_window_size": 200_000}})
}

/// What spyc's status hook sends for Claude Code's `event`.
fn hook(app: &mut App, status: &str, event: &str) {
    app.execute_mcp_command(McpCommand::ReportStatus {
        pane_id: None,
        pane: None,
        status: status.into(),
        ttl_ms: None,
        note: None,
        session_id: Some("session-1".into()),
        claude_home: None,
        claude_credential: None,
        hook_event: StatusHookEvent::from_value(&json!({"hook_event_name": event})),
    });
}

/// Press `key` and deliver what it sends, as the loop does before it takes the
/// next key. Returns the bytes sent.
fn press(app: &mut App, key: KeyEvent) -> Option<Vec<u8>> {
    let fx = app.handle_key(key).unwrap();
    let sent = fx.pane_bytes();
    execute(app, fx);
    sent
}

fn blocked_flash(mode: &str, through: &str) -> String {
    format!("`Esc` blocked: claude is working in vim {mode} mode. `{through}` interrupts it.")
}

/// A working Claude tab outside INSERT mode: a bare `Esc` would interrupt the
/// turn, so nothing reaches the pane, and the flash names the key that does.
#[test]
fn a_bare_esc_to_a_working_claude_outside_insert_mode_is_dropped_and_flashed() {
    for mode in ["NORMAL", "VISUAL", "VISUAL LINE"] {
        let tmp = short_dir();
        crate::state::with_state_root(tmp.path(), || {
            let mut app = claude(&tmp, tmp.path(), "working");
            statusline(&mut app, &vim(mode));
            let fx = app.handle_key(esc()).unwrap();
            assert_eq!(fx.pane_bytes(), None, "{mode}: {fx:?}");
            assert_eq!(
                app.flash_text(),
                Some(blocked_flash(mode, "^a Esc").as_str()),
                "{mode}"
            );
        });
    }
}

/// On a terminal that reports Shift, the flash names `Shift-Esc`.
#[test]
fn the_flash_names_shift_esc_where_the_terminal_reports_shift() {
    let tmp = short_dir();
    crate::state::with_state_root(tmp.path(), || {
        let mut app = claude(&tmp, tmp.path(), "working");
        app.set_shift_esc(true);
        statusline(&mut app, &vim("NORMAL"));
        assert!(app.handle_key(esc()).unwrap().is_empty());
        assert_eq!(
            app.flash_text(),
            Some(blocked_flash("NORMAL", "Shift-Esc").as_str())
        );
    });
}

/// The guard fails open: in INSERT mode, with vim off or in a mode spyc
/// doesn't know, in any state but `working`, and in any other agent's tab, a
/// bare `Esc` goes through as typed.
#[test]
fn esc_goes_through_wherever_it_cannot_interrupt_a_vim_normal_turn() {
    let cases = [
        ("claude", "working", Some("INSERT")),
        ("claude", "working", None),
        ("claude", "working", Some("REPLACE")),
        ("claude", "idle", Some("NORMAL")),
        ("claude", "done", Some("NORMAL")),
        ("claude", "blocked", Some("NORMAL")),
        ("claude", "waiting", Some("NORMAL")),
        ("codex", "working", Some("NORMAL")),
        ("cat", "working", Some("NORMAL")),
    ];
    for case @ (agent, status, mode) in cases {
        let tmp = short_dir();
        crate::state::with_state_root(tmp.path(), || {
            let mut app = agent_tab(&tmp, tmp.path(), agent, status);
            if let Some(mode) = mode {
                statusline(&mut app, &vim(mode));
            }
            let fx = app.handle_key(esc()).unwrap();
            assert_eq!(fx.pane_bytes(), Some(vec![0x1b]), "{case:?}");
            assert_eq!(app.flash_text(), None, "{case:?}");
        });
    }
}

/// The mode is the newest report's: one with vim on sets it, and one without
/// clears it.
#[test]
fn the_newest_statusline_report_decides_the_mode() {
    let tmp = short_dir();
    crate::state::with_state_root(tmp.path(), || {
        let mut app = claude(&tmp, tmp.path(), "working");
        for (input, passes) in [
            (vim("NORMAL"), false),
            (vim("INSERT"), true),
            (vim("NORMAL"), false),
            (no_vim(), true),
        ] {
            statusline(&mut app, &input);
            let fx = app.handle_key(esc()).unwrap();
            assert_eq!(fx.pane_bytes().is_some(), passes, "after {input}");
        }
    });
}

/// `[pane] claude_esc_guard = false` turns the guard off.
#[test]
fn claude_esc_guard_false_lets_esc_through() {
    let tmp = short_dir();
    crate::state::with_state_root(tmp.path(), || {
        let rc = tmp.path().join("spycrc.toml");
        for (on, passes) in [(false, true), (true, false)] {
            std::fs::write(&rc, format!("[pane]\nclaude_esc_guard = {on}\n")).unwrap();
            let mut app = claude(&tmp, tmp.path(), "working");
            app.state.active_project_mut().config =
                crate::config::Config::load_from(&[Some(&rc)]).unwrap();
            statusline(&mut app, &vim("NORMAL"));
            let fx = app.handle_key(esc()).unwrap();
            assert_eq!(fx.pane_bytes().is_some(), passes, "claude_esc_guard = {on}");
        }
    });
}

/// Deliver `fx`'s pane input the way the executor does.
fn execute(app: &mut App, fx: Vec<Effect>) {
    for effect in fx {
        if let Effect::SendToPane {
            target: PaneTarget::Active,
            input,
            ..
        } = effect
        {
            app.execute_pane_input(PaneTarget::Active, input, None, None);
        }
    }
}

/// `Shift-Esc` gets past the guard as a plain `Esc`, and spyc counts it as the
/// interrupt it is: the tab's `working` report is retired.
#[test]
fn shift_esc_sends_a_plain_esc_that_interrupts_the_turn() {
    let tmp = short_dir();
    crate::state::with_state_root(tmp.path(), || {
        let mut app = claude(&tmp, tmp.path(), "working");
        statusline(&mut app, &vim("NORMAL"));
        let fx = app.handle_key(shift_esc()).unwrap();
        assert_eq!(fx.pane_bytes(), Some(vec![0x1b]), "{fx:?}");
        assert_eq!(app.flash_text(), None);
        execute(&mut app, fx);
        assert!(
            active(&app).reported.is_none(),
            "the interrupt retires the working report"
        );
    });
}

/// `^a Esc` sends a plain `Esc` on every terminal and to every tab: past the
/// guard to a working Claude in NORMAL mode, and to a shell.
#[test]
fn ctrl_a_esc_sends_a_plain_esc_to_any_tab() {
    for agent in ["claude", "cat"] {
        let tmp = short_dir();
        crate::state::with_state_root(tmp.path(), || {
            let mut app = agent_tab(&tmp, tmp.path(), agent, "working");
            statusline(&mut app, &vim("NORMAL"));
            assert!(app.handle_key(ctrl_a()).unwrap().is_empty(), "the prefix");
            let fx = app.handle_key(esc()).unwrap();
            assert_eq!(fx.pane_bytes(), Some(vec![0x1b]), "{agent}: {fx:?}");
            assert_eq!(app.flash_text(), None, "{agent}");
            execute(&mut app, fx);
            assert!(
                active(&app).reported.is_none(),
                "{agent}: the interrupt retires any working report"
            );
        });
    }
}

/// An `Esc` in INSERT mode only leaves it, so the turn's `working` report
/// stays: the dot holds through a silent tool, and the guard with it.
#[test]
fn an_esc_that_leaves_insert_mode_keeps_the_working_report() {
    let tmp = short_dir();
    crate::state::with_state_root(tmp.path(), || {
        let mut app = claude(&tmp, tmp.path(), "working");
        statusline(&mut app, &vim("INSERT"));
        assert_eq!(press(&mut app, esc()), Some(vec![0x1b]));
        settle(&mut app, Duration::from_secs(10));
        assert_eq!(active(&app).activity, AgentActivity::Working);
        statusline(&mut app, &vim("NORMAL"));
        assert_eq!(press(&mut app, esc()), None, "the turn runs on");
    });
}

/// The keys that mean an interrupt retire the report in INSERT mode too, and so
/// does a bare `Esc` in another agent's tab, whatever mode it reports.
#[test]
fn an_interrupt_in_insert_mode_retires_the_working_report() {
    let cases: [(&str, &[KeyEvent]); 4] = [
        ("claude", &[shift_esc()]),
        ("claude", &[ctrl_a(), esc()]),
        ("claude", &[ctrl('c')]),
        ("agy", &[esc()]),
    ];
    for (agent, keys) in cases {
        let tmp = short_dir();
        crate::state::with_state_root(tmp.path(), || {
            let mut app = agent_tab(&tmp, tmp.path(), agent, "working");
            statusline(&mut app, &vim("INSERT"));
            for key in keys {
                press(&mut app, *key);
            }
            assert!(active(&app).reported.is_none(), "{agent} {keys:?}");
        });
    }
}

/// From the `Esc` that leaves INSERT mode on, the prompt is in NORMAL mode. A
/// second one right behind it, or the first held down, is blocked, and a
/// statusline that was under way and still says INSERT changes nothing.
#[test]
fn a_second_esc_right_behind_the_first_is_blocked() {
    let repeat = KeyEvent::new_with_kind(
        KeyCode::Esc,
        KeyModifiers::NONE,
        crossterm::event::KeyEventKind::Repeat,
    );
    for (first, second) in [
        (esc(), esc()),
        (esc(), repeat),
        (ctrl('['), ctrl('[')),
        (ctrl('['), esc()),
    ] {
        let tmp = short_dir();
        crate::state::with_state_root(tmp.path(), || {
            let mut app = claude(&tmp, tmp.path(), "working");
            statusline(&mut app, &vim("INSERT"));
            assert!(press(&mut app, first).is_some(), "it leaves INSERT");
            assert_eq!(press(&mut app, second), None, "{second:?}");
            assert_eq!(
                app.flash_text(),
                Some(blocked_flash("NORMAL", "^a Esc").as_str())
            );
            statusline(&mut app, &vim("INSERT"));
            assert_eq!(press(&mut app, second), None, "a late statusline");
        });
    }
}

/// A key let go types nothing: the first `Esc`'s own release leaves the prompt
/// in NORMAL mode.
#[test]
fn the_first_escs_release_leaves_the_second_blocked() {
    let tmp = short_dir();
    crate::state::with_state_root(tmp.path(), || {
        let mut app = claude(&tmp, tmp.path(), "working");
        statusline(&mut app, &vim("INSERT"));
        press(&mut app, esc());
        let release = PaneInput::KeyRelease(esc());
        app.execute_pane_input(PaneTarget::Active, release, None, None);
        assert_eq!(press(&mut app, esc()), None);
    });
}

/// The statusline has the last word again once it reports a mode other than
/// INSERT, or none.
#[test]
fn a_statusline_past_insert_mode_decides_again() {
    for (input, guarded) in [
        (vim("VISUAL"), true),
        (vim("NORMAL"), true),
        (no_vim(), false),
    ] {
        let tmp = short_dir();
        crate::state::with_state_root(tmp.path(), || {
            let mut app = claude(&tmp, tmp.path(), "working");
            statusline(&mut app, &vim("INSERT"));
            press(&mut app, esc());
            assert_eq!(press(&mut app, esc()), None, "premise: NORMAL");
            statusline(&mut app, &input);
            if guarded {
                assert_eq!(press(&mut app, esc()), None, "{input}");
                statusline(&mut app, &vim("INSERT"));
            }
            assert!(press(&mut app, esc()).is_some(), "{input}");
        });
    }
}

/// Anything else sent to the tab may have gone back to INSERT mode, so the
/// statusline's INSERT counts again.
#[test]
fn any_other_input_ends_the_assumed_normal_mode() {
    let key = |code| PaneInput::Key(KeyEvent::new(code, KeyModifiers::NONE));
    let inputs: [&dyn Fn() -> PaneInput; 4] = [
        &|| key(KeyCode::Char('i')),
        &|| key(KeyCode::Enter),
        &|| PaneInput::Bytes(b"text".to_vec()),
        &|| PaneInput::Paste {
            text: "text".into(),
        },
    ];
    for input in inputs {
        let tmp = short_dir();
        crate::state::with_state_root(tmp.path(), || {
            let mut app = claude(&tmp, tmp.path(), "working");
            statusline(&mut app, &vim("INSERT"));
            press(&mut app, esc());
            assert_eq!(press(&mut app, esc()), None, "premise: NORMAL");
            app.execute_pane_input(PaneTarget::Active, input(), None, None);
            assert!(press(&mut app, esc()).is_some(), "after {:?}", input());
        });
    }
}

/// An `Esc` that answers a question is the question's: the prompt keeps its
/// mode, so the next one goes through though Claude is at work again.
#[test]
fn an_esc_that_answers_a_question_leaves_the_mode_alone() {
    let tmp = short_dir();
    crate::state::with_state_root(tmp.path(), || {
        let mut app = claude(&tmp, tmp.path(), "blocked");
        statusline(&mut app, &vim("INSERT"));
        assert!(press(&mut app, esc()).is_some());
        assert!(active(&app).reported.is_none(), "the question is settled");
        hook(&mut app, "working", "UserPromptSubmit");
        assert!(press(&mut app, esc()).is_some());
    });
}

/// A tool silent for longer than a `working` report lasts leaves the dot to
/// output timing, but the turn a hook opened has not ended: the guard holds
/// until its end, a question or an interrupt.
#[test]
fn the_guard_outlasts_the_working_report_of_an_open_turn() {
    for end in ["Stop", "PermissionRequest", "Shift-Esc"] {
        let tmp = short_dir();
        crate::state::with_state_root(tmp.path(), || {
            let mut app = agent_app(&tmp, tmp.path(), "claude");
            app.set_pane_focus(true);
            hook(&mut app, "working", "UserPromptSubmit");
            statusline(&mut app, &vim("NORMAL"));
            settle(&mut app, Duration::from_mins(6));
            assert_eq!(active(&app).activity, AgentActivity::Idle, "premise");
            assert_eq!(press(&mut app, esc()), None, "the turn is open");
            match end {
                "Stop" => hook(&mut app, "done", end),
                "PermissionRequest" => hook(&mut app, "blocked", end),
                _ => assert!(press(&mut app, shift_esc()).is_some()),
            }
            settle(&mut app, Duration::from_mins(12));
            assert!(press(&mut app, esc()).is_some(), "after {end}");
        });
    }
}

/// Leaving INSERT mode in a turn whose report ran out ends it no more than in
/// one whose report is live.
#[test]
fn an_esc_that_leaves_insert_mode_keeps_an_outlasted_turn() {
    let tmp = short_dir();
    crate::state::with_state_root(tmp.path(), || {
        let mut app = agent_app(&tmp, tmp.path(), "claude");
        app.set_pane_focus(true);
        hook(&mut app, "working", "UserPromptSubmit");
        statusline(&mut app, &vim("INSERT"));
        settle(&mut app, Duration::from_mins(6));
        assert!(press(&mut app, esc()).is_some());
        assert_eq!(press(&mut app, esc()), None);
    });
}

/// The active tab's claude says `state` about itself (OSC 7501).
fn says(app: &mut App, state: ProgramState) {
    let tabs = app.runtime.project_mut().pane_tabs.as_mut();
    let info = tabs.expect("a pane tab").active_info_mut();
    info.program_said(&ProgramEvent::Status(ProgramStatus {
        id: String::new(),
        state,
        blocked_on: None,
        app: "claude-code".into(),
    }));
}

/// A claude tab with the keyboard in a turn that a hook opened, its prompt in
/// `mode`, and claude saying itself that it works.
fn in_a_turn(tmp: &TestDir, mode: &str) -> App {
    let mut app = agent_app(tmp, tmp.path(), "claude");
    app.set_pane_focus(true);
    hook(&mut app, "working", "UserPromptSubmit");
    says(&mut app, ProgramState::Working);
    statusline(&mut app, &vim(mode));
    settle(&mut app, Duration::ZERO);
    app
}

/// A long turn interrupted from another device sends no hook, but claude says
/// that it is idle, or done where its `Stop` was lost. That ends the turn for
/// the guard, once its report has run out or before (#2806).
#[test]
fn a_long_turn_that_claude_says_is_over_holds_no_esc() {
    for (over, first) in [
        (ProgramState::Idle, true),
        (ProgramState::Idle, false),
        (ProgramState::Done, false),
    ] {
        let tmp = short_dir();
        crate::state::with_state_root(tmp.path(), || {
            let mut app = in_a_turn(&tmp, "NORMAL");
            if first {
                says(&mut app, over);
            }
            settle(&mut app, Duration::from_mins(6));
            if !first {
                assert_eq!(active(&app).activity, AgentActivity::Working, "premise");
                assert_eq!(press(&mut app, esc()), None, "the turn runs");
                says(&mut app, over);
            }
            let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
            press(&mut app, enter);
            settle(&mut app, Duration::from_mins(6));
            assert_eq!(active(&app).activity, AgentActivity::Idle);
            assert!(press(&mut app, esc()).is_some(), "{over:?}, {first}");
            hook(&mut app, "working", "UserPromptSubmit");
            settle(&mut app, Duration::ZERO);
            assert_eq!(press(&mut app, esc()), None, "the next turn");
        });
    }
}

/// The same before the report runs out: the dot is idle at once, and neither
/// the guard nor a spyc that the tab is handed to takes the turn for running.
/// Claude at work again is working again, with no new hook.
#[test]
fn claudes_idle_after_a_working_report_counts_at_once() {
    let tmp = short_dir();
    crate::state::with_state_root(tmp.path(), || {
        let mut app = in_a_turn(&tmp, "NORMAL");
        assert!(active(&app).vim_to_carry().unwrap().turn_open, "premise");
        says(&mut app, ProgramState::Idle);
        settle(&mut app, Duration::ZERO);
        assert_eq!(active(&app).activity, AgentActivity::Idle);
        assert!(!active(&app).vim_to_carry().unwrap().turn_open);
        says(&mut app, ProgramState::Working);
        settle(&mut app, Duration::ZERO);
        assert_eq!(active(&app).activity, AgentActivity::Working);
        assert_eq!(press(&mut app, esc()), None, "it is at work");
        assert!(active(&app).vim_to_carry().unwrap().turn_open);
        says(&mut app, ProgramState::Idle);
        settle(&mut app, Duration::ZERO);
        assert!(press(&mut app, esc()).is_some());
    });
}

/// `Esc`, a key and `Esc` before a statusline: the key may have moved in NORMAL
/// mode or gone back to INSERT, so spyc can't tell whether the second `Esc`
/// stopped the turn. Claude says so (#2806).
#[test]
fn an_esc_that_stopped_the_turn_unseen_leaves_the_dot_idle() {
    for (key, stopped) in [('h', true), ('i', false)] {
        let tmp = short_dir();
        crate::state::with_state_root(tmp.path(), || {
            let mut app = in_a_turn(&tmp, "INSERT");
            press(&mut app, esc());
            let key = KeyEvent::new(KeyCode::Char(key), KeyModifiers::NONE);
            press(&mut app, key);
            assert!(press(&mut app, esc()).is_some(), "it goes through");
            settle(&mut app, Duration::from_secs(10));
            assert_eq!(active(&app).activity, AgentActivity::Working);
            assert_eq!(press(&mut app, esc()), None, "held in NORMAL");
            if stopped {
                says(&mut app, ProgramState::Idle);
                settle(&mut app, Duration::from_secs(10));
                assert_eq!(active(&app).activity, AgentActivity::Idle);
                assert!(press(&mut app, esc()).is_some());
            }
        });
    }
}

/// Claude is idle after a long turn and then at work again with no hook, as a
/// queued prompt's turn may be: the spyc it is handed to holds `Esc` too.
#[test]
fn a_turn_told_by_claude_alone_is_handed_over_as_running() {
    let tmp = short_dir();
    crate::state::with_state_root(tmp.path(), || {
        let mut app = in_a_turn(&tmp, "NORMAL");
        settle(&mut app, Duration::from_mins(6));
        for (state, runs) in [(ProgramState::Idle, false), (ProgramState::Working, true)] {
            says(&mut app, state);
            settle(&mut app, Duration::from_mins(6));
            let carried = active(&app).vim_to_carry().unwrap();
            assert_eq!(carried.turn_open, runs, "{state:?}");
        }
    });
}
