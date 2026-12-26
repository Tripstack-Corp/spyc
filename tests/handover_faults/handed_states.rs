//! A session handed over with a tab whose program was told to end, and has.

use super::super::panics::{
    answering_home, plain_in, restart_tab, runs_only_its_own, start_stopped,
};
use super::super::*;
use super::saved_tabs;

/// A tab whose start failed once its jar's welcome had named its program, that
/// program told to end and ended since, handed over by `^d`: the next spyc
/// shows it ended and starts nothing, as for any program that has ended
/// (SPYC-TRAP `handover-starts-no-ended-tab`).
#[test]
#[ignore = "red until a handover brings back ended a told tab whose program has ended"]
fn a_handover_starts_no_tab_whose_failed_start_was_told_to_end() {
    let _turn = Turn::take();
    let world = World::new();
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let home = answering_home(&world, TABS);
    let (mut a, before) = plain_in(&world, &home, false, &[("SPYC_PANIC_AT", "tui.start:3")]);
    let mut seen: Vec<i32> = before.jars.values().copied().collect();
    restart_tab(&a, || start_stopped(&world, a.pid()));
    runs_only_its_own(&world, a.pid(), TABS - 1, &mut seen);
    let started = world.starts().len();
    let shown = a.text().len();
    a.type_keys(b"\x01k\x04");
    assert!(a.exit().success(), "the ^d failed: {}", &a.text()[shown..]);
    let states = || -> Vec<String> {
        let tabs = saved_tabs(&world);
        (tabs.iter().map(|t| t["program_state"].to_string())).collect()
    };
    eventually(
        "the next spyc saves the tab as ended, or starts it",
        || world.starts().len() > started || states().iter().any(|s| s == "\"ended\""),
        || format!("{:?}", states()),
    );
    assert_eq!(
        world.starts().len(),
        started,
        "the handover started the ended tab again: {:?}",
        states()
    );
}
