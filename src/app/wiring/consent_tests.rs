//! What is typed and pasted at the question whether to connect an agent, which
//! comes up while the user may be writing to that agent (#326, #2726).

use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};

use super::restart_tests::{agent_tab, frame, in_the_pane, reaches_the_agent, typed, with_tabs};
use super::tests::with_app;
use super::*;
use crate::app::Effect;
use crate::app::effect::PaneInput;

/// The question for `agent`, up and drawn over its tab, which has the keyboard.
fn asked(test: impl Fn(&mut App)) {
    with_app(|app, root| {
        let tab = agent_tab(app, root, AgentKind::Claude);
        with_tabs(app, vec![tab]);
        in_the_pane(app);
        app.offer_wiring(AgentKind::Claude);
        assert!(asks(app, AgentKind::Claude), "premise");
        test(app);
    });
}

fn asks(app: &App, kind: AgentKind) -> bool {
    matches!(
        &app.state.mode,
        Mode::Prompting(Prompt { kind: PromptKind::HookConsent { agent }, .. }) if *agent == kind
    )
}

fn pasted(effects: &[Effect]) -> Option<&str> {
    match effects {
        [
            Effect::SendToPane {
                input: PaneInput::Paste { text },
                ..
            },
        ] => Some(text),
        _ => None,
    }
}

const PASTE: &str = "yes, my\npaste";

/// A paste is no answer, though it begins with a `y`: as a key that is none
/// does, it puts the question off, and goes on whole to the agent.
#[test]
fn a_paste_at_the_question_goes_on_to_the_agent() {
    asked(|app| {
        frame(app);
        // Input like any other, read after the frame.
        app.runtime.inputs_handled += 1;
        let effects = app.handle_paste(PASTE.into());
        assert_eq!(pasted(&effects), Some(PASTE));
        assert_eq!(wiring_consent::answer(AgentKind::Claude), None);
        assert!(matches!(app.state.mode, Mode::Normal));
        let said = app.flash_text().unwrap_or_default();
        assert!(said.contains("claude not set up"), "{said}");
    });
}

/// One made before the question was drawn goes on too, and leaves it up.
#[test]
fn a_paste_from_before_the_question_was_drawn_leaves_it_up() {
    asked(|app| {
        if let Mode::Prompting(prompt) = &mut app.state.mode {
            prompt.hold_until_drawn();
        }
        let effects = app.handle_paste(PASTE.into());
        assert_eq!(pasted(&effects), Some(PASTE));
        assert_eq!(wiring_consent::answer(AgentKind::Claude), None);
        assert!(asks(app, AgentKind::Claude));
    });
}

/// With the file list in focus there is nowhere for it to go, and spyc says so.
#[test]
fn a_paste_with_nowhere_to_go_is_said_to_be_ignored() {
    asked(|app| {
        app.state.active_project_mut().focus = crate::app::state::Focus::FileList;
        frame(app);
        assert!(app.handle_paste(PASTE.into()).is_empty());
        assert_eq!(wiring_consent::answer(AgentKind::Claude), None);
        let said = app.flash_text().unwrap_or_default();
        assert!(said.contains("paste ignored"), "{said}");
    });
}

fn held(app: &mut App, c: char, kind: KeyEventKind) -> Vec<Effect> {
    frame(app);
    // However long the frame took here, the key's last press was just now.
    if let Some((_, last)) = &mut app.view.held_answer {
        *last += std::time::Duration::from_hours(1);
    }
    let key = KeyEvent::new_with_kind(KeyCode::Char(c), KeyModifiers::NONE, kind);
    app.handle_key(key).unwrap()
}

/// Once the key is let go, the same letter is the agent's at once.
#[test]
fn the_answer_let_go_and_pressed_again_is_the_agents() {
    asked(|app| {
        assert!(app.key_releases_wanted(), "asked for with the question");
        assert!(typed(app, 'y').is_empty());
        assert!(app.key_releases_wanted(), "and until the key is let go");
        let release = KeyEvent::new_with_kind(
            KeyCode::Char('y'),
            KeyModifiers::NONE,
            KeyEventKind::Release,
        );
        assert!(app.handle_key_release(release).is_empty());
        assert!(!app.key_releases_wanted());
        assert!(reaches_the_agent(&held(app, 'y', KeyEventKind::Press)));
    });
}

/// The answer's key held down, in a terminal that says so: its repeats reach
/// neither the agent nor the next question. The next other key is the agent's,
/// and so is a `y` after it.
#[test]
fn the_held_answer_goes_nowhere() {
    for (c, yes) in [('y', true), ('n', false)] {
        asked(|app| {
            assert!(typed(app, c).is_empty());
            assert_eq!(wiring_consent::answer(AgentKind::Claude), Some(yes));
            for _ in 0..3 {
                let went = held(app, c, KeyEventKind::Repeat);
                assert!(went.is_empty(), "{c}: to the agent");
            }
            app.offer_wiring(AgentKind::Agy);
            for _ in 0..3 {
                assert!(held(app, c, KeyEventKind::Repeat).is_empty());
            }
            assert!(asks(app, AgentKind::Agy), "{c}: it answered");
            assert_eq!(wiring_consent::answer(AgentKind::Agy), None);
            assert!(reaches_the_agent(&typed(app, 'h')));
            assert!(reaches_the_agent(&typed(app, c)));
        });
    }
}

