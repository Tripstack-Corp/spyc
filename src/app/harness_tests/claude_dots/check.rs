//! A checker's attempts to hide a waiting agent. Each says what must hold.

use super::*;

const SUB_ASKS: &str = r#"{"session_id":"00000000-0000-4000-8000-000000000001","prompt_id":"PROMPT","hook_event_name":"PermissionRequest","tool_name":"TOOL","tool_input":{"command":"make"}}"#;

fn ask_line(prompt: &str, tool: &str) -> String {
    let event = if tool == "AskUserQuestion" {
        "PreToolUse"
    } else {
        "PermissionRequest"
    };
    SUB_ASKS
        .replace("PROMPT", prompt)
        .replace("PermissionRequest", event)
        .replace("TOOL", tool)
}

const FIRST: &str = "00000000-0000-4000-8000-000000000004";
const SECOND: &str = "00000000-0000-4000-8000-000000000029";

/// The first line of the tab's file with `mark`, for call `id` of `tool`.
fn like(desk: &Desk, mark: &str, tool: &str, id: &str) -> String {
    let line = desk.tapes[0].lines.iter().find(|l| l.contains(mark));
    line.unwrap()
        .replace("\"name\":\"Bash\"", &format!("\"name\":\"{tool}\""))
        .replace("toolu_000017", id)
}

