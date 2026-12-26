//! A spyc killed while a tab's start still waits for a slow `spyc-jar`, with a
//! save made meanwhile (#2563): nothing was marked and no jar asked, which only
//! that spyc knew and its save says. `spyc -r` starts the tab, once, whatever
//! stops the `-r` spyc in its turn.

use super::began_nothing::started_since_and_killed;
use super::*;
use crate::test_programs;

/// A spyc whose one tab, `home`'s, waits for a `spyc-jar` that says nothing
/// of its build, a save made meanwhile, and is then killed. The session's name.
fn killed_waiting(world: &World, home: &Path) -> String {
    let bin = world.root.join("bin");
    std::fs::create_dir(&bin).unwrap();
    let spyc = bin.join("spyc");
    copy_program(env!("CARGO_BIN_EXE_spyc"), &spyc).unwrap();
    let (asked, go) = (world.root.join("jar-asked"), world.root.join("jar-go"));
    let jar = Path::new(env!("CARGO_BIN_EXE_spyc-jar"));
    let slow = test_programs::gated_jar(Some(&asked), &go, jar);
    write_program(bin.join("spyc-jar"), slow).unwrap();
    let mut a = Spyc::start(world, &spyc, (home, &world.project("alpha")), &[], None);
    eventually(
        "spyc asks the slow spyc-jar its build",
        || asked.exists(),
        || a.tail(),
    );
    saved_as(world, "starting", &a);
    let tab = saved_tabs(world).remove(0);
    assert!(tab["jar_program"].is_null(), "premise: no program: {tab}");
    let marks = std::fs::read_dir(world.state().join("spyc/jar-tokens"));
    let marked = |e: std::fs::DirEntry| e.path().extension().is_some_and(|x| x == "starting");
    assert!(
        !marks.into_iter().flatten().flatten().any(marked),
        "premise: no start is marked"
    );
    let name = session_name(world);
    crash(&mut a);
    std::fs::write(&go, "").unwrap();
    assert!(world.starts().is_empty(), "premise: nothing ran");
    assert!(world.jars().is_empty(), "premise: no jar was started");
    name
}

/// What the owner asked for: the tab starts by itself, once.
#[test]
fn a_crash_as_a_tab_waits_for_a_slow_spyc_jar_starts_the_tab() {
    let _turn = Turn::take();
    let world = world_pausing_at("none-such");
    let name = killed_waiting(&world, &world.home("ha", 1));
    comes_back_as_the_start(&world, &name, 1);
}

/// The `-r` spyc is killed in its turn, before its own save, with the tab's
/// program running and its jar killed: none starts beside it.
#[test]
fn a_restore_killed_before_its_save_leaves_no_second_start() {
    started_since_and_killed(true, "restore.started", killed_waiting);
}

/// With jars off, whose start leaves no mark.
#[test]
fn a_restore_with_jars_off_killed_before_its_save_leaves_no_second_start() {
    started_since_and_killed(false, "restore.started", killed_waiting);
}
