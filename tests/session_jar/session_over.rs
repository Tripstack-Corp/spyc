//! What `spyc attach` says once the session it showed is over.

use super::*;

/// #2008: a session whose jar is killed under an attached terminal ends with
/// no word of its own; `spyc attach` says that it did.
#[test]
fn an_attached_terminal_says_its_session_ended_when_its_jar_is_killed() {
    let dirs = Dirs::new();
    let jar = session(&dirs, NAME);
    let mut term = Attached::start(&dirs, &["attach", NAME]);
    term.wait_drawn(NAME);
    send_signal(jar_pid(&jar.socket), rustix::process::Signal::KILL);
    let _ = term.exit();
    term.read_to_the_end();
    assert!(
        term.text().contains(&format!("session {NAME} ended")),
        "nothing says the session ended: {:?}",
        term.text()
    );
}

/// #2008: so does one that waits for the attached terminal to let go, here
/// one that is stopped, rather than that it didn't.
#[test]
fn a_takeover_says_the_session_ended_when_its_jar_is_killed_meanwhile() {
    let dirs = Dirs::new();
    let jar = session(&dirs, NAME);
    let desk = Attached::start(&dirs, &["attach", NAME]);
    desk.wait_drawn(NAME);
    let client: u32 = jar.described("owner_pid").unwrap().parse().unwrap();
    send_signal(client, rustix::process::Signal::STOP);
    let mut second = Attached::start(&dirs, &["attach", "-d", NAME]);
    second.wait_for("the takeover said", "taking it over");
    send_signal(jar_pid(&jar.socket), rustix::process::Signal::KILL);
    let _ = second.exit();
    second.read_to_the_end();
    send_signal(client, rustix::process::Signal::CONT);
    assert!(
        second.text().contains(&format!("{NAME} ended while")),
        "the takeover didn't say the session ended: {:?}",
        second.text()
    );
}

/// A spyc that quits has said on the terminal what became of its session, so
/// `spyc attach` adds no word that it ended. The same goes for one whose
/// session moved into another spyc (jar_adopt's `detach_project_moves_a_project_…`).
#[test]
fn an_attached_terminal_says_no_more_of_a_session_that_was_quit() {
    let dirs = Dirs::new();
    let _jar = session(&dirs, NAME);
    let mut term = Attached::start(&dirs, &["attach", NAME]);
    term.wait_drawn(NAME);
    term.quit_spyc();
    let text = term.text();
    assert!(
        text.contains("[the program exited]"),
        "premise: the client says why it ended: {text:?}"
    );
    assert!(
        !text.contains(&format!("session {NAME} ended")),
        "the session is said to have ended after its own last word: {text:?}"
    );
}