/// `line` with the input of [`SUB_ASKS`], so that it is the call asked about.
fn asked_for(line: &str) -> String {
    let input = r#"{"command":"touch pear.txt","description":"Make the pear file"}"#;
    line.replace(input, r#"{"command":"make"}"#)
}

/// What a play gives with the strip on, and with it off, today's rules.
fn both(situation: &str, play: impl Fn(&mut Desk) -> AgentActivity) -> [AgentActivity; 2] {
    let mut dots = Vec::new();
    for strip in ["full", "off"] {
        on(situation, |desk| {
            desk.app.cmd_agent_hud(strip);
            dots.push(play(desk));
        });
    }
    [dots[0], dots[1]]
}

/// The main agent's call is refused by its number while a background
/// subagent's question waits behind it.
#[test]
fn c1_a_refusal_leaves_a_subagents_question_red() {
    let dots = both("approval", |desk| {
        asked(desk);
        desk.press(KeyCode::Enter);
        desk.file_to(0, RESULT);
        asked_again(desk);
        assert_eq!(desk.hook_line(0, &ask_line(SECOND, "Bash")), Blocked);
        desk.press(digit('3'));
        desk.file_to(0, REFUSED);
        desk.file_to(0, INTERRUPTED)
    });
    assert_eq!(dots, [Blocked, Blocked], "strip on, strip off");
}

/// Three questions in one form, each answered by its number, while a
/// subagent's waits behind it. The main agent then runs an allowed command.
#[test]
fn c2_a_form_of_three_answers_no_other_question() {
    let dots = both("approval", |desk| {
        desk.hook(0, 0);
        let call = asked_for(&like(
            desk,
            "\"tool_use\"",
            "AskUserQuestion",
            "toolu_000090",
        ));
        let result = like(desk, RESULT, "AskUserQuestion", "toolu_000090");
        let bash = like(desk, STARTED, "Bash", "toolu_000091");
        desk.hook_line(0, &ask_line(FIRST, "AskUserQuestion"));
        desk.write(0, &[call]);
        assert_eq!(desk.hook_line(0, &ask_line(FIRST, "Bash")), Blocked);
        for _ in 0..3 {
            desk.press(digit('1'));
        }
        assert_eq!(desk.write(0, &[result]), Blocked, "the form's result");
        desk.write(0, &[bash])
    });
    assert_eq!(dots, [Blocked, Blocked], "strip on, strip off");
}

/// A subagent's question is answered by its number, which no line of the main
/// file says, so the tab stays red. The user types a prompt with digits in it;
/// the subagent asks again while the main agent runs allowed commands.
#[test]
fn c3_digits_of_a_prompt_answer_no_later_question() {
    let dots = both("approval", |desk| {
        desk.hook(0, 0);
        let one = like(desk, STARTED, "Bash", "toolu_000091");
        let two = like(desk, STARTED, "Bash", "toolu_000092");
        desk.hook_line(0, &ask_line(FIRST, "Bash"));
        assert_eq!(desk.press(digit('1')), Blocked, "its answer");
        for c in "in step 2 ".chars() {
            desk.press(KeyCode::Char(c));
        }
        assert_eq!(desk.hook_line(0, &ask_line(FIRST, "Bash")), Blocked);
        desk.write(0, &[one]);
        desk.write(0, &[two])
    });
    assert_eq!(dots, [Blocked, Blocked], "strip on, strip off");
}

/// The author's open one: a digit in a question's text, then an allowed call.
#[test]
fn c4_a_digit_in_a_text_then_an_allowed_call() {
    let dots = both("approval", |desk| {
        asked(desk);
        let other = like(desk, STARTED, "Bash", "toolu_000091");
        desk.press(KeyCode::Tab);
        desk.press(digit('2'));
        desk.write(0, &[other])
    });
    assert_eq!(dots, [Blocked, Blocked], "strip on, strip off");
}

/// `1` pressed twice at the first of two questions of one tool; the second
/// press came before the second question was drawn and did nothing.
#[test]
fn c5_a_number_pressed_twice_answers_once() {
    let dots = both("approval", |desk| {
        asked(desk);
        let other = like(desk, STARTED, "Bash", "toolu_000091");
        desk.hook_line(0, &ask_line(FIRST, "Bash"));
        desk.press(digit('1'));
        desk.press(digit('1'));
        assert_eq!(desk.file_to(0, STARTED), Blocked);
        desk.write(0, &[other])
    });
    assert_eq!(dots, [Blocked, Blocked], "strip on, strip off");
}

/// Two questions of two tools, each answered: red until the last.
#[test]
fn c6_two_tools_two_answers() {
    on("approval", |desk| {
        asked(desk);
        let [call, started] = ["\"tool_use\"", STARTED]
            .map(|mark| asked_for(&like(desk, mark, "Write", "toolu_000091")));
        desk.hook_line(0, &ask_line(FIRST, "Write"));
        desk.press(digit('1'));
        assert_eq!(desk.file_to(0, STARTED), Blocked);
        assert_eq!(desk.file_to(0, RESULT), Blocked);
        desk.press(digit('1'));
        assert_eq!(desk.write(0, &[call, started]), Working);
    });
}

/// A subagent's question whose hook doesn't name the subagent stays red until
/// the next hook, though answered by its number: nothing says whose file has
/// its call. One that is named is off with its own call (`subagents_ask`, #2747).
#[test]
fn c7_a_subagents_answer_leaves_the_red_until_the_next_hook() {
    let dots = both("approval", |desk| {
        desk.hook(0, 0);
        desk.hook_line(0, &ask_line(FIRST, "Bash"));
        assert_eq!(desk.press(digit('1')), Blocked);
        assert_eq!(desk.hook(0, 2), Done, "the next hook");
        desk.hook_line(0, &ask_line(FIRST, "Bash"));
        desk.press(digit('1'));
        desk.dot(0)
    });
    assert_eq!(dots, [Blocked, Blocked], "strip on, strip off");
}

/// `Esc` in a queued turn, its line 3 s late; another line comes first.
#[test]
fn c8_esc_with_a_late_file_stays_idle() {
    on("queued", |desk| {
        first_turn_done(desk);
        assert_eq!(desk.file_to(0, PROMPT), Working);
        assert_eq!(desk.press(KeyCode::Esc), Idle);
        assert_eq!(desk.file_to(0, "\"end_turn\""), Idle);
        assert_eq!(desk.rest_of_file(0), Idle);
    });
}

/// A conversation whose last turn was cut off is resumed, and a short turn
/// ends before any line of it is read. The cut-off turn, still open in the
/// file, is no queued one that began since (#2748).
#[test]
fn c9_a_short_turn_after_a_cut_off_one_is_done() {
    on("resume", |desk| {
        desk.tapes[0].lines.retain(|l| !l.contains(TURN_ENDED));
        desk.file_to(0, "\"end_turn\"");
        assert_eq!(desk.hook(0, 2), Working);
        let stopped = desk.hook(0, 3);
        let began = desk.file_to(0, PROMPT);
        let end = desk.rest_of_file(0);
        assert_eq!([stopped, began, end], [Done; 3]);
    });
}

/// The same, with the file first read once the short turn is over, and a
/// prompt queued in that turn: its own turn works, and is done.
#[test]
fn c9b_a_queued_turn_after_a_cut_off_one_still_works() {
    on("resume", |desk| {
        desk.app.cmd_agent_hud("off");
        let own = |l: &String| l.contains(PROMPT) && l.contains("-000000000025\"");
        let tape = &mut desk.tapes[0];
        let ended = tape.lines.iter().position(|l| l.contains(TURN_ENDED));
        tape.lines.remove(ended.unwrap());
        let short = tape.lines.iter().position(own).unwrap();
        let queued: Vec<String> = (tape.lines.iter().skip(short))
            .map(|l| l.replace("-000000000025\"", "-000000000098\""))
            .collect();
        desk.file_to(0, "\"end_turn\"");
        desk.hook(0, 2);
        assert_eq!(desk.hook(0, 3), Done);
        desk.app.cmd_agent_hud("full");
        desk.follow();
        assert_eq!(desk.dot(0), Done, "the cut-off turn");
        assert_eq!(desk.rest_of_file(0), Done, "the short turn");
        let ends = queued.iter().position(|l| l.contains(TURN_ENDED)).unwrap();
        assert_eq!(desk.write(0, &queued[..ends]), Working, "the queued one");
        assert_eq!(desk.write(0, &queued[ends..]), Done);
    });
}

/// A prompt whose line is too long to read, as a pasted screenshot makes it,
/// and a prompt queued while it works: the queued one's own turn works, as
/// with a prompt of a few words.
#[test]
fn c11_a_queued_turn_after_a_prompt_too_long_to_read_works() {
    on("queued", |desk| {
        let pad = "x".repeat(crate::agent::tail::MAX_LINE_BYTES);
        let lines = &mut desk.tapes[0].lines;
        let first = lines.iter().position(|l| l.contains(PROMPT)).unwrap();
        let long = lines[first].replace("Tell a long story.", &format!("Tell a long story. {pad}"));
        assert!(long.len() > crate::agent::tail::MAX_LINE_BYTES, "premise");
        lines[first] = long;
        first_turn_done(desk);
        assert_eq!(desk.file_to(0, PROMPT), Working, "the queued one");
        assert_eq!(desk.file_to(0, "\"end_turn\""), Working);
        assert_eq!(desk.hook(0, 3), Done);
        assert_eq!(desk.rest_of_file(0), Done);
    });
}

/// `/compact` by hand opens no turn, and a fork no second one.
#[test]
fn c10_a_compaction_and_a_fork_leave_done() {
    on("compaction", |desk| {
        for stop in [1, 3] {
            desk.hook(0, stop - 1);
            desk.file_to(0, PROMPT);
            assert_eq!(desk.hook(0, stop), Done);
            desk.file_to(0, TURN_ENDED);
        }
        while desk.tapes[0]
            .lines
            .front()
            .is_some_and(|l| !l.contains(PROMPT))
        {
            let line = desk.tapes[0].lines.pop_front().unwrap();
            assert_eq!(desk.write(0, &[line]), Done);
        }
        assert_eq!(desk.hook(0, 4), Working);
        assert_eq!(desk.file_to(0, PROMPT), Working);
        assert_eq!(desk.hook(0, 5), Done);
        assert_eq!(desk.rest_of_file(0), Done);
    });
    on("fork", |desk| {
        assert_eq!(desk.hook(0, 0), Working);
        assert_eq!(desk.file_to(0, TURN_ENDED), Working);
        assert_eq!(desk.file_to(0, TURN_ENDED), Working);
        assert_eq!(desk.file_to(0, PROMPT), Working);
        assert_eq!(desk.hook(0, 1), Done);
        assert_eq!(desk.rest_of_file(0), Done);
    });
}

/// The file is cut short or replaced after the number, with older calls in it.
#[test]
fn c11_a_replaced_file_answers_nothing_old() {
    for shrink in [true, false] {
        on("approval", |desk| {
            asked(desk);
            let old = [
                like(desk, STARTED, "Bash", "toolu_000080"),
                like(desk, RESULT, "Bash", "toolu_000080"),
            ];
            desk.press(digit('1'));
            let path = desk.tapes[0].path.clone();
            if shrink {
                std::fs::write(&path, "").unwrap();
            } else {
                std::fs::remove_file(&path).unwrap();
                std::fs::write(&path, "").unwrap();
            }
            assert_eq!(desk.write(0, &old), Blocked, "shrink {shrink}");
        });
    }
}

/// Another client writes a turn of its own in the same file.
#[test]
fn c12_another_clients_turn_ends_as_it_began() {
    on("plain", |desk| {
        desk.hook(0, 0);
        desk.file_to(0, PROMPT);
        let began = std::fs::read_to_string(&desk.tapes[0].path).unwrap();
        let began = began.lines().find(|l| l.contains(PROMPT)).unwrap();
        let began = began.replace(FIRST, "00000000-0000-4000-8000-000000000077");
        let ended = like(desk, TURN_ENDED, "Bash", "x");
        assert_eq!(desk.hook(0, 1), Done);
        desk.rest_of_file(0);
        assert_eq!(desk.write(0, &[began]), Working, "spyc can't tell");
        assert_eq!(desk.write(0, &[ended]), Done);
    });
}

/// `1` pressed before the hook that turns the tab red has landed.
#[test]
fn c13_a_number_before_the_hook() {
    on("approval", |desk| {
        desk.hook(0, 0);
        desk.press(digit('1'));
        assert_eq!(desk.hook(0, 1), Blocked);
        assert_eq!(desk.file_to(0, STARTED), Working);
    });
}

/// A plan: digits in what to change, then its result.
#[test]
fn c14_a_plan_waits_for_its_own_result() {
    on("approval", |desk| {
        desk.hook(0, 0);
        let bash = like(desk, STARTED, "Bash", "toolu_000091");
        let [call, started, result] = ["\"tool_use\"", STARTED, RESULT]
            .map(|mark| asked_for(&like(desk, mark, "ExitPlanMode", "toolu_000090")));
        let ask = ask_line(FIRST, "ExitPlanMode").replace("PermissionRequest", "PreToolUse");
        assert_eq!(desk.hook_line(0, &ask), Blocked);
        desk.press(digit('4'));
        desk.press(digit('2'));
        for line in [call, started, bash] {
            assert_eq!(desk.write(0, &[line]), Blocked);
        }
        assert_eq!(desk.write(0, &[result]), Working);
    });
}

mod model;
