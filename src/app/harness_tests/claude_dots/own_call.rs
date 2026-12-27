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

/// One question and two calls that do the same, one of which needed no
/// approval: spyc can't tell which was asked about, so both must have started.
#[test]
fn a_call_that_does_the_same_does_not_answer_a_question() {
    on("approval", |desk| {
        let [call, started, result] =
            [CALL, STARTED, RESULT].map(|mark| same_as_another(desk, mark, "toolu_000018"));
        asked(desk);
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
