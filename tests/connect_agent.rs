#![cfg(unix)]
//! #2726: connecting an agent, in the real spyc on a PTY, with a script
//! standing in for agy. The user may be writing to the agent all the while:
//! only the answer to the question is spyc's, and nothing restarts the agent
//! but `^a R`.
// Helpers outside `#[test]` fns, where `.config/clippy.toml`'s test allowance stops.
#![allow(clippy::unwrap_used)]

#[path = "../src/fork_lock.rs"]
mod fork_lock;
#[path = "common/own_spyc.rs"]
mod own_spyc;
#[path = "../src/patience.rs"]
mod patience;
#[path = "../src/running.rs"]
mod running;
#[path = "common/screen.rs"]
mod screen;
#[path = "../src/test_jars.rs"]
mod test_jars;
use own_spyc::Spyc;

/// `y` sent as a repeat and as let go, by a terminal asked to report them.
const Y_REPEATS: &str = "\x1b[121;1:2u";
const Y_LET_GO: &str = "\x1b[121;1:3u";

/// spyc, and in it agy's stand-in in a tab, the question up over it.
fn asking() -> Spyc {
    let spyc = Spyc::started();
    spyc.types("\x01c");
    spyc.until_shown("pane command: agy");
    spyc.types("\r");
    spyc.until_shown("stand-in agy");
    spyc.until_shown("live status on its tab");
    spyc
}

fn starts(spyc: &Spyc) -> usize {
    spyc.file("starts").lines().count()
}

fn connected(spyc: &Spyc) -> bool {
    spyc.file(".gemini/config/hooks.json")
        .contains("--report-status")
}

/// The answer held down reaches nothing. Then a line says what restarts the
/// agent, a message full of `y`s and `n`s goes whole to the agent under it, and
/// `^a R` does restart it.
#[test]
fn a_message_typed_once_an_agent_is_connected_restarts_nothing() {
    let spyc = asking();
    spyc.types("y");
    spyc.types(&Y_REPEATS.repeat(5));
    spyc.until_shown("once restarted: `^a R` in its tab");
    spyc.types(&Y_REPEATS.repeat(5));
    spyc.types(Y_LET_GO);
    let message = "why do my tests say no? yes, try any way you can";
    for c in message.chars() {
        spyc.types(&c.to_string());
    }
    spyc.until("the whole message at the agent", |s| {
        s.file("got").ends_with("you can")
    });
    assert_eq!(spyc.file("got"), message);
    assert!(connected(&spyc));
    assert_eq!(starts(&spyc), 1, "restarted by a letter");
    spyc.types("\x01R");
    spyc.until_shown("[y/N]");
    spyc.types("y");
    spyc.until("the agent to start again", |s| starts(s) == 2);
}

/// A paste at the question goes whole to the agent, though it begins with a
/// `y`, and connects nothing.
#[test]
fn a_paste_at_the_question_reaches_the_agent() {
    let spyc = asking();
    spyc.types("\x1b[200~yes, my paste\x1b[201~");
    spyc.until("the paste at the agent", |s| {
        s.file("got").ends_with("paste")
    });
    assert_eq!(spyc.file("got"), "yes, my paste");
    spyc.until_shown("agy not set up");
    assert!(!connected(&spyc));
    assert_eq!(starts(&spyc), 1);
}

/// A message typed at once, with the keys that open the tab, goes whole to the agent
/// though it begins with a `y` or an `n` (#2766). The question stays to be answered.
#[test]
fn a_message_typed_ahead_of_the_question_answers_nothing() {
    for message in ["yes go", "no, go"] {
        let spyc = Spyc::started();
        spyc.types("\x01c");
        spyc.until_shown("pane command: agy");
        spyc.types(&format!("\r{message}"));
        spyc.until("the message at the agent", |s| {
            s.file("got").ends_with("go")
        });
        assert_eq!(spyc.file("got"), message);
        spyc.until_shown("live status on its tab");
        spyc.types("y");
        spyc.until("the answer to connect it", connected);
        assert_eq!(spyc.file("got"), message, "the answer went to the agent");
    }
}