/// Where the terminal sends a held key as more presses, one may as well be
/// typed: the agent gets it (#2796). But it never answers the next question.
#[test]
fn a_press_that_may_be_the_held_answer_is_the_agents_and_answers_nothing() {
    for (c, yes) in [('y', true), ('n', false)] {
        asked(|app| {
            assert!(typed(app, c).is_empty());
            assert_eq!(wiring_consent::answer(AgentKind::Claude), Some(yes));
            for _ in 0..3 {
                let went = held(app, c, KeyEventKind::Press);
                assert!(reaches_the_agent(&went), "{c}: lost");
            }
            app.offer_wiring(AgentKind::Agy);
            for _ in 0..3 {
                assert!(held(app, c, KeyEventKind::Press).is_empty());
            }
            assert!(asks(app, AgentKind::Agy), "{c}: it answered");
            assert_eq!(wiring_consent::answer(AgentKind::Agy), None);
        });
    }
}

/// With the file list in focus it would be a command: it goes nowhere.
#[test]
fn a_press_that_may_be_the_held_answer_is_no_key_of_the_lists() {
    asked(|app| {
        assert!(typed(app, 'y').is_empty());
        app.state.active_project_mut().focus = crate::app::state::Focus::FileList;
        assert!(held(app, 'y', KeyEventKind::Press).is_empty());
        assert!(!app.state.resolver.is_pending(), "it began a `yy`");
    });
}

/// Nor does it answer the agent's own question, where spyc knows of one.
#[test]
fn a_press_that_may_be_the_held_answer_answers_no_agent() {
    asked(|app| {
        assert!(typed(app, 'y').is_empty());
        let tabs = app.runtime.project_mut().pane_tabs.as_mut().unwrap();
        tabs.active_info_mut().activity = crate::pane::AgentActivity::Blocked;
        assert!(held(app, 'y', KeyEventKind::Press).is_empty());
    });
}

/// Nor does a key held at the agent since before the question answer it: its
/// repeats stay the agent's, and the question stays up.
#[test]
fn a_y_held_since_before_the_question_answers_nothing() {
    asked(|app| {
        assert!(reaches_the_agent(&held(app, 'y', KeyEventKind::Repeat)));
        assert!(asks(app, AgentKind::Claude));
        assert_eq!(wiring_consent::answer(AgentKind::Claude), None);
        assert!(typed(app, 'y').is_empty());
        assert_eq!(wiring_consent::answer(AgentKind::Claude), Some(true));
    });
}

/// Start a look at claude, which nobody was asked about, whose worker has read
/// by the time this returns.
fn looked_at(app: &mut App) {
    let (wake, woken) = std::sync::mpsc::channel();
    app.runtime.pane_wake_tx = Some(wake);
    app.offer_wiring(AgentKind::Claude);
    // A worker lands and then wakes the loop whatever becomes of it.
    woken.recv().expect("the look lands");
    assert!(!asks(app, AgentKind::Claude), "premise: not taken in yet");
}

/// What a worker read may be older than the user's answer, which stands.
#[test]
fn an_answer_given_while_a_look_is_out_is_not_asked_for_again() {
    with_app(|app, _| {
        looked_at(app);
        app.answer_wiring(AgentKind::Claude, false);
        app.apply_wiring_outcomes();
        app.runtime.pane_wake_tx = None;
        assert!(
            !asks(app, AgentKind::Claude),
            "asked on what was read before"
        );
        app.offer_wiring(AgentKind::Claude);
        assert!(!asks(app, AgentKind::Claude));
        assert_eq!(wiring_consent::answer(AgentKind::Claude), Some(false));
    });
}

/// A look that lands under another question leaves that one up, and its own
/// comes once nothing is asked.
#[test]
fn a_look_that_lands_under_another_question_waits_for_it_to_close() {
    with_app(|app, _| {
        looked_at(app);
        let other = Prompt::simple(PromptKind::QuitConfirm, "quit? ");
        app.state.mode = Mode::Prompting(other);
        assert!(!app.apply_wiring_outcomes(), "a frame for nothing");
        assert!(!asks(app, AgentKind::Claude), "it took the other's place");
        app.state.mode = Mode::Normal;
        app.runtime.pane_wake_tx = None;
        app.offer_waiting_wiring();
        assert!(asks(app, AgentKind::Claude), "it is never asked");
    });
}
