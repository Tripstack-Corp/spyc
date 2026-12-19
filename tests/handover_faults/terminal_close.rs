//! #2075, the owner's ruling (2026-12-16): a closed terminal is a crash, not a
//! quit. Every jar is kept, however spyc sees the loss first (a read or draw
//! error, or `SIGHUP`), so `spyc -r` takes every tab back.

use super::*;

/// A plain spyc running [`TABS`] tabs and a task, its terminal closed while
/// its session's leader holds back the `SIGHUP`, as a login shell does until
/// it passes it on: spyc sees the close only as its terminal's error. No jar
/// is told to end its program, and `spyc -r` takes each back.
#[test]
fn a_closed_terminal_is_a_crash_not_a_quit_and_leaves_every_jar_running() {
    let _turn = Turn::take();
    let world = World::new();
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
    // macOS scans a new executable on its first run: not inside the waits.
    let _ = std::process::Command::new(spyc)
        .arg("--version")
        .fork_output();
    let home = world.home("ha", TABS);
    let dir = world.project("alpha");
    let mut a = Spyc::start_closable(&world, spyc, (&home, &dir));
    a.wait_drawn("alpha-files.txt");
    start_task(&world, &a);
    let pid = a.spyc_pid();
    let before = running(&world, &[(pid, TABS + 1)]);
    a.close_terminal();
    let status = exit_drawing(&mut a, pid, &dir);
    // Its exit status is the shell's, spyc's own unless spyc outlived it.
    assert_ne!(
        status.exit_code(),
        101,
        "spyc panicked as its terminal closed; {}",
        a.tail()
    );
    eventually(
        "every jar hears its spyc go",
        || before.jars.keys().all(|s| answered_owner(s).is_none()),
        || {
            format!(
                "spyc ended {status:?}; jars {:?}",
                before.jars.keys().collect::<Vec<_>>()
            )
        },
    );
    nothing_lost(
        &world,
        &before,
        "a closed terminal is a crash, not a quit, and leaves the tabs' jars running",
    );
    let _back = bring_back(&world, &before, Back::Restore);
    nothing_lost(&world, &before, "back after the terminal closed");
}

/// Wait for `a`, its terminal closed, to exit, spyc (`pid`) and its shell
/// both, adding a file to `dir`, the folder it shows, at each look, so that
/// it draws: on macOS a closed terminal reads as an end of file crossterm
/// never reports, and spyc learns of the close from the frame its terminal
/// refuses. On Linux its read fails first. The files only bring frames; the
/// exit is the wait's answer.
fn exit_drawing(a: &mut Spyc, pid: i32, dir: &Path) -> portable_pty::ExitStatus {
    let drawn = std::cell::Cell::new(0);
    let mut shell_gone = false;
    eventually(
        "spyc exits, its terminal closed",
        || {
            drawn.set(drawn.get() + 1);
            std::fs::write(dir.join(format!("drawn-{}.txt", drawn.get())), "x").unwrap();
            shell_gone = shell_gone || a.child.try_wait().unwrap().is_some();
            shell_gone && !alive(pid)
        },
        || format!("{} files added", drawn.get()),
    );
    a.exit()
}
