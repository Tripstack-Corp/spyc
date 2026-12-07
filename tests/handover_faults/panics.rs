//! #1875: a panic of spyc's is a crash, not a quit. One that ends spyc,
//! its UI thread's or its input reader's, leaves every jar running, its
//! programs for `spyc -r` to take back. A quit still ends every tab's
//! program.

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

/// #1875, the owner's rule for every panic: a panic is a crash, not a quit.
/// A panic of spyc's input reader ends spyc, and leaves the tabs' jars
/// running as a panic on its UI thread does: no jar is told to end its
/// program, and `spyc -r` takes each back. `SPYC_PANIC_AT=tui.input` panics
/// the reader at the first key it reads.
#[test]
#[ignore = "red: #1875, a panic of the input reader ends every tab as a quit does"]
fn an_input_reader_panic_is_a_crash_not_a_quit() {
    let _turn = Turn::take();
    let world = World::new();
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let (mut a, before) = plain_with(&world, false, &[("SPYC_PANIC_AT", "tui.input")]);
    a.type_keys(b"j");
    let status = a.exit();
    assert!(
        !status.success() && a.text().contains("the input reader panicked"),
        "spyc didn't end on its input reader's panic: {status:?}; {}",
        a.tail()
    );
    eventually(
        "every jar hears its crashed spyc go",
        || before.jars.keys().all(|s| answered_owner(s).is_none()),
        || format!("jars {:?}", before.jars.keys().collect::<Vec<_>>()),
    );
    nothing_lost(
        &world,
        &before,
        "a panic is a crash, not a quit, and leaves the tabs' jars running",
    );
    let _back = bring_back(&world, &before, Back::Restore);
    nothing_lost(&world, &before, "back after the input reader's panic");
}

/// #1875 in an attached session: a panic on the UI thread of the spyc in the
/// session's own jar is a crash, not a quit. It leaves the tabs' jars
/// running, and `spyc -r` takes each back. The session starts from a plain
/// spyc's `^d`, its spyc inheriting `SPYC_PANIC_AT=tui.command`, and panics as
/// a terminal attached to the session's jar runs the first `:` command.
#[test]
fn a_panic_in_the_sessions_own_jar_is_a_crash_not_a_quit() {
    let _turn = Turn::take();
    let world = World::new();
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let (mut a, before) = plain_with(&world, false, &[("SPYC_PANIC_AT", "tui.command")]);
    a.type_keys(b"\x04");
    assert!(a.exit().success(), "the ^d failed: {}", a.tail());
    eventually(
        "the session's jar runs its spyc",
        || world.sessions().len() == 1 && pid_of(&world.sessions()[0], "program_pid").is_some(),
        || format!("{:?}", world.sessions()),
    );
    let socket = world.sessions().remove(0);
    let spyc = answered_pid(&socket, "program_pid");
    let jars: Vec<PathBuf> = before.jars.keys().cloned().collect();
    wait_owned(&world, &jars, spyc);
    let terminal = Terminal::attach(&world, &socket);
    eventually(
        "the session's spyc draws on the attached terminal",
        || terminal.text().contains("alpha-files.txt"),
        || format!("{:?}", squeezed(&terminal.text())),
    );
    terminal.type_keys(b":panic-here\r");
    eventually(
        "every jar hears the session's crashed spyc go",
        || jars.iter().all(|s| answered_owner(s).is_none()),
        || format!("{:?}", squeezed(&terminal.text())),
    );
    nothing_lost(
        &world,
        &before,
        "a panic is a crash, not a quit, and leaves the tabs' jars running",
    );
    let _back = bring_back(&world, &before, Back::Restore);
    nothing_lost(&world, &before, "back after the session's spyc panicked");
}
