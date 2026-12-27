//! A session attached in another live terminal is left there by `spyc attach`
//! with no `-d`, as `screen -r` leaves it, whether or not it was ever detached.

use rustix::process::Signal;

use super::never_detached::{left_and_ended, plain, refused_there, starts};
use super::*;

/// An SSH agent's socket at `name`, held by its listener.
fn agent(dirs: &Dirs, name: &str) -> (std::os::unix::net::UnixListener, PathBuf) {
    let at = dirs.root.path().join(name);
    (std::os::unix::net::UnixListener::bind(&at).unwrap(), at)
}

/// That `said` leaves the session `name` where it is and gives the command that
/// takes it.
fn assert_wants_the_flag(said: &str, name: &str) {
    assert!(
        said.contains("another terminal") && said.contains(&format!("`spyc attach -d {name}`")),
        "{said:?}"
    );
}

/// With no flag, by its name and without one, it is refused and the terminal it
/// is attached in keeps it, its tabs' SSH agent too.
#[test]
fn a_session_attached_in_another_terminal_is_left_there_with_no_flag() {
    let dirs = Dirs::new();
    let jar = session(&dirs, NAME);
    let (_a, desks) = agent(&dirs, "a.agent");
    let (_b, asks) = agent(&dirs, "b.agent");
    let env: &[(&str, &Path)] = &[("SSH_AUTH_SOCK", &desks)];
    let mut desk = Attached::start_env(&dirs, &["attach", NAME], env);
    desk.wait_drawn(NAME);
    let link = (dirs.runtime.join("spyc/ssh-agents")).join(format!("{NAME}.session"));
    let leads_to = || std::fs::canonicalize(&link).unwrap();
    let desks = std::fs::canonicalize(&desks).unwrap();
    assert_eq!(leads_to(), desks, "premise");
    for args in [&["attach", NAME][..], &["attach"]] {
        let env: &[(&str, &Path)] = &[("SSH_AUTH_SOCK", &asks)];
        let mut asking = Attached::start_env(&dirs, args, env);
        assert!(!asking.exit().success(), "{:?}", asking.text());
        assert_wants_the_flag(&asking.text(), NAME);
        assert!(!asking.text().contains(ALT_SCREEN), "it attached");
    }
    assert!(desk.child.try_wait().unwrap().is_none(), "it was let go");
    assert_eq!(
        jar.described("owner_pid"),
        desk.child.process_id().map(|p| p.to_string())
    );
    assert_eq!(
        leads_to(),
        desks,
        "a refused attach moved the tabs' SSH agent"
    );
    desk.quit_spyc();
}

/// A terminal that closed needs none, though its jar may name its client yet.
#[test]
fn a_session_whose_attached_terminal_has_just_gone_needs_no_flag() {
    let dirs = Dirs::new();
    let _jar = session(&dirs, NAME);
    let mut desk = Attached::start(&dirs, &["attach", NAME]);
    desk.wait_drawn(NAME);
    send_signal(desk.child.process_id().unwrap(), Signal::KILL);
    let _ = desk.exit();
    let mut next = Attached::start(&dirs, &["attach", NAME]);
    next.wait_drawn(NAME);
    next.quit_spyc();
}

/// A terminal its jar dropped for its silence, as one stopped or a computer
/// asleep, may go on: it is no terminal that went, and only `-d` takes its
/// session.
#[test]
fn a_session_whose_terminal_went_silent_wants_the_flag() {
    let dirs = Dirs::new();
    let deadline: &[&str] = &["--deadline-ms", "2000"];
    let jar = Jar::start_with(&dirs, session_socket(&dirs, NAME), deadline);
    keep_token(&dirs, NAME);
    jar.wait_for_spyc();
    let desk = Attached::start(&dirs, &["attach", NAME]);
    desk.wait_drawn(NAME);
    let client = desk.child.process_id().unwrap();
    send_signal(client, Signal::STOP);
    eventually("the jar to drop the stopped terminal", || {
        jar.described("owner_left").as_deref() == Some("silent")
    });
    let said = refused_there(&dirs, &["attach", NAME]);
    assert_wants_the_flag(&said, NAME);
    let mut taker = Attached::start(&dirs, &["attach", "-d", NAME]);
    taker.wait_drawn(NAME);
    send_signal(client, Signal::CONT);
    taker.quit_spyc();
}

