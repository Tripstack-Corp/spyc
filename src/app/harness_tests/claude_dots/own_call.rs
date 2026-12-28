//! Each question is tied to its own call by what the call is to do, and no
//! other call takes it off the dot.

use super::*;

/// The first line of the tab's file with `mark`, as another call's that does
/// the same.
fn same_as_another(desk: &Desk, mark: &str, id: &str) -> String {
    let line = desk.tapes[0].lines.iter().find(|l| l.contains(mark));
    line.unwrap().replace("toolu_000017", id)
}

const CALL: &str = "\"tool_use\"";

/// Two calls that do the same, side by side, and one question: spyc can't tell
/// which it is about, so both must have started.
#[test]
fn a_call_that_does_the_same_does_not_answer_a_question() {
    on("approval", |desk| {
        let [call, started, result] =
            [CALL, STARTED, RESULT].map(|mark| same_as_another(desk, mark, "toolu_000018"));
        asked(desk);
        desk.file_to(0, CALL);
        desk.press(digit('1'));
        assert_eq!(desk.write(0, &[call, started]), Blocked);
        assert_eq!(desk.write(0, &[result]), Blocked);
        assert_eq!(desk.file_to(0, STARTED), Working);
    });
}

/// The agent runs again what it ran before the question: the older call's end
/// is read after it.
#[test]
fn an_older_call_that_did_the_same_does_not_answer_a_question() {
    on("approval", |desk| {
        let [call, started, result] =
            [CALL, STARTED, RESULT].map(|mark| same_as_another(desk, mark, "toolu_000018"));
        desk.hook(0, 0);
        desk.write(0, &[call, started]);
        assert_eq!(desk.hook(0, 1), Blocked);
        desk.press(digit('1'));
        assert_eq!(desk.write(0, &[result]), Blocked);
        assert_eq!(desk.file_to(0, CALL), Blocked);
        assert_eq!(desk.file_to(0, STARTED), Working);
    });
}

/// The same with the first call's question settled by Enter, and none of its
/// lines read before the second asks.
#[test]
fn a_call_settled_by_enter_does_not_answer_the_next_that_does_the_same() {
    on("approval", |desk| {
        let again = [CALL, STARTED].map(|mark| same_as_another(desk, mark, "toolu_000018"));
        desk.hook(0, 0);
        assert_eq!(desk.hook(0, 1), Blocked);
        assert_ne!(desk.press(KeyCode::Enter), Blocked);
        assert_eq!(desk.hook(0, 1), Blocked);
        desk.press(digit('1'));
        assert_eq!(desk.file_to(0, STARTED), Blocked, "the first call");
        assert_eq!(desk.file_to(0, RESULT), Blocked, "the first call");
        let [call, started] = again;
        assert_eq!(desk.write(0, &[call]), Blocked);
        assert_eq!(desk.write(0, &[started]), Working);
    });
}

/// The question of a call that was in the file before it was asked is off at
/// that call's own refusal, whatever else is asked.
#[test]
fn a_refusal_takes_off_its_own_question_alone() {
    on("approval", |desk| {
        asked(desk);
        desk.press(digit('1'));
        desk.file_to(0, RESULT);
        asked_again(desk);
        let other = desk.tapes[0].hooks[1].clone();
        assert_eq!(desk.hook_line(0, &other), Blocked);
        assert_eq!(desk.press(digit('3')), Blocked);
        assert_eq!(desk.file_to(0, REFUSED), Blocked);
        assert_eq!(desk.rest_of_file(0), Blocked, "it is no call of this file");
        assert_ne!(desk.press(KeyCode::Enter), Blocked);
    });
}

