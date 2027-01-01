//! A terminal that closes in the moments when spyc isn't watching it as it
//! runs: as it starts, as it quits, as it hands its session over, or with
//! its keys read from `/dev/tty` (#2355, #2530, #2529). spyc ends each
//! time, never on a crash.

use super::closes::{Stopped, asks_to_close, deaf_home};
use super::detach_window::hold;
use super::terminal_close::cpu_time;
use super::*;

/// Its exit status is spyc's own, no panic's 101 and no signal's 128 and
/// over, and no crash is reported.
fn ended_without_a_crash(world: &World, a: &mut Spyc) {
    let status = a.exit();
    assert!(
        status.exit_code() != 101 && status.exit_code() < 128,
        "spyc crashed: {status:?}; {}",
        a.tail()
    );
    let reports: Vec<_> = std::fs::read_dir(world.state().join("spyc/crash"))
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| std::fs::read_to_string(e.path()))
        .collect();
    assert!(reports.is_empty(), "spyc reported a crash: {reports:?}");
}

/// A spyc with `tabs` tabs whose terminal closes while it stands at `point`,
/// reached once `keys` are typed; let go once `before` returns.
fn closed_at(
    point: &str,
    tabs: usize,
    keys: &[u8],
    before: impl FnOnce(i32),
) -> (World, Spyc, i32) {
    let (world, fifo) = World::pausing_spyc_at(point);
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
    let home = world.home("ha", tabs);
    let mut a = Spyc::start_closable(&world, spyc, (&home, &world.project("alpha")));
    a.wait_drawn("alpha-files.txt");
    let pid = a.spyc_pid();
    if tabs > 0 {
        running(&world, &[(pid, tabs)]);
    }
    a.type_keys(keys);
    let gate = hold(&fifo, &format!("spyc stands at {point}"));
    a.close_terminal();
    before(pid);
    drop(gate);
    eventually(
        "spyc ends, its terminal closed",
        || !alive(pid),
        || format!("spyc {pid} still runs"),
    );
    (world, a, pid)
}

/// #2530: `:q` has ended the loop as the terminal closes, and the input
/// reader is held in crossterm's reads of the end of file: spyc doesn't wait
/// for it.
#[test]
fn a_terminal_closed_just_as_spyc_quits_doesnt_hold_it() {
    let _turn = Turn::take();
    let (world, mut a, _) = closed_at("reader.stops", 0, b":q\r", |pid| {
        // The reader reads the end of file again and again: spyc uses the CPU.
        let first = cpu_time(pid);
        eventually(
            "the input reader meets the terminal's end",
            || cpu_time(pid) != first,
            || format!("CPU time {first}"),
        );
    });
    ended_without_a_crash(&world, &mut a);
}

/// #2529: the terminal closes once `^d` has let the session go and restored
/// it: what spyc says last has nowhere to go, and that is no crash.
#[test]
fn a_terminal_closed_just_after_a_detach_is_no_crash() {
    let _turn = Turn::take();
    let (world, mut a, _) = closed_at("detach.says", TABS, b"\x04\x04", |_| {});
    ended_without_a_crash(&world, &mut a);
}

/// Closed before a `^d` has put it back: the session is handed over all the
/// same, every tab's program running.
#[test]
fn a_terminal_closed_as_a_detach_puts_it_back_still_hands_the_session_over() {
    let _turn = Turn::take();
    let (world, fifo) = World::pausing_spyc_at("upgrade.left-loop");
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
    let home = world.home("ha", TABS);
    let mut a = Spyc::start_closable(&world, spyc, (&home, &world.project("alpha")));
    a.wait_drawn("alpha-files.txt");
    let pid = a.spyc_pid();
    let before = running(&world, &[(pid, TABS)]);
    a.type_keys(b"\x04\x04");
    let gate = hold(&fifo, "spyc has left its loop for the ^d");
    a.close_terminal();
    drop(gate);
    eventually(
        "spyc ends, its terminal closed",
        || !alive(pid),
        || format!("spyc {pid} still runs"),
    );
    ended_without_a_crash(&world, &mut a);
    let own = answered_pid(&world.sessions()[0], "program_pid");
    let jars: Vec<PathBuf> = before.jars.keys().cloned().collect();
    wait_owned(&world, &jars, own);
    nothing_lost(&world, &before, "a terminal closed mid ^d");
}

/// The same just after `:q`.
#[test]
fn a_terminal_closed_just_after_a_quit_is_no_crash() {
    let _turn = Turn::take();
    let (world, mut a, _) = closed_at("upgrade.left-loop", TABS, b":q\ry", |_| {});
    ended_without_a_crash(&world, &mut a);
}

