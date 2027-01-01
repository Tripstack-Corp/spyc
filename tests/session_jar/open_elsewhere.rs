//! With no name `spyc attach` takes a session no terminal has, and says which
//! others are open in another one where whoever attached sees it: on spyc's
//! screen as they arrive, and on the terminal's own once they detach.

use super::never_detached::plain;
use super::*;

/// The one line for a session `name` open elsewhere.
pub fn line(name: &str) -> String {
    format!("{name} is open in another terminal: `spyc attach -d {name}` takes it")
}

/// Wait until `term` has printed `printed` before it attached, and shows
/// `drawn` on spyc's screen.
pub fn wait_said(term: &Attached, printed: &str, drawn: &str) {
    let printed = format!("spyc: {printed}\r\n");
    eventually("the line, before the attach and on spyc's screen", || {
        let text = term.text();
        (text.split_once(ALT_SCREEN))
            .is_some_and(|(before, after)| before.contains(&printed) && after.contains(drawn))
    });
}

/// It is said as the terminal attaches, and once: the same session attached to
/// again by its name says nothing.
#[test]
fn a_session_open_in_another_terminal_is_named_on_arrival() {
    let dirs = Dirs::new();
    let _taken = session(&dirs, NAME);
    let _free = session(&dirs, OTHER);
    let mut desk = Attached::start(&dirs, &["attach", NAME]);
    desk.wait_drawn(NAME);
    let mut here = Attached::start(&dirs, &["attach"]);
    here.wait_drawn(OTHER);
    wait_said(&here, &line(NAME), &line(NAME));
    here.type_keys(b"\x04\x04");
    assert!(here.exit().success(), "{:?}", here.text());
    let mut again = Attached::start(&dirs, &["attach", OTHER]);
    again.wait_drawn(OTHER);
    again.quit_spyc();
    let shown = again.text();
    assert!(!shown.contains("another terminal"), "{shown:?}");
    desk.quit_spyc();
}

/// A terminal its jar dropped for its silence attaches again by itself, as one
/// whose computer slept: what it was told on arrival is old by then.
#[test]
fn a_terminal_that_attaches_again_by_itself_isnt_told_again() {
    let dirs = Dirs::new();
    let _taken = session(&dirs, NAME);
    let deadline: &[&str] = &["--deadline-ms", "2000"];
    let free = Jar::start_with(&dirs, session_socket(&dirs, OTHER), deadline);
    keep_token(&dirs, OTHER);
    free.wait_for_spyc();
    let mut desk = Attached::start(&dirs, &["attach", NAME]);
    desk.wait_drawn(NAME);
    let mut here = Attached::start(&dirs, &["attach"]);
    here.wait_drawn(OTHER);
    wait_said(&here, &line(NAME), &line(NAME));
    // Another message takes its place on the status line.
    here.type_keys(b":name SAGE_TEST\r");
    here.wait_for("the other message", "session name: SAGE_TEST");
    let client = here.child.process_id().unwrap();
    send_signal(client, rustix::process::Signal::STOP);
    eventually("the jar to drop the stopped terminal", || {
        free.described("owner_left").as_deref() == Some("silent")
    });
    let before = here.text().len();
    send_signal(client, rustix::process::Signal::CONT);
    eventually("the screen drawn again", || {
        here.text()[before..].contains("SAGE_TEST")
    });
    here.quit_spyc();
    let after = here.text()[before..].to_owned();
    assert!(!after.contains("another terminal"), "{after:?}");
    desk.quit_spyc();
}

/// With none open elsewhere there is nothing to say, nor with `-d`, which
/// lists them all.
#[test]
fn nothing_is_said_with_the_flag_or_with_no_other_open() {
    let dirs = Dirs::new();
    let _one = session(&dirs, NAME);
    let mut desk = Attached::start(&dirs, &["attach"]);
    desk.wait_drawn(NAME);
    let _other = session(&dirs, OTHER);
    let mut here = Attached::start(&dirs, &["attach", "-d"]);
    here.wait_for("the choice", "Attach to which?");
    here.type_keys(format!("{OTHER}\r").as_bytes());
    here.wait_drawn(OTHER);
    here.quit_spyc();
    desk.quit_spyc();
    for shown in [desk.text(), here.text()] {
        assert!(!shown.contains("another terminal"), "{shown:?}");
    }
}

/// Several are named in one line, one attached and one never detached alike.
#[test]
fn several_sessions_open_elsewhere_are_named_in_one_line() {
    let dirs = Dirs::new();
    let _sessions = EndSessions(&dirs);
    let first = plain(&dirs, &[]);
    std::fs::remove_file(dirs.home.join(".spycrc.toml")).unwrap();
    let _taken = session(&dirs, NAME);
    let _free = session(&dirs, OTHER);
    let mut desk = Attached::start(&dirs, &["attach", NAME]);
    desk.wait_drawn(NAME);
    let mut here = Attached::start(&dirs, &["attach"]);
    here.wait_drawn(OTHER);
    let mut names = [first.name.as_str(), NAME];
    names.sort_unstable();
    let open = format!("{} and {} are open in other terminals", names[0], names[1]);
    let whole = format!("{open}: `spyc attach -d NAME` takes one");
    wait_said(&here, &whole, &open);
    here.quit_spyc();
    desk.quit_spyc();
}