/// Two at once with no flag: one has the session, and stays; the other is told
/// what takes it.
#[test]
fn two_attaches_at_once_with_no_flag_leave_the_first_on() {
    let dirs = Dirs::new();
    let _jar = session(&dirs, NAME);
    let one = Attached::start(&dirs, &["attach", NAME]);
    let other = Attached::start(&dirs, &["attach", NAME]);
    let (mut left, ended) = left_and_ended(one, other);
    ended.read_to_the_end();
    assert_wants_the_flag(&ended.text(), NAME);
    left.wait_drawn(NAME);
    left.quit_spyc();
}

/// A second plain spyc beside the one whose tab's jar is at `besides`: its
/// terminal closed, its own tab's program running on.
fn another_without_its_terminal(dirs: &Dirs, besides: &Path) -> EndTabJar {
    let mut second = Attached::start(dirs, &[]);
    second.wait_drawn(&dirs.mark());
    let mut tab = None;
    eventually(
        "the second session's tab to run, saved with its jar",
        || {
            tab = saved_sessions::saved_jar_sockets(&dirs.state)
                .into_iter()
                .map(PathBuf::from)
                .find(|jar| jar != besides && described(jar, "program_pid").is_some());
            tab.is_some() && starts(dirs) == 2
        },
    );
    send_signal(second.child.process_id().unwrap(), Signal::HUP);
    let _ = second.exit();
    EndTabJar(tab.expect("the wait saw it"))
}

fn owned(tab: &EndTabJar) -> bool {
    described(&tab.0, "owner").as_deref() == Some("connected")
}

/// Two sessions whose terminals closed: the question names both, and the answer
/// takes that one alone.
#[test]
fn two_sessions_with_no_terminal_are_asked_about() {
    let dirs = Dirs::new();
    let _sessions = EndSessions(&dirs);
    let mut first = plain(&dirs, &[]);
    let second = another_without_its_terminal(&dirs, &first.tab.0);
    first.lose_its_terminal();
    let asks = Attached::start(&dirs, &["attach"]);
    asks.wait_for("the question", "Attach to which?");
    let names = saved_sessions::saved_names(&dirs.state);
    assert_eq!(names.len(), 2, "premise: {names:?}");
    for name in names {
        assert!(asks.text().contains(&name), "{name}: {:?}", asks.text());
    }
    asks.type_keys(format!("{}\r", first.name).as_bytes());
    asks.wait_drawn(&dirs.mark());
    eventually("the one picked to be taken", || owned(&first.tab));
    assert!(!owned(&second), "the other was taken too");
    assert_eq!(starts(&dirs), 2, "a program was started again");
}

/// With no name, a session whose terminal has gone comes before one attached in
/// another, which stays there: nothing is asked.
#[test]
fn with_no_name_a_session_that_needs_no_flag_comes_first() {
    let dirs = Dirs::new();
    let _sessions = EndSessions(&dirs);
    let mut first = plain(&dirs, &[]);
    first.lose_its_terminal();
    let mut desk = Attached::start(&dirs, &["attach", &first.name]);
    desk.wait_drawn(&dirs.mark());
    let second = another_without_its_terminal(&dirs, &first.tab.0);
    let next = Attached::start(&dirs, &["attach"]);
    next.wait_drawn(&dirs.mark());
    eventually("the session with no terminal to be taken", || {
        owned(&second)
    });
    assert!(!next.text().contains("Attach to which?"));
    let line = super::open_elsewhere::line(&first.name);
    super::open_elsewhere::wait_said(&next, &line, &line);
    assert!(desk.child.try_wait().unwrap().is_none(), "it was let go");
    assert_eq!(starts(&dirs), 2, "a program was started again");
}
