//! The jars a session's spyc starts, and the test's end. The session's jar and
//! its spyc are killed as a test drops them, which leaves a tab's jar running,
//! as a spyc that is killed does for `spyc -r`.

use rustix::fs::{Mode, OFlags};

use super::*;

/// Open a tab running `command` on `term` as a user opens one: a session's
/// spyc restores its own tabs, so `[pane] tabs` opens none. Its jar, ended
/// with its program when this drops.
pub fn open_tab(dirs: &Dirs, term: &Attached, command: &str) -> EndTabJar {
    term.type_keys(b"\x01c");
    term.wait_for("the new tab's prompt", "pane command:");
    // The prompt offers `claude`: rubbed out first.
    term.type_keys(b"\x7f\x7f\x7f\x7f\x7f\x7f");
    term.type_keys(format!("{command}\r").as_bytes());
    let mut socket = None;
    eventually("the tab's program to run in its jar", || {
        socket = sockets_in(&dirs.runtime.join("spyc/jars"))
            .pop()
            .filter(|s| described(s, "program_pid").is_some());
        socket.is_some()
    });
    EndTabJar(socket.expect("the wait saw it"))
}

/// A tab's jar holds the lifeline its session's jar was given, so it goes with
/// the test process however the test ends.
#[test]
fn a_tabs_jar_a_sessions_spyc_starts_holds_the_tests_lifeline() {
    let dirs = Dirs::new();
    own_jar::fifo(dirs.root.path(), "lifeline");
    let lifeline = dirs.root.path().join("lifeline");
    let open = |how| {
        let how = how | OFlags::NONBLOCK | OFlags::CLOEXEC;
        rustix::fs::open(&lifeline, how, Mode::empty())
    };
    // Held to write alone, so whoever has it open to read is a jar. That open
    // needs a reader there.
    let both = open(OFlags::RDWR).unwrap();
    let held = open(OFlags::WRONLY).unwrap();
    drop(both);
    let jar = Jar::start_env(
        &dirs,
        session_socket(&dirs, NAME),
        &[(test_jars::LIFELINE, &lifeline)],
    );
    keep_token(&dirs, NAME);
    jar.wait_for_spyc();
    let term = Attached::start(&dirs, &["attach", NAME]);
    term.wait_drawn(NAME);
    let tab = open_tab(&dirs, &term, "cat");
    drop(term);
    drop(jar);
    assert!(
        described(&tab.0, "program_pid").is_some(),
        "premise: the tab's jar outlives its session's"
    );
    let read = open(OFlags::WRONLY).map(drop);
    assert_eq!(
        read,
        Ok(()),
        "nothing has the lifeline open to read, so the tab's jar outlives the test"
    );
    drop(held);
}
