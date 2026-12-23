//! A tab closed, or its spyc quit, while its program is still being taken back
//! from its jar: here the session's spyc waits for a `spyc-jar` that hasn't
//! said its build (#1926), so no tab is back yet. The program is ended in the
//! jar it runs in, which needs nothing of the new `spyc-jar` (owner ruling
//! 93), and one whose own jar doesn't answer is named.
//!
//! Each program ignores the ask to end and the hangup, so only a kill ends it.

use super::closes::{NOT_SEEN_TO_END, Stopped, Waiting, asks_to_close};
use super::*;

/// `:q` in `w`'s session, answered.
fn quits(w: &Waiting) {
    let from = w.terminal.text().len();
    w.terminal.type_keys(b"\x011\x01k:q\r");
    eventually(
        "spyc asks whether to quit",
        || squeezed(&w.terminal.text()[from..]).contains("quitanyway?"),
        || w.terminal.text()[from..].to_string(),
    );
    w.terminal.type_keys(b"y");
}

/// spyc goes, and as it has gone so has each of `ended`'s programs, the tabs
/// counted from 0.
fn gone_with(w: &Waiting, ended: &[usize]) {
    eventually("spyc quits", || !alive(w.own), || w.noted());
    let run_on: Vec<_> = ended.iter().filter(|n| w.runs(**n)).collect();
    assert!(
        run_on.is_empty(),
        "the programs of tabs {run_on:?} run on after the quit: {}",
        w.noted()
    );
}

#[test]
fn a_quit_ends_the_tabs_a_silent_spyc_jar_keeps_waiting() {
    let _turn = Turn::take();
    let world = World::new();
    let w = Waiting::on_a_slow_spyc_jar(&world);
    quits(&w);
    gone_with(&w, &[0, 1]);
    assert!(!w.noted().contains(NOT_SEEN_TO_END), "{}", w.noted());
    assert_eq!(world.starts().len(), TABS, "a program started again");
    no_check_fired(&world, "a quit past a silent spyc-jar");
}

/// The `spyc-jar` answers as spyc quits: a take-back that wins has its
/// program ended as a landed tab's is, and one that doesn't in its old jar.
#[test]
fn a_quit_ends_the_tabs_a_spyc_jar_that_answers_late_kept_waiting() {
    let _turn = Turn::take();
    let world = World::new();
    let w = Waiting::on_a_slow_spyc_jar(&world);
    quits(&w);
    std::fs::write(&w.go, "").unwrap();
    gone_with(&w, &[0, 1]);
    assert_eq!(world.starts().len(), TABS, "a program started again");
    no_check_fired(&world, "a quit as a slow spyc-jar answers");
}

/// One tab's own jar is stopped: the quit names that tab and its jar, and
/// goes, the other tab's program ended.
#[test]
fn a_quit_names_a_waiting_tab_whose_own_jar_doesnt_answer() {
    let _turn = Turn::take();
    let world = World::new();
    let w = Waiting::on_a_slow_spyc_jar(&world);
    let stopped = Stopped::stop(answered_pid(&w.tabs[0], "pid"));
    quits(&w);
    gone_with(&w, &[1]);
    let jar = w.tabs[0].display().to_string();
    let noted = w.noted();
    assert!(
        (noted.lines()).any(|l| l.contains(NOT_SEEN_TO_END) && l.contains(&jar)),
        "the quit didn't name the tab whose jar at {jar} didn't answer: {noted}"
    );
    drop(stopped);
    no_check_fired(&world, "a quit with a waiting tab's jar stopped");
}

/// `^a R` on a tab that waits, then a quit: the program the restart was to
/// end first is ended, and none starts in its place.
#[test]
fn a_quit_ends_the_program_a_waiting_restart_was_to_replace() {
    let _turn = Turn::take();
    let world = World::new();
    let w = Waiting::on_a_slow_spyc_jar(&world);
    let from = w.terminal.text().len();
    let since = || squeezed(&w.terminal.text()[from..]);
    w.terminal.type_keys(b"\x011\x01R");
    eventually(
        "spyc asks whether to restart the tab",
        || since().contains("restart") && since().contains("[y/N]"),
        since,
    );
    w.terminal.type_keys(b"y");
    eventually(
        "the restart waits to end the tab's program",
        || since().contains("Endingthistab'sprogram"),
        since,
    );
    quits(&w);
    gone_with(&w, &[0, 1]);
    assert_eq!(world.starts().len(), TABS, "a program started again");
    no_check_fired(&world, "a quit with a restart that waits");
}

/// A tab closed while it waits, spyc running on: its program ends, and the
/// other tab's runs on.
#[test]
fn a_waiting_tab_closed_ends_its_program() {
    let _turn = Turn::take();
    let world = World::new();
    let w = Waiting::on_a_slow_spyc_jar(&world);
    asks_to_close(1, |k| w.terminal.type_keys(k), || w.terminal.text());
    w.terminal.type_keys(b"y");
    eventually(
        "the closed tab's program ends, the spyc-jar still silent",
        || !w.runs(0),
        || w.noted(),
    );
    assert!(alive(w.own) && w.runs(1), "{}", w.noted());
    std::fs::write(&w.go, "").unwrap();
    wait_owned(&world, std::slice::from_ref(&w.tabs[1]), w.own);
    assert_eq!(world.starts().len(), TABS, "a program started again");
    no_check_fired(&world, "a close past a silent spyc-jar");
}

/// A tab closed while it waits, then `:upgrade` in place: the closed tab's
/// program has ended as the new image starts, the `spyc-jar` still silent,
/// and the open tab's runs on, for the upgraded spyc to take back.
#[test]
fn an_upgrade_ends_a_closed_tab_that_waited_and_leaves_the_open_one() {
    let _turn = Turn::take();
    let world = World::new();
    let w = Waiting::on_a_slow_spyc_jar(&world);
    asks_to_close(1, |k| w.terminal.type_keys(k), || w.terminal.text());
    w.terminal.type_keys(b"y\x01k:upgrade\r");
    eventually("the upgraded spyc starts", || w.upgraded(), || w.noted());
    assert!(
        !w.runs(0),
        "the closed tab's program runs on after the upgrade: {}",
        w.noted()
    );
    assert!(w.runs(1), "the open tab's program ended: {}", w.noted());
    std::fs::write(&w.go, "").unwrap();
    let kept = &w.tabs[1];
    wait_owned(&world, std::slice::from_ref(kept), w.own);
    assert_eq!(program_held(kept, w.before.jars[kept]), Ok(()));
    assert_eq!(world.starts().len(), TABS, "a program started again");
    no_check_fired(&world, "an upgrade past a closed tab that waited");
}
