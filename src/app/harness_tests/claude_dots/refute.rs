//! A second checker's tries at a question tied to its call by a hash.

use super::*;

const CALL: &str = "\"tool_use\"";
const INPUT: &str = r#"{"command":"touch pear.txt","description":"Make the pear file"}"#;

/// The dot once the call asked about has started and ended, its hook having
/// said `asked` and its line `made` for the input.
fn dot_for(asked_input: &str, made: &str) -> AgentActivity {
    let mut dots = Vec::new();
    on("approval", |desk| {
        let ask = desk.tapes[0].hooks[1].replace(INPUT, asked_input);
        assert!(ask.contains(asked_input));
        for line in &mut desk.tapes[0].lines {
            *line = line.replace(INPUT, made);
        }
        assert!(desk.tapes[0].lines.iter().any(|l| l.contains(made)));
        desk.hook(0, 0);
        assert_eq!(desk.hook_line(0, &ask), Blocked);
        desk.file_to(0, STARTED);
        dots.push(desk.file_to(0, RESULT));
        assert_eq!(desk.hook(0, 2), Done, "the next hook ends it");
    });
    dots.dedup();
    assert_eq!(dots.len(), 1);
    dots[0]
}

#[test]
fn h1_the_same_input_written_two_ways_is_one_call() {
    let long = format!(r#"{{"command":"{}"}}"#, "é\\n\\\"".repeat(20_000));
    for (asked, made) in [
        (
            r#"{"a":{"b":[1,{"c":null,"d":true}],"e":{}}}"#,
            r#"{"a":{"e":{},"b":[1,{"d":true,"c":null}]}}"#,
        ),
        (
            r#"{"c":"pear 🍐 é \u2028 \u0000 \/"}"#,
            "{\"c\":\"pear \\ud83c\\udf50 \\u00e9 \u{2028} \\u0000 /\"}",
        ),
        (
            r#"{"timeout":120000,"x":0.1,"y":-5}"#,
            r#"{ "y":-5, "x":0.10, "timeout":120000 }"#,
        ),
        (r#"{"n":1e3}"#, r#"{"n":1000.0}"#),
        (r"{}", r"{ }"),
        (&long, &long),
    ] {
        let cut = asked.chars().take(60).collect::<String>();
        assert_eq!(dot_for(asked, made), Working, "{cut}");
    }
}

#[test]
fn h2_an_input_that_was_changed_stays_red() {
    for (asked, made) in [
        (r#"{"n":1}"#, r#"{"n":1.0}"#),
        (r#"{"n":1000}"#, r#"{"n":1e3}"#),
        (r#"{"n":0}"#, r#"{"n":-0.0}"#),
        (r#"{"n":9007199254740992}"#, r#"{"n":9007199254740993}"#),
        (r#"{"c":"é"}"#, r#"{"c":"e\u0301"}"#),
        (r#"{"c":"ls"}"#, r#"{"c":"ls "}"#),
        (r#"{"c":"ls"}"#, r#"{"c":"ls","timeout":null}"#),
        (r#"{"l":[1,2]}"#, r#"{"l":[2,1]}"#),
        (r#"{"a":{"b":1}}"#, r#"{"a":1,"b":1}"#),
        (r#"{"c":"x"}"#, r#"{"c":"\ud800"}"#),
    ] {
        assert_eq!(dot_for(asked, made), Blocked, "{asked} {made}");
    }
}

/// The docs say an input over 1 MB has no hash. A line over 256 KB isn't read
/// at all, so from there on a question stays red.
#[test]
fn h3_an_input_of_300_kb_stays_red() {
    let long = format!(r#"{{"command":"{}"}}"#, "x".repeat(300 * 1024));
    assert_eq!(dot_for(&long, &long), Blocked);
}

/// Look away as the answer is given, and back once its lines are written.
#[test]
fn v1_a_question_answered_while_looked_away_from() {
    let two = |play: &mut dyn FnMut(&mut Desk)| {
        each("approval", |one| {
            each("plain", |other| {
                on_these(&[one, other], &mut |desk: &mut Desk| play(desk));
            });
        });
    };
    two(&mut |desk| {
        asked(desk);
        desk.press(digit('1'));
        desk.look_at(1);
        assert_eq!(desk.file_to(0, STARTED), Blocked, "its file isn't read");
        desk.look_at(0);
        assert_eq!(desk.dot(0), Working);
    });
    two(&mut |desk| {
        desk.look_at(1);
        desk.hook(0, 0);
        assert_eq!(desk.hook(0, 1), Blocked);
        desk.file_to(0, "\"tools-used\"");
        desk.look_at(0);
        assert_eq!(desk.dot(0), Blocked);
        desk.press(digit('1'));
        assert_eq!(desk.file_to(0, STARTED), Working);
    });
    // Answered before the file is first read: red until the next hook.
    two(&mut |desk| {
        desk.look_at(1);
        desk.hook(0, 0);
        assert_eq!(desk.hook(0, 1), Blocked);
        desk.file_to(0, STARTED);
        desk.look_at(0);
        assert_eq!(desk.dot(0), Blocked);
        assert_eq!(desk.file_to(0, RESULT), Blocked);
        assert_eq!(desk.hook(0, 2), Done);
    });
}

/// A file of 17 MB, read from its middle, with a call that did the same and
/// one whose own line was before the part that is read.
#[test]
fn v2_a_file_first_read_from_the_middle() {
    on("approval", |desk| {
        let find = |mark: &str| {
            let line = desk.tapes[0].lines.iter().find(|l| l.contains(mark));
            line.unwrap().clone()
        };
        let [made, started, result] = [CALL, STARTED, RESULT].map(find);
        let as_call = |line: &str, id: &str| line.replace("toolu_000017", id);
        let filler = format!("{{\"type\":\"x\",\"x\":\"{}\"}}", "y".repeat(200_000));
        desk.app.cmd_agent_hud("off");
        let mut lines = vec![as_call(&made, "toolu_000070")];
        lines.extend(std::iter::repeat_n(filler, 90));
        lines.push(as_call(&made, "toolu_000071"));
        lines.push(as_call(&started, "toolu_000071"));
        desk.write(0, &lines);
        desk.hook(0, 0);
        assert_eq!(desk.hook(0, 1), Blocked);
        desk.app.cmd_agent_hud("full");
        desk.follow();
        assert_eq!(desk.dot(0), Blocked);
        let late = [
            as_call(&started, "toolu_000070"),
            as_call(&result, "toolu_000070"),
            as_call(&result, "toolu_000071"),
        ];
        for line in late {
            assert_eq!(desk.write(0, &[line]), Blocked);
        }
        assert_eq!(desk.file_to(0, CALL), Blocked);
        assert_eq!(desk.file_to(0, STARTED), Working);
    });
}

fn subagent_asks(desk: &mut Desk, input: &str) -> AgentActivity {
    let ask = desk.tapes[0].hooks[1].replace(INPUT, input);
    desk.hook_line(0, &ask)
}

/// The fault the author names, as it is where a hook doesn't say which agent
/// asks (`subagents_ask` has those that do): the main agent's own call, that
/// needed no approval, takes off a subagent's question about the same.
#[test]
fn s1_the_main_agents_very_call_hides_a_subagents_question() {
    for (input, today) in [
        (INPUT, Working),
        (
            r#"{"command":"touch pear.txt","description":"Create it"}"#,
            Blocked,
        ),
    ] {
        on("approval", |desk| {
            desk.hook(0, 0);
            assert_eq!(subagent_asks(desk, input), Blocked);
            desk.file_to(0, CALL);
            assert_eq!(desk.file_to(0, STARTED), today, "{input}");
        });
    }
}

/// The main agent's call asks too, as it does under the same rules: the
/// subagent's question stays, whichever asks first and whoever is answered.
#[test]
fn s2_the_main_agents_very_call_that_asks_too_hides_nothing() {
    for sub_first in [true, false] {
        on("approval", |desk| {
            desk.hook(0, 0);
            if sub_first {
                subagent_asks(desk, INPUT);
            }
            desk.file_to(0, CALL);
            assert_eq!(desk.hook(0, 1), Blocked);
            if !sub_first {
                subagent_asks(desk, INPUT);
            }
            desk.press(digit('1'));
            assert_eq!(desk.file_to(0, STARTED), Blocked);
            assert_eq!(desk.file_to(0, RESULT), Blocked);
        });
    }
}
