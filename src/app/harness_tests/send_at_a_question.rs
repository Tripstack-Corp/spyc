//! What spyc types into a tab for the user, with no Enter after it, never answers
//! what an agent there asks: `^a s`, a `[prompts]` template and `^a P`.

use super::quick_select::{
    CLAUDE_ASKS, COMPOSERS, QUESTIONS, agent_of, claude_asking, claude_waiting, over_a_program,
    over_a_screen, press, send, shows, under_an_address,
};
use super::*;
use crate::pane::{AgentActivity, ReportedStatus, TabInfo};
use crate::state::sessions::AgentKind;
use crate::test_programs::held_until;

/// What the tests pick.
const NAME: &str = "picked.txt";

/// Pick `names`, and have a template that names them.
fn pick(app: &mut App, names: &[&str]) {
    let dir = app.state.cur().listing.dir.clone();
    let project = app.state.active_project_mut();
    for name in names {
        project.left.picks.insert(&dir.join(name));
    }
    let prompts = &mut project.config.prompts;
    prompts.insert("look".into(), "see %".into());
}

fn info(app: &mut App) -> &mut TabInfo {
    let tabs = app.runtime.project_mut().pane_tabs.as_mut();
    tabs.unwrap().active_info_mut()
}

/// `^a s`, as typed.
fn ctrl_a_s(app: &mut App) {
    press(
        app,
        KeyEvent::new(KeyCode::Char('a'), KeyModifiers::CONTROL),
    );
    press(app, KeyEvent::new(KeyCode::Char('s'), KeyModifiers::NONE));
}

fn prompt(app: &mut App) {
    let effects = app.cmd_prompt("look");
    send(app, effects);
}

/// What `^a P` read of the files, as it lands.
fn piped(app: &mut App) {
    use crate::app::file_ops::FileOutcome;
    let payload = format!("\x1b[200~[file: {NAME}]\none\x1b[201~").into_bytes();
    app.runtime.file_results.land((
        app.state.active,
        FileOutcome::PipedContent {
            payload,
            count: 1,
            skipped: 0,
        },
    ));
    let (_, effects) = app.apply_file_outcomes();
    send(app, effects);
}

/// Whether the tab got the name of what is picked by now. Its program shows what
/// it is given, and a `Z` comes after all of it.
fn got_it(app: &mut App) -> bool {
    let typed = KeyEvent::new(KeyCode::Char('Z'), KeyModifiers::NONE);
    let input = crate::app::PaneInput::Key(typed);
    app.execute_pane_input(crate::app::PaneTarget::Active, input, None, None);
    shows(app, "Z");
    let tabs = app.runtime.project().pane_tabs.as_ref().unwrap();
    let lines = tabs.active().visible_lines();
    lines.concat().contains(NAME)
}

fn said(app: &App) -> String {
    app.flash_text().unwrap_or_default().to_owned()
}

