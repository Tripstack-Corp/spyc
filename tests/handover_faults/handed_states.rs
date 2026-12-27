//! A session handed over with a tab part way: its program told to end, and
//! ended; or its jar not back yet, and input held for it.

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

/// The jar of tab `n`, from 0, that spyc `own` has saved as its own.
fn saved_jar(world: &World, own: i32, n: usize) -> PathBuf {
    let jar = || {
        let saved = world.saved().into_iter().find(|s| s.pid == Some(own))?;
        saved.tabs.get(n).cloned()
    };
    eventually("the tab is saved", || jar().is_some(), String::new);
    jar().expect("just saved")
}

/// A session in its own jar whose first tab is being taken back, its jar let
/// go by a stall and silent since, typed into, with a newer spyc installed and
/// the keys in the files: the session's spyc, its socket, a terminal, the
/// tab's jar and what keeps that silent.
fn typed_as_taken_back(world: &World) -> (i32, PathBuf, Terminal, PathBuf, detach_window::Stopped) {
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let (installed, socket, _) = upgrade::moved_into_its_jar(world);
    let own = answered_pid(&socket, "program_pid");
    let jar = saved_jar(world, own, 0);
    let stalled = detach_window::Stopped::pids(vec![own]);
    eventually(
        "the tab's jar lets the stalled spyc go",
        || described(&jar, "owner").is_some_and(|o| o.starts_with("none")),
        || format!("{:?}", described(&jar, "owner")),
    );
    let silent = detach_window::Stopped::jars(std::slice::from_ref(&jar));
    drop(stalled);
    eventually(
        "spyc takes the tab back",
        || saved_tabs(world)[0]["program_state"] == "starting",
        || format!("{:?}", saved_tabs(world)),
    );
    let terminal = Terminal::attach(world, &socket);
    terminal.type_keys(b"\x011");
    eventually(
        "the tab says that it is being taken back",
        || squeezed(&terminal.text()).contains("Takingthistab'sprogramback"),
        || terminal.text(),
    );
    terminal.type_keys(b"typed-early\r");
    upgrade::newer_install(&installed);
    ended_tab::to_files(&terminal.seen, |keys| terminal.type_keys(keys));
    (own, socket, terminal, jar, silent)
}

/// What is typed into a tab being taken back waits in spyc, which an upgrade
/// in place replaces: `:upgrade` asks first. Kept, it reaches the program
/// once the tab is back.
#[test]
fn an_upgrade_asks_about_what_was_typed_into_a_tab_being_taken_back() {
    let _turn = Turn::take();
    let world = World::new();
    let (own, _, terminal, _, silent) = typed_as_taken_back(&world);
    let from = terminal.text().len();
    terminal.type_keys(b":upgrade\r");
    let asks = || squeezed(&terminal.text()[from..]).contains("mayloseit—upgradeanyway?");
    eventually(
        "spyc asks before it upgrades, or upgrades",
        || asks() || upgrade::images(&world, own) >= 2,
        || terminal.text()[from..].to_string(),
    );
    assert!(asks(), "the upgrade dropped what was typed, unasked");
    terminal.type_keys(b"n");
    drop(silent);
    eventually(
        "what was typed reaches its program",
        || terminal.text().contains("typed-early"),
        || terminal.text(),
    );
    assert_eq!(upgrade::images(&world, own), 1, "it upgraded all the same");
    no_check_fired(&world, "after the upgrade was put off");
}

/// A tab `^z` stopped is still shown so once `:upgrade` has replaced spyc,
/// and one `^z` wakes its program.
#[test]
fn a_stopped_tab_says_so_after_an_upgrade_and_one_ctrl_z_wakes_it() {
    let _turn = Turn::take();
    let world = World::new();
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let (installed, socket, _) = upgrade::moved_into_its_jar(&world);
    let own = answered_pid(&socket, "program_pid");
    let terminal = Terminal::attach(&world, &socket);
    // The session's jar lets a terminal go that says nothing for 10 s.
    let text = || {
        let _ = terminal.tx.send(&Msg::Ping { n: 1 });
        terminal.text()
    };
    // A tab of no shell, which `^z` would go to.
    terminal.type_keys(b"\x01c\x15cat\r");
    eventually(
        "the tab's start has landed",
        || {
            text();
            let tabs = saved_tabs(&world);
            tabs.get(TABS)
                .is_some_and(|t| t["program_state"] == "running")
        },
        || format!("{:?}", saved_tabs(&world)),
    );
    let jar = saved_jar(&world, own, TABS);
    let word = || described(&jar, "suspended").unwrap_or_default();
    terminal.type_keys(b"\x1a");
    eventually(
        "^z stops the tab's program",
        || text().contains('💤') && word() == "yes",
        || format!("{:?}\n{}", word(), terminal.text()),
    );
    upgrade::newer_install(&installed);
    ended_tab::to_files(&terminal.seen, |keys| terminal.type_keys(keys));
    terminal.type_keys(b":upgrade\r");
    let since = || {
        let text = text();
        let (_, since) = text.rsplit_once("[upgrading to the spyc at")?;
        Some(since.to_string())
    };
    eventually(
        "the upgraded spyc shows the tab as stopped",
        || since().is_some_and(|s| s.contains('💤')),
        || format!("{:?}\n{}", word(), terminal.text()),
    );
    assert_eq!(upgrade::images(&world, own), 2, "premise: it upgraded");
    terminal.type_keys(b"\x013\x1awoken-once\r");
    eventually(
        "one ^z wakes its program, which gets what is typed",
        || since().is_some_and(|s| squeezed(&s).contains("woken-once")),
        || terminal.text(),
    );
    assert_eq!(word(), "", "its jar is told");
    no_check_fired(&world, "after the tab woke");
}