/// #2530: spyc started with its standard input elsewhere reads its keys from
/// `/dev/tty`, and ends when that terminal closes with nothing to draw. Linux:
/// macOS can't watch `/dev/tty`.
#[cfg(target_os = "linux")]
#[test]
fn an_idle_spyc_reading_no_terminal_on_standard_input_ends_when_its_terminal_closes() {
    let _turn = Turn::take();
    let world = World::new();
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let script = world.root.join("no-input");
    let spyc = env!("CARGO_BIN_EXE_spyc");
    write_program(
        &script,
        format!("#!/bin/sh\nexec '{spyc}' \"$@\" < /dev/null\n"),
    )
    .unwrap();
    let home = world.home("ha", 0);
    let mut a = Spyc::start_closable(&world, &script, (&home, &world.project("alpha")));
    a.wait_drawn("alpha-files.txt");
    let pid = a.spyc_pid();
    a.close_terminal();
    eventually(
        "spyc ends, its terminal closed and nothing drawn",
        || !alive(pid),
        || format!("spyc {pid} still runs, CPU time {}", cpu_time(pid)),
    );
    ended_without_a_crash(&world, &mut a);
}

/// #2559: the terminal closes just after a tab did, its program deaf to the
/// ask to end: spyc still waits for that close, so the kill reaches the jar.
#[test]
fn a_terminal_closed_just_after_a_tab_leaves_that_tabs_program_to_end() {
    let _turn = Turn::take();
    let world = World::new();
    let home = deaf_home(&world, 1);
    let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
    let mut a = Spyc::start_closable(&world, spyc, (&home, &world.project("alpha")));
    a.wait_drawn("alpha-files.txt");
    let pid = a.spyc_pid();
    let before = running(&world, &[(pid, 1)]);
    let (jar, program) = before.jars.iter().next().unwrap();
    asks_to_close(1, |k| a.type_keys(k), || a.text());
    // The jar reads nothing until it runs on: the close lasts as long.
    let stopped = Stopped::stop(answered_pid(jar, "pid"));
    a.type_keys(b"y");
    eventually(
        "spyc has closed the tab",
        || squeezed(&a.text()).contains("lasttabclosed"),
        || a.tail(),
    );
    a.close_terminal();
    eventually(
        "spyc ends, its terminal closed",
        || !alive(pid),
        || format!("spyc {pid} still runs"),
    );
    drop(stopped);
    eventually(
        "the closed tab's program ends",
        || !alive(*program),
        || format!("{:?}", described(jar, "owner_left")),
    );
    ended_without_a_crash(&world, &mut a);
}

/// #2355: the terminal closes in spyc's first moments, before it reads a key:
/// nothing it does then reads the end of file again and again.
#[test]
fn a_terminal_closed_before_spyc_reads_a_key_ends_it() {
    let _turn = Turn::take();
    let (world, fifo) = World::pausing_spyc_at("app.new");
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
    let home = world.home("ha", 0);
    let mut a = Spyc::start_closable(&world, spyc, (&home, &world.project("alpha")));
    let gate = hold(&fifo, "spyc stands before it builds its app");
    let pid = a.spyc_pid();
    a.close_terminal();
    drop(gate);
    eventually(
        "spyc ends, its terminal closed as it started",
        || !alive(pid),
        || format!("spyc {pid} still runs, CPU time {}", cpu_time(pid)),
    );
    ended_without_a_crash(&world, &mut a);
}

/// #2268: spyc has put a closed terminal back as it found it, and its
/// standard error still goes to the run's log: at the closed terminal, any
/// thread's `eprintln!` would panic. Linux: the test reads `/proc`.
#[cfg(target_os = "linux")]
#[test]
fn a_closed_terminal_never_gets_standard_error_back() {
    let _turn = Turn::take();
    let (world, fifo) = World::pausing_spyc_at("terminal.restored");
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
    let home = world.home("ha", 0);
    let mut a = Spyc::start_closable(&world, spyc, (&home, &world.project("alpha")));
    a.wait_drawn("alpha-files.txt");
    let pid = a.spyc_pid();
    a.close_terminal();
    let gate = hold(&fifo, "spyc has restored its closed terminal");
    let stderr = std::fs::read_link(format!("/proc/{pid}/fd/2")).unwrap();
    drop(gate);
    assert!(
        stderr.starts_with(world.state().join("spyc/stderr")),
        "standard error went to {}",
        stderr.display()
    );
    ended_without_a_crash(&world, &mut a);
}