/// A way to have spyc type in a tab, and what it says was not typed.
type Way = (fn(&mut App), &'static str);

/// Each of them.
const WAYS: [Way; 3] = [
    (ctrl_a_s, "the path wasn't sent: "),
    (prompt, "the prompt wasn't typed: "),
    (piped, "the files weren't sent: "),
];

/// Each way in a tab of `agent`'s that shows `screen`, `set` having changed what
/// spyc knows of it: none of them gives it a name.
#[track_caller]
fn refused(agent: &str, screen: &str, last: &str, set: impl Fn(&mut App)) {
    for (way, words) in WAYS {
        over_a_screen(agent, screen, last, |app| {
            pick(app, &[NAME]);
            set(app);
            way(app);
            let said = said(app);
            assert!(!got_it(app), "{agent} was answered: {said}\n{screen}");
            assert!(said.starts_with(words), "{agent}: {said:?}");
        });
    }
}

/// And all of them do.
#[track_caller]
fn goes(agent: &str, screen: &str, last: &str, set: impl Fn(&mut App)) {
    for (way, _) in WAYS {
        over_a_screen(agent, screen, last, |app| {
            pick(app, &[NAME]);
            set(app);
            way(app);
            let said = said(app);
            assert!(got_it(app), "{agent} got nothing: {said}\n{screen}");
        });
    }
}

/// A permission to give, a choice and words to write: each question that the
/// repository has a screen of.
#[test]
fn a_path_never_answers_a_question_on_the_screen() {
    for asks in CLAUDE_ASKS {
        refused("claude", &claude_asking(asks), "the end", |_| {});
    }
    for (path, fixture) in QUESTIONS {
        let (screen, last) = under_an_address(fixture);
        refused(agent_of(path), &screen, &last, |_| {});
    }
}

/// An agent that waits for a message gets it, and one at work with its box on the
/// screen does too, for its next.
#[test]
fn a_path_goes_to_an_agents_own_box() {
    goes("claude", &claude_waiting("❯\u{a0}"), "the end", |_| {});
    goes("claude", &claude_waiting("❯\u{a0}"), "the end", |app| {
        let now = app.view.started_at;
        info(app).reported = Some(ReportedStatus::new(AgentActivity::Working, now, now));
    });
    for (path, fixture) in COMPOSERS {
        let (screen, last) = under_an_address(fixture);
        goes(agent_of(path), &screen, &last, |_| {});
    }
}

/// A report that the agent waits for the user: a hook's, on `tool`, or with none
/// the agent's own.
pub(super) fn reports_blocked(app: &mut App, tool: Option<&str>) {
    let now = app.view.started_at;
    let mut report = ReportedStatus::new(AgentActivity::Blocked, now, now);
    report.blocked_on = tool.map(Into::into);
    info(app).reported = Some(report);
}

/// What Claude Code drew, by what it shows: `asks` or `box`.
fn claude_screens(shows: &str) -> Vec<(String, String)> {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/claude-screens");
    let mut found: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .filter(|name| name.starts_with(shows))
        .map(|name| {
            let text = std::fs::read_to_string(format!("{dir}/{name}")).unwrap();
            (name, text)
        })
        .collect();
    found.sort();
    assert!(found.len() >= 12, "{shows}: {found:?}");
    found
}

/// Claude's box is found on every screen of its own that has one, and on none
/// where a question, a dialog or a view stands in its place.
#[test]
fn claudes_box_is_found_on_its_own_screens() {
    let told = |shows: &str| -> Vec<(String, bool)> {
        let screens = claude_screens(shows).into_iter();
        let found = |text: &str| {
            let lines: Vec<String> = text.lines().map(String::from).collect();
            crate::agent::chrome::claude_box_shown(&lines)
        };
        screens.map(|(name, text)| (name, found(&text))).collect()
    };
    let wrong: Vec<_> = (told("asks").into_iter().filter(|(_, found)| *found))
        .chain(told("box").into_iter().filter(|(_, found)| !found))
        .collect();
    assert_eq!(wrong, [] as [(String, bool); 0]);
}

/// So a path goes into a draft that is scrolled in its box, and with a menu or
/// the subagents' list under it, and to no question, whatever a hook said.
#[test]
fn a_path_goes_by_what_claudes_own_screen_shows() {
    // The pane has 100 columns.
    let fits = |text: &str| text.lines().all(|row| row.chars().count() <= 100);
    for (name, text) in claude_screens("box") {
        if fits(&text) {
            let (screen, last) = under_an_address(&text);
            over_a_screen("claude", &screen, &last, |app| {
                pick(app, &[NAME]);
                reports_blocked(app, Some("Bash"));
                ctrl_a_s(app);
                assert!(got_it(app), "{name}: {}", said(app));
            });
        }
    }
    for (name, text) in claude_screens("asks") {
        let (screen, last) = under_an_address(&text);
        over_a_screen("claude", &screen, &last, |app| {
            pick(app, &[NAME]);
            ctrl_a_s(app);
            assert!(!got_it(app), "{name}: {}", said(app));
        });
    }
}

/// A `blocked` of a hook's or the program's own that nothing has taken back, as
/// after an answer or a turn that failed, stops no path once Codex's or agy's
/// composer is on the screen again. A question on it still does.
#[test]
fn a_report_that_stayed_stops_no_path_to_a_composer() {
    for (path, fixture) in COMPOSERS {
        let (screen, last) = under_an_address(fixture);
        for tool in ["Bash", "question"] {
            goes(agent_of(path), &screen, &last, |app| {
                reports_blocked(app, Some(tool));
            });
        }
        goes(agent_of(path), &screen, &last, program_says_blocked);
    }
    for (path, fixture) in QUESTIONS {
        let (screen, last) = under_an_address(fixture);
        refused(agent_of(path), &screen, &last, |app| {
            reports_blocked(app, None);
        });
    }
}

/// Codex's own hooks: a question stops a path until its answer is told of, and a
/// permission, which Codex may give itself, never does.
#[test]
fn codexs_hooks_stop_a_path_only_till_the_answer() {
    use super::blocked_label::{hook_to, permission};
    let question = |event: &str| {
        serde_json::json!({
            "hook_event_name": event, "tool_name": "request_user_input",
            "turn_id": "turn-1", "tool_use_id": "call-1"
        })
    };
    let asks = |app: &mut App| {
        hook_to(app, None, "codex-question-start", &question("PreToolUse"));
    };
    let ready = "\x1b[2J\x1b[H\x1b[?2004hready";
    refused("codex", ready, "ready", asks);
    goes("codex", ready, "ready", |app| {
        asks(app);
        hook_to(app, None, "codex-question-end", &question("PostToolUse"));
    });
    goes("codex", ready, "ready", |app| {
        hook_to(app, None, "blocked", &permission("Bash"));
    });
}

/// An agent that asked in plain words, and reports that it waits, gets the path
/// that answers it. So does Claude with its box on the screen, whatever a hook
/// said last: each of its questions takes the box's place.
#[test]
fn an_agent_that_asked_in_words_gets_the_path() {
    let claude = claude_waiting("❯\u{a0}");
    for tool in [None, Some("Bash")] {
        goes("claude", &claude, "the end", |app| {
            reports_blocked(app, tool);
        });
    }
    for (path, fixture) in COMPOSERS {
        let (screen, last) = under_an_address(fixture);
        goes(agent_of(path), &screen, &last, |app| {
            reports_blocked(app, None);
        });
    }
}

/// The tab's program told its terminal that it waits for the user.
fn program_says_blocked(app: &mut App) {
    use crate::pane::engine::{ProgramEvent, ProgramState, ProgramStatus};
    let status = ProgramStatus {
        id: String::new(),
        state: ProgramState::Blocked,
        blocked_on: None,
        app: "some-agent".into(),
    };
    info(app).program.apply(&ProgramEvent::Status(status));
}

/// A question that a hook told spyc of counts at an agent whose screen doesn't
/// show it, and so does one that a program told its terminal of.
#[test]
fn a_question_that_was_told_of_gets_no_path() {
    refused("codex", "\x1b[2J\x1b[H\x1b[?2004hready", "ready", |app| {
        reports_blocked(app, Some("Bash"));
    });
    refused("some-agent", "ready", "ready", program_says_blocked);
}

/// Where spyc has no rule for the program only a list of choices is a question.
#[test]
fn only_a_list_of_choices_stops_a_path_to_another_program() {
    let choices = "\x1b[2J\x1b[HWhich one?\r\n\r\n❯ 1. Red\r\n  2. Blue";
    refused("npx some-agent", choices, "2. Blue", |_| {});
    for (command, screen, last) in [
        ("sh", "\x1b[2J\x1b[H$ ", "$"),
        ("sh", "\x1b[2J\x1b[HOverwrite? [y/N] ", "[y/N]"),
        (
            "vim notes.md",
            "\x1b[2J\x1b[H> 1. one\r\n> 2. two\r\n\r\n1. a\r\n2. b\r\n~\r\n~\r\n-- INSERT --",
            "INSERT",
        ),
    ] {
        goes(command, screen, last, |_| {});
    }
}

/// The screen counts as it is when the path goes, not when the key was pressed.
#[test]
fn the_screen_is_looked_at_as_the_path_goes() {
    // It runs in the folder that the picks are in.
    let held = held_until(std::path::Path::new("./next.txt"));
    let then = format!("{held}; cat next.txt; exec cat -v");
    for (first, next, arrives) in [
        (
            claude_waiting("❯\u{a0}"),
            claude_asking(CLAUDE_ASKS[0]),
            false,
        ),
        (
            claude_asking(CLAUDE_ASKS[0]),
            claude_waiting("❯\u{a0}"),
            true,
        ),
    ] {
        let of = ("claude", first.as_str(), "the end");
        over_a_program(&then, (40, 100), of, |app| {
            pick(app, &[NAME]);
            let effects = app.send_selection_to_pane();
            let dir = app.state.cur().listing.dir.clone();
            let shown = next.replace("the end", "the next");
            std::fs::write(dir.join("next.tmp"), shown).unwrap();
            std::fs::rename(dir.join("next.tmp"), dir.join("next.txt")).unwrap();
            shows(app, "the next");
            send(app, effects);
            assert_eq!(got_it(app), arrives, "{}", said(app));
        });
    }
}

/// A tab scrolled back shows older lines, and it is the live screen that tells.
#[test]
fn a_tab_scrolled_back_is_asked_by_its_live_screen() {
    let older: String = (1..=60).fold(String::new(), |all, n| all + &format!("line {n}\r\n"));
    let live = |screen: &str| format!("{older}{}", screen.replace("\x1b[2J\x1b[H", ""));
    for (screen, arrives) in [
        (claude_waiting("❯\u{a0}"), true),
        (claude_asking(CLAUDE_ASKS[1]), false),
    ] {
        over_a_screen("claude", &live(&screen), "the end", |app| {
            pick(app, &[NAME]);
            let tabs = app.runtime.project_mut().pane_tabs.as_mut().unwrap();
            tabs.active_mut().enter_scroll_mode();
            tabs.active_mut().scroll_to_top();
            let top = tabs.active().visible_lines();
            assert_eq!(top.first().map(String::as_str), Some("line 1"), "premise");
            let effects = app.send_selection_to_pane();
            send(app, effects);
            let tabs = app.runtime.project_mut().pane_tabs.as_mut().unwrap();
            let still = tabs.active().visible_lines();
            assert_eq!(still, top, "the look moved what is shown");
            tabs.active_mut().exit_scroll_mode();
            assert_eq!(got_it(app), arrives, "{}", said(app));
        });
    }
}

/// A `claude` typed into a shell tab is asked by its own rules, and the shell
/// by a shell's once it is back; a narrow pane and one that is out of view are
/// asked as any other.
#[test]
fn an_agent_in_a_shell_a_narrow_pane_and_a_hidden_one() {
    let runs_claude = |app: &mut App| {
        info(app).running = Some(crate::pane::RunningAgent {
            kind: AgentKind::Claude,
            pid: 1,
            started_epoch_secs: 0,
            backgrounded: false,
            on_shared_daemon: false,
        });
    };
    let free_text = " ☐ Name\r\n\r\nWhat is it called?\r\n\r\n  Type here";
    goes("zsh", &claude_waiting("❯\u{a0}"), "the end", runs_claude);
    refused("zsh", &claude_asking(free_text), "the end", runs_claude);
    goes("zsh", &claude_asking(free_text), "the end", |app| {
        runs_claude(app);
        info(app).running.as_mut().unwrap().backgrounded = true;
    });

    let hide = |app: &mut App| app.state.active_project_mut().pane.pane_hidden = true;
    let question = claude_asking(CLAUDE_ASKS[0]);
    for (way, words) in WAYS {
        let of = ("claude", question.as_str(), "the end");
        over_a_program("exec cat -v", (40, 100), of, |app| {
            pick(app, &[NAME]);
            hide(app);
            way(app);
            assert!(said(app).starts_with(words), "{}", said(app));
            assert!(!got_it(app));
        });
    }

    let narrow = |screen: String| screen.replace(&"─".repeat(100), &"─".repeat(24));
    for (screen, arrives) in [
        (claude_waiting("❯\u{a0}"), true),
        (claude_asking(free_text), false),
    ] {
        let screen = narrow(screen);
        let of = ("claude", screen.as_str(), "the end");
        over_a_program("exec cat -v", (40, 24), of, |app| {
            pick(app, &[NAME]);
            ctrl_a_s(app);
            assert_eq!(got_it(app), arrives, "{}", said(app));
        });
    }
}

/// Of several picked none goes, and a template that isn't typed leaves the
/// keyboard where it was: the next `Enter` would answer.
#[test]
fn none_of_several_goes_and_the_keyboard_stays() {
    let question = claude_asking(CLAUDE_ASKS[0]);
    over_a_screen("claude", &question, "the end", |app| {
        pick(app, &[NAME, "another.txt"]);
        ctrl_a_s(app);
        assert!(!got_it(app), "{}", said(app));
        assert!(
            said(app).starts_with("the paths weren't sent: "),
            "{}",
            said(app)
        );
    });
    for (screen, arrives) in [(claude_waiting("❯\u{a0}"), true), (question, false)] {
        over_a_screen("claude", &screen, "the end", |app| {
            pick(app, &[NAME]);
            app.set_pane_focus(false);
            prompt(app);
            assert_eq!(app.state.pane_focused(), arrives, "{}", said(app));
        });
    }
}

/// What `^a P` asked `[y/N]` for, as it is large, isn't sent at a question that
/// came since.
#[test]
fn a_confirmed_pipe_never_answers_a_question() {
    let of = ("claude", claude_asking(CLAUDE_ASKS[0]));
    over_a_screen(of.0, &of.1, "the end", |app| {
        let input = crate::app::PaneInput::ConfirmedPipe {
            bytes: format!("\x1b[200~{NAME}\x1b[201~").into_bytes(),
            tab_id: info(app).id.clone(),
        };
        let target = crate::app::PaneTarget::Active;
        app.execute_pane_input(
            target,
            input,
            Some("piped".into()),
            Some("couldn't send to the tab"),
        );
        assert!(!got_it(app), "{}", said(app));
        assert!(
            said(app).starts_with("the files weren't sent: "),
            "{}",
            said(app)
        );
    });
}

/// A tab whose program has ended is said to be so, whatever it left on the screen.
#[test]
fn a_program_that_ended_asks_nothing() {
    let question = claude_asking(CLAUDE_ASKS[0]);
    let of = ("claude", question.as_str(), "the end");
    over_a_program("exit 0", (40, 100), of, |app| {
        pick(app, &[NAME]);
        crate::patience::until(
            "the tab's program to end",
            std::time::Duration::from_millis(10),
            || {
                let tabs = app.runtime.project_mut().pane_tabs.as_mut().unwrap();
                tabs.active_mut().drain_output();
                tabs.active_mut().try_harvest_exit_status();
                tabs.active().exit_status().is_some()
            },
        );
        ctrl_a_s(app);
        assert!(said(app).contains("has ended"), "{}", said(app));
    });
}
