//! #2866: one `^d` leaves the terminal attached and says what a second does.

use super::read_back::{a_frame_shows, wait_shown};
use super::*;

const AGAIN: &str = "^d again to detach: ";

/// The message goes by itself, and a `^d` after that asks again.
fn asks_then_lapses(term: &mut Attached) {
    wait_shown(term, "the first ^d to ask", AGAIN);
    // The message has gone once the row it was on says something else.
    eventually("the message to go", || {
        !screen::shown(&term.text(), (30, 100)).contains(AGAIN)
    });
    let from = term.text().len();
    term.type_keys(b"\x04");
    eventually("the next ^d to ask again", || {
        a_frame_shows(&term.text(), from, AGAIN)
    });
    assert!(
        term.child.try_wait().unwrap().is_none(),
        "it detached: {:?}",
        term.text()
    );
}

#[test]
fn a_session_in_its_own_jar_detaches_on_the_second_ctrl_d() {
    let dirs = Dirs::new();
    let jar = session(&dirs, NAME);
    let mut term = Attached::start(&dirs, &["attach", NAME]);
    term.wait_drawn(NAME);
    term.type_keys(b"\x04");
    asks_then_lapses(&mut term);
    term.type_keys(b"\x04\x04");
    assert!(term.exit().success(), "{:?}", term.text());
    assert!(term.text().ends_with("[detached]\r\n"), "{:?}", term.text());
    assert!(spyc_runs(&jar), "the session ended");
    // What was armed there is nothing to the next terminal.
    let mut next = Attached::start(&dirs, &["attach", NAME]);
    next.wait_drawn(NAME);
    let from = next.text().len();
    next.type_keys(b"\x04");
    eventually("the next terminal's ^d to ask", || {
        a_frame_shows(&next.text(), from, AGAIN)
    });
    next.quit_spyc();
}

#[test]
fn a_plain_spyc_hands_over_on_the_second_ctrl_d() {
    let dirs = Dirs::new();
    let _sessions = EndSessions(&dirs);
    let mut plain = Attached::start(&dirs, &[]);
    plain.wait_drawn(&dirs.mark());
    plain.type_keys(b"\x04");
    asks_then_lapses(&mut plain);
    let began = dirs.runtime.join("spyc/sessions").exists() && !session_sockets(&dirs).is_empty();
    assert!(!began, "one ^d started a jar");
    plain.type_keys(b"\x04\x04");
    assert!(plain.exit().success(), "{:?}", plain.text());
    assert_eq!(session_sockets(&dirs).len(), 1);
}
