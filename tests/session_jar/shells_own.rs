//! What a shell had on its terminal's stacks before `spyc attach`, its window title and
//! its keyboard flags, is on them after it, whichever way the attach ended.

use rustix::process::Signal;

use super::attached_ways_out::{Stacks, let_go};
use super::*;

/// `term`, its client ended, is left nothing of spyc's and has all of the shell's.
pub fn has_its_own(term: &Attached, how: &str) {
    let left = Stacks::after(&term.text());
    assert_eq!(left, Stacks::default(), "{how}: {:?}", term.text());
}

fn drawn(dirs: &Dirs, args: &[&str]) -> Attached {
    let term = Attached::start(dirs, args);
    term.wait_drawn(NAME);
    term.wait_for("the wheel's reports", "\x1b[?1000h");
    term
}

/// A way to leave, given the session and the client.
type Leave = fn(&Dirs, &Jar, &Attached);

const WAYS: [(&str, Leave); 10] = [
    ("^d", |_, _, term| term.type_keys(b"\x04\x04")),
    ("^\\", |_, _, term| term.type_keys(b"\x1c")),
    (":detach", |_, _, term| term.type_keys(b":detach\r")),
    (":q", |_, _, term| term.type_keys(b":q\r")),
    ("SIGTERM", |_, _, term| ends(term, Signal::TERM)),
    ("SIGHUP", |_, _, term| ends(term, Signal::HUP)),
    ("a stop, then SIGTERM", |_, _, term| {
        for signal in [Signal::STOP, Signal::TERM, Signal::CONT] {
            ends(term, signal);
        }
    }),
    ("a take-over", |dirs, _, _| {
        drawn(dirs, &["attach", "-d", NAME]).quit_spyc();
    }),
    ("spyc killed", |_, jar, _| {
        send_signal(spyc_of(jar), Signal::KILL);
    }),
    ("the jar killed", |_, jar, _| {
        send_signal(jar_pid(&jar.socket), Signal::KILL);
    }),
];

fn ends(term: &Attached, signal: Signal) {
    send_signal(term.child.process_id().unwrap(), signal);
}

#[test]
fn every_way_out_of_an_attach_leaves_the_shell_its_own() {
    for (how, leave) in WAYS {
        let dirs = Dirs::new();
        let jar = session(&dirs, NAME);
        let mut term = drawn(&dirs, &["attach", NAME]);
        leave(&dirs, &jar, &term);
        let _ = term.exit_by(how);
        has_its_own(&term, how);
    }
}

/// spyc set nothing on a terminal that attached while a program of its had the
/// screen, so the client's end takes nothing off it.
#[test]
fn a_terminal_spyc_never_drew_on_keeps_its_own() {
    for (how, leave) in WAYS {
        // The others are spyc's, which hears no key and takes no terminal over meanwhile.
        if !["^\\", "SIGTERM", "SIGHUP", "spyc killed", "the jar killed"].contains(&how) {
            continue;
        }
        let dirs = Dirs::new();
        let jar = session(&dirs, NAME);
        let first = drawn(&dirs, &["attach", NAME]);
        first.type_keys(b"$");
        first.wait_for("the shell", "spyc subshell");
        ends(&first, Signal::KILL);
        eventually("the jar to have let the terminal go", || {
            jar.described("owner_pid").as_deref() == Some("")
        });
        let mut next = Attached::start(&dirs, &["attach", NAME]);
        eventually("the shell to answer in the next terminal", || {
            next.type_keys(b"echo at-$((6*7))\r");
            next.text().contains("at-42")
        });
        // A leaving key read with other text may be a paste's: it is typed once the
        // client has read all before it, the terminal's answers to the shell's prompts
        // (#2914) among them. The shell's loop has no prompt, so it asks no more: a
        // line typed once it runs comes behind the last answer.
        next.type_keys(b"echo reads-$((6*8)); while read -r l; do echo \"$l-read\"; done\r");
        next.wait_for("the shell to read on with no prompt", "reads-48");
        next.type_keys(b"\rlast\r");
        next.wait_for("the last line to be read", "last-read");
        leave(&dirs, &jar, &next);
        let _ = next.exit_by(how);
        assert!(!next.text().contains(ALT_SCREEN), "premise: {how}");
        has_its_own(&next, how);
    }
}

/// A client its jar dropped for its silence comes back, and spyc sets the terminal up
/// again, over what it had set.
#[test]
fn a_client_that_came_back_leaves_the_shell_its_own() {
    for (how, leave) in WAYS {
        if !["^d", "^\\", ":q", "SIGTERM", "spyc killed"].contains(&how) {
            continue;
        }
        let dirs = Dirs::new();
        // Well over the two seconds between a client's pings: only a stop is silence.
        let deadline: &[&str] = &["--deadline-ms", "5000"];
        let jar = Jar::start_with(&dirs, session_socket(&dirs, NAME), deadline);
        keep_token(&dirs, NAME);
        jar.wait_for_spyc();
        let mut term = drawn(&dirs, &["attach", NAME]);
        for _ in 0..2 {
            ends(&term, Signal::STOP);
            let_go(&dirs, &jar);
            let modes = [BRACKETED_PASTE, "\x1b[?1000h"];
            let sets = || modes.map(|mode| term.text().matches(mode).count());
            let before = sets();
            ends(&term, Signal::CONT);
            patience::until_seen(
                "spyc to set the terminal up again",
                Duration::from_millis(50),
                || sets().iter().zip(before).all(|(now, was)| *now > was),
                || {
                    let now = sets();
                    let text = term.text();
                    let from = text.char_indices().rev().nth(599).map_or(0, |(at, _)| at);
                    let last = &text[from..];
                    format!("{how}, set {before:?} times before, now {now:?}; last:\n{last:?}")
                },
            );
        }
        leave(&dirs, &jar, &term);
        let _ = term.exit_by(how);
        has_its_own(&term, how);
    }
}