/// An older reporter, or one that can't read the call, sends no hash: a number
/// and the file take nothing off, and the next hook or Enter does.
#[test]
fn with_no_hash_from_the_hook_only_a_hook_or_a_key_ends_a_question() {
    on("approval", |desk| {
        let ask = desk.tapes[0].hooks[1].replace("\"tool_input\"", "\"toolInput\"");
        assert_ne!(ask, desk.tapes[0].hooks[1]);
        let mut play = |end: &dyn Fn(&mut Desk) -> AgentActivity| {
            desk.hook(0, 0);
            assert_eq!(desk.hook_line(0, &ask), Blocked);
            assert_eq!(desk.press(digit('1')), Blocked);
            end(desk)
        };
        assert_ne!(play(&|desk| desk.press(KeyCode::Enter)), Blocked);
        let done = play(&|desk| {
            assert_eq!(desk.file_to(0, STARTED), Blocked);
            assert_eq!(desk.file_to(0, RESULT), Blocked);
            desk.hook(0, 2)
        });
        assert_eq!(done, Done);
    });
}

/// Claude Code runs both hooks for a form: it is one question.
#[test]
fn a_form_that_runs_two_hooks_is_one_question() {
    on("approval", |desk| {
        for line in &mut desk.tapes[0].lines {
            *line = line.replace("\"name\":\"Bash\"", "\"name\":\"AskUserQuestion\"");
        }
        let ask = desk.tapes[0].hooks[1].replace("\"Bash\"", "\"AskUserQuestion\"");
        desk.hook(0, 0);
        desk.hook_line(0, &ask.replace("PermissionRequest", "PreToolUse"));
        assert_eq!(desk.hook_line(0, &ask), Blocked);
        assert_eq!(desk.file_to(0, STARTED), Blocked);
        assert_eq!(desk.file_to(0, RESULT), Working);
    });
}

/// A question that Enter settled is no open one, though its call, a subagent's,
/// is never in the file.
#[test]
fn a_question_settled_by_enter_keeps_no_later_one_red() {
    on("approval", |desk| {
        desk.hook(0, 0);
        let ask = desk.tapes[0].hooks[1].replace("touch pear.txt", "make");
        assert_ne!(ask, desk.tapes[0].hooks[1]);
        assert_eq!(desk.hook_line(0, &ask), Blocked);
        assert_ne!(desk.press(KeyCode::Enter), Blocked);
        assert_eq!(desk.hook(0, 1), Blocked);
        assert_eq!(desk.file_to(0, STARTED), Working);
    });
}

/// The hash is kept while its question is open and nowhere else.
#[test]
fn the_hook_history_holds_no_hash() {
    on("approval", |desk| {
        desk.hook(0, 0);
        assert_eq!(desk.hook(0, 1), Blocked);
        let mut events = desk.info(0).recent_hook_events.iter();
        assert!(events.all(|(event, ..)| event.call.is_none()));
    });
}

/// The file is replaced by one with an older call that did the same.
#[test]
fn an_older_call_in_a_replaced_file_does_not_answer_a_question() {
    on("approval", |desk| {
        let line = |mark: &str| {
            let mut lines = desk.tapes[0].lines.iter().filter(|l| l.contains(mark));
            lines.next_back().unwrap().clone()
        };
        let old = [CALL, REFUSED].map(|mark| line(mark).replace("toolu_000033", "toolu_000080"));
        asked(desk);
        desk.file_to(0, RESULT);
        asked_again(desk);
        std::fs::write(&desk.tapes[0].path, "").unwrap();
        assert_eq!(desk.write(0, &old), Blocked);
        assert_eq!(desk.file_to(0, CALL), Blocked);
        assert_eq!(desk.file_to(0, REFUSED), Working);
    });
}

/// An interruption of another turn, whose line comes after this one's: the call
/// asked about goes on waiting.
#[test]
fn another_turns_interruption_takes_no_question() {
    on("approval", |desk| {
        let line = desk.tapes[0].lines.iter().find(|l| l.contains(INTERRUPTED));
        let [this, other] = ["29", "77"].map(|n| format!("-0000000000{n}\""));
        let other = line.unwrap().replace(&this, &other);
        assert_ne!(Some(&other), line);
        asked(desk);
        desk.file_to(0, RESULT);
        asked_again(desk);
        assert_eq!(desk.file_to(0, CALL), Blocked);
        assert_eq!(desk.write(0, &[other]), Blocked);
        assert_eq!(desk.file_to(0, INTERRUPTED), Idle);
    });
}
