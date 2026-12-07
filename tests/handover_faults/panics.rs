//! #1875: a panic of spyc's is a crash, not a quit. One on its UI thread
//! leaves every jar running, its programs for `spyc -r` to take back. A
//! quit still ends every tab's program.

use super::*;

/// A plain spyc in a world of its own running [`TABS`] tabs, and a task with
/// `task`, with `vars` set: it, and what runs before the test acts.
fn plain_with(world: &World, task: bool, vars: &[(&str, &str)]) -> (Spyc, Before) {
    let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
    // macOS scans a new executable on its first run: not inside the waits.
    let _ = std::process::Command::new(spyc)
        .arg("--version")
        .fork_output();
    let home = world.home("ha", TABS);
    let dir = world.project("alpha");
    let a = Spyc::start_with(world, spyc, (&home, &dir), &[], vars);
    a.wait_drawn("alpha-files.txt");
    if task {
        start_task(world, &a);
    }
    let before = running(world, &[(a.pid(), TABS + usize::from(task))]);
    (a, before)
}

/// #1875, the owner's rule: a panic is a crash, not a quit. It leaves the
/// tabs' jars running, as a `kill -9` of spyc does: spyc's links to its jars
/// end and no jar is told to end its program, so every tab's and task's
/// program runs on in its jar, and `spyc -r` takes each back.
/// `SPYC_PANIC_AT=tui.command` panics the UI thread as it runs the first `:`
/// command.
#[test]
#[ignore = "red: #1875, a panic on spyc's UI thread has every jar end its program"]
fn a_panic_is_a_crash_not_a_quit_and_leaves_every_jar_running() {
    let _turn = Turn::take();
    let world = World::new();
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let (mut a, before) = plain_with(&world, true, &[("SPYC_PANIC_AT", "tui.command")]);
    a.type_keys(b":panic-here\r");
    let status = a.exit();
    let reported = std::fs::read_dir(world.state().join("spyc/crash"))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| std::fs::read_to_string(e.path()).ok())
        .any(|r| r.contains("a panic at tui.command"));
    assert!(
        status.exit_code() == 101 && (reported || a.text().contains("a panic at tui.command")),
        "spyc didn't panic at tui.command: {status:?}; {}",
        a.tail()
    );
    // A jar hears its owner go after every frame its owner sent it: once each
    // names no owner, any word to end its program has reached it.
    eventually(
        "every jar hears its crashed spyc go",
        || before.jars.keys().all(|s| answered_owner(s).is_none()),
        || {
            format!(
                "owners {:?}",
                before
                    .jars
                    .keys()
                    .map(|s| described(s, "owner_pid"))
                    .collect::<Vec<_>>()
            )
        },
    );
    nothing_lost(
        &world,
        &before,
        "a panic is a crash, not a quit, and leaves the tabs' jars running",
    );
    let _back = bring_back(&world, &before, Back::Restore);
    nothing_lost(&world, &before, "back after the panic");
}

/// The control for #1875: a quit, unlike a panic, ends every tab's program. A
/// jar may keep its program's exit a while for an owner to hear, so only the
/// programs are looked for. No task runs: a quit ends a task's program only
/// through its host's drop, whose word to the jar can race spyc's exit.
#[test]
fn a_quit_ends_every_tabs_program() {
    let _turn = Turn::take();
    let world = World::new();
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let (mut a, before) = plain_with(&world, false, &[]);
    a.type_keys(b":q\r");
    // It asks first while programs run; a key typed once it has gone meets a
    // closed PTY.
    let seen = Arc::clone(&a.seen);
    eventually(
        "spyc asks whether to quit, or quits",
        || {
            squeezed(&String::from_utf8_lossy(&seen.lock().unwrap())).contains("quitanyway?[y/N]")
                || a.child.try_wait().unwrap().is_some()
        },
        || {
            let shown = squeezed(&String::from_utf8_lossy(&seen.lock().unwrap()));
            let tail: String = shown.chars().rev().take(400).collect();
            format!(
                "it last showed, words run together: {:?}",
                tail.chars().rev().collect::<String>()
            )
        },
    );
    a.type_keys(b"y");
    assert!(a.exit().success(), "the quit failed: {}", a.tail());
    eventually(
        "every program ends",
        || before.jars.values().all(|p| !alive(*p)),
        || {
            let left: Vec<_> = before.jars.iter().filter(|(_, p)| alive(**p)).collect();
            format!("still running: {left:?}")
        },
    );
}
