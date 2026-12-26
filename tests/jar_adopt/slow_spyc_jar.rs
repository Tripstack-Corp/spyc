//! #1926: a `spyc-jar` that never says its build holds nobody. A quit ends
//! the wait for it, and so does a second `^d`; spyc says it waits once a
//! minute has gone. The probes are r30-upgrade's.

use super::*;
use crate::fork_lock::{copy_program, write_program};

/// A spyc whose `spyc-jar` has been asked its build and never says it, and
/// the file with the pid of each ask.
fn beside_a_silent_spyc_jar(dirs: &Dirs, left: &mut Leftovers) -> (Spyc, PathBuf) {
    let at = |name: &str| dirs.root.path().join(name);
    let (bin, asks) = (at("bin"), at("asks"));
    std::fs::create_dir(&bin).unwrap();
    let built = Path::new(env!("CARGO_BIN_EXE_spyc"));
    copy_program(built, bin.join("spyc")).unwrap();
    let jar = built.with_file_name("spyc-jar");
    // Nothing makes `go`: it waits until the test's directory has gone.
    let silent = test_programs::gated_jar(None, &at("go"), &jar);
    write_program(at("silent"), silent).unwrap();
    write_program(
        bin.join("spyc-jar"),
        format!(
            "#!/bin/sh\necho $$ >> '{}'\nexec '{}' \"$@\"\n",
            asks.display(),
            at("silent").display()
        ),
    )
    .unwrap();
    let spyc = Spyc::start_from(&bin.join("spyc"), dirs, &[]);
    left.0.push(spyc.pid());
    spyc.eventually("spyc asks spyc-jar its build", || !noted(&asks).is_empty());
    left.0.extend(noted(&asks));
    (spyc, asks)
}

/// What `spyc`'s terminal shows.
fn screen(spyc: &Spyc) -> String {
    let text = String::from_utf8_lossy(&spyc.seen.lock().unwrap()).into_owned();
    crate::screen::shown(&text, (30, 100))
}

#[test]
fn a_quit_ends_the_wait_for_a_spyc_jar_that_never_answers() {
    let dirs = dirs();
    let mut left = Leftovers(Vec::new());
    let (mut spyc, asks) = beside_a_silent_spyc_jar(&dirs, &mut left);
    spyc.eventually("the tab waits", || screen(&spyc).contains("Starting this"));
    spyc.type_keys(b":q\r");
    spyc.eventually("spyc asks whether to quit", || {
        screen(&spyc).contains("quit anyway? [y/N]")
    });
    spyc.type_keys(b"y");
    eventually("the quit goes on without spyc-jar", || spyc.exited());
    eventually("the ask ends with it", || {
        noted(&asks).iter().all(|pid| !alive(*pid))
    });
    assert!(!dirs.pidfile.exists(), "the tab's program ran");
}

#[test]
fn a_second_ctrl_d_ends_the_wait_for_a_spyc_jar_that_never_answers() {
    let dirs = dirs();
    // No tab: one still starting is another reason to stay.
    std::fs::write(dirs.home.join(".spycrc.toml"), "[pane]\njars = true\n").unwrap();
    let mut left = Leftovers(Vec::new());
    let (mut spyc, _) = beside_a_silent_spyc_jar(&dirs, &mut left);
    spyc.eventually("spyc draws", || spyc.shows("<Empty>"));
    spyc.type_keys(b"\x04");
    spyc.eventually("the ^d says what ends its wait", || {
        screen(&spyc).contains("^d again stops waiting")
    });
    spyc.type_keys(b"\x04");
    spyc.eventually("the wait ends", || {
        screen(&spyc).contains("stopped waiting for spyc-jar")
    });
    assert!(!spyc.exited(), "spyc left");
    assert!(session_jar(&dirs).is_none(), "the session moved");
}

/// Nothing is typed, so the notice comes of the running loop's own timer.
#[test]
fn a_spyc_jar_that_hasnt_answered_in_a_minute_is_said_on_screen() {
    let dirs = dirs();
    let mut left = Leftovers(Vec::new());
    let (spyc, _) = beside_a_silent_spyc_jar(&dirs, &mut left);
    spyc.eventually("spyc says spyc-jar is slow", || {
        screen(&spyc).contains("spyc-jar hasn't started after 60 s")
    });
}
