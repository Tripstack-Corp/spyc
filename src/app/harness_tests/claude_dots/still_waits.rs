//! What a question outlives, and `^[`, the other way to type `Esc` (#2784).

use super::super::jar_start::eventually;
use super::*;

/// The tab is made a task, `meanwhile` its agent goes on, and it is a tab
/// again.
fn as_a_task(desk: &mut Desk, meanwhile: impl FnOnce(&mut Desk)) -> AgentActivity {
    desk.app.demote_pane_to_task();
    assert_eq!(desk.app.runtime.background_tasks.running_count(), 1);
    meanwhile(desk);
    desk.app.promote_task_to_pane(None);
    desk.follow();
    desk.dot(0)
}

/// The recorded hook `n` runs while the tab is a task.
fn hook_in_a_task(desk: &mut Desk, n: usize) {
    let line = desk.tapes[0].hooks[n].clone();
    let response = desk.report(0, &line);
    let McpResponse::Ok { message } = response else {
        panic!("{response:?}");
    };
    assert!(message.contains("task #1"), "{message}");
}

#[test]
fn a_question_waits_through_a_tabs_time_as_a_task() {
    on("approval", |desk| {
        asked(desk);
        assert_eq!(as_a_task(desk, |_| {}), Blocked);
        assert_eq!(desk.press(digit('1')), Blocked, "the key alone");
        assert_eq!(desk.file_to(0, STARTED), Working, "its own call");
    });
}

#[test]
fn a_question_asked_in_a_task_is_red_once_that_is_a_tab() {
    on("approval", |desk| {
        assert_eq!(desk.hook(0, 0), Working);
        assert_eq!(as_a_task(desk, |desk| hook_in_a_task(desk, 1)), Blocked);
        assert_ne!(desk.press(KeyCode::Enter), Blocked);
    });
}

/// The turn's end, told while it was a task, ends the question of before.
#[test]
fn a_question_that_ended_in_a_task_is_not_red_after() {
    on("approval", |desk| {
        asked(desk);
        assert_eq!(as_a_task(desk, |desk| hook_in_a_task(desk, 2)), Done);
    });
}

/// An agent typed into a shell, and one its tab's `agent` names, are known by
/// what the tab knew of them.
#[test]
fn a_question_waits_in_a_task_whose_command_names_no_agent() {
    let agent = crate::pane::RunningAgent {
        kind: crate::state::sessions::AgentKind::Claude,
        pid: std::process::id(),
        started_epoch_secs: 1,
        backgrounded: false,
        on_shared_daemon: false,
    };
    for (command, running) in [("zsh", Some(agent)), ("wrapper", None)] {
        on("approval", |desk| {
            let tabs = desk.app.runtime.project_mut().pane_tabs.as_mut().unwrap();
            let info = tabs.active_info_mut();
            info.command = command.into();
            info.running = running;
            info.agent_hint = running.is_none().then_some(agent.kind);
            asked(desk);
            assert_eq!(as_a_task(desk, |_| {}), Blocked, "{command}");
            // The agent may have ended meanwhile.
            let looked_at = desk.info(0).fg_check_due.is_some();
            assert_eq!(looked_at, running.is_some(), "{command}");
        });
    }
}

/// Under `:fg` the keys go to the task's program, and answer as in a tab.
#[test]
fn a_question_answered_in_a_task_in_front_is_not_red_after() {
    let answered = |key: &'static [u8]| {
        let mut dots = Vec::new();
        on("approval", |desk| {
            asked(desk);
            dots.push(as_a_task(desk, |desk| {
                desk.app.foreground_task(None);
                desk.app.send_to_capture(key);
                desk.app.background_capture();
            }));
        });
        dots
    };
    assert!(answered(b"\r").iter().all(|dot| *dot != Blocked), "Enter");
    assert!(answered(b"\x1b").iter().all(|dot| *dot == Idle), "Esc");
    assert!(
        answered(b"\x1b[B").iter().all(|dot| *dot == Blocked),
        "Down"
    );
}

/// A session file that goes missing answers nothing, and says so of a call
/// once it is there again.
#[test]
fn a_question_waits_on_while_its_file_is_gone() {
    on("approval", |desk| {
        asked(desk);
        let path = desk.tapes[0].path.clone();
        let aside = path.with_extension("aside");
        std::fs::rename(&path, &aside).unwrap();
        desk.follow();
        assert_eq!(desk.dot(0), Blocked);
        assert_eq!(desk.press(digit('1')), Blocked, "the key alone");
        std::fs::rename(&aside, &path).unwrap();
        assert_eq!(desk.file_to(0, STARTED), Working);
    });
}

fn ctrl_bracket(desk: &mut Desk) -> AgentActivity {
    desk.press_with(KeyModifiers::CONTROL, KeyCode::Char('['))
}

/// A terminal with the kitty protocol tells `^[` from `Esc`. The program gets
/// the same byte for both, so both interrupt and dismiss.
#[test]
fn ctrl_bracket_is_an_esc() {
    on("approval", |desk| {
        assert_eq!(desk.hook(0, 0), Working);
        assert_eq!(ctrl_bracket(desk), Idle, "an interrupt");
    });
    on("approval", |desk| {
        asked(desk);
        assert_eq!(ctrl_bracket(desk), Idle, "a dismissal");
    });
}

/// A program that asked for the kitty protocol gets `^[` as a key of its own,
/// and what it does with that isn't known.
#[test]
fn ctrl_bracket_by_the_kitty_protocol_is_no_esc() {
    on("approval", |desk| {
        asked(desk);
        let pushes = PaneInput::Bytes(b"\x1b[>1u\n".to_vec());
        desk.app
            .execute_pane_input(PaneTarget::Active, pushes, None, None);
        eventually("the program has pushed its flags", || {
            let tabs = desk.app.runtime.project().pane_tabs.as_ref().unwrap();
            tabs.active().kitty_keyboard_flags() != 0
        });
        assert_eq!(ctrl_bracket(desk), Blocked);
        assert_ne!(desk.press(KeyCode::Esc), Blocked, "premise: `Esc` is one");
    });
}
