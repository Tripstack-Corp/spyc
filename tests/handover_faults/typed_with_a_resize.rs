//! #2574: a key typed as the window changes size. crossterm takes the change
//! first and forgets that the terminal had input too, so the key waited in the
//! terminal until another was typed. Linux: the test reads `/proc`.

use super::detach_window::hold;
use super::*;

/// The point the input reader stands at before it looks for input.
const LOOKS: &str = "input.looks";

/// Whether `SIGWINCH` waits for `pid` to take it.
fn window_change_waits(pid: i32) -> bool {
    let status = std::fs::read_to_string(format!("/proc/{pid}/status")).unwrap();
    let mask = |name: &str| {
        let set = status.lines().find_map(|l| l.strip_prefix(name)).unwrap();
        u64::from_str_radix(set.trim(), 16).unwrap()
    };
    (mask("SigPnd:") | mask("ShdPnd:")) & (1 << (libc::SIGWINCH - 1)) != 0
}

/// Hold spyc's input reader before its next look, which the window's change
/// brings: an idle reader looks only once something comes (#2610).
fn hold_the_reader(a: &Spyc, looks: &Path) -> Gate {
    use rustix::process::{Pid, Signal, kill_process};
    make_fifo(looks);
    kill_process(Pid::from_raw(a.pid()).unwrap(), Signal::WINCH).unwrap();
    hold(looks, "the input reader stands before its look")
}

/// How often the input reader's thread has waited.
fn reader_waits(pid: i32) -> u64 {
    std::fs::read_dir(format!("/proc/{pid}/task"))
        .unwrap()
        .map(|task| task.unwrap().path())
        .filter(|task| {
            std::fs::read_to_string(task.join("comm")).is_ok_and(|n| n.trim() == "spyc-input-read")
        })
        .map(|task| {
            let status = std::fs::read_to_string(task.join("status")).unwrap();
            let waits = (status.lines()).find_map(|l| l.strip_prefix("voluntary_ctxt_switches:"));
            waits.unwrap().trim().parse::<u64>().unwrap()
        })
        .sum()
}

/// #2610: the input reader looked at its terminal 100 times a second. Eight
/// keys over two seconds are a few waits each; a slow machine makes no more.
#[test]
fn an_idle_input_reader_wakes_for_keys_alone() {
    let _turn = Turn::take();
    let world = World::new();
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
    let home = world.home("ha", 0);
    let mut a = Spyc::start(&world, spyc, (&home, &world.project("alpha")), &[], None);
    a.wait_drawn("alpha-files.txt");
    let before = reader_waits(a.pid());
    assert_ne!(before, 0, "found no input reader");
    for _key in 0..8 {
        std::thread::sleep(Duration::from_millis(250));
        a.type_keys(b"j");
    }
    let waits = reader_waits(a.pid()) - before;
    assert!(waits <= 64, "{waits} waits for 8 keys");
    a.type_keys(b":q\r");
    assert!(a.exit().success(), "the quit failed: {}", a.tail());
}

/// The window changes size and `:q` is typed before the input reader looks
/// again, so it finds both at once: spyc quits with no other key typed.
#[test]
fn a_quit_typed_as_the_window_changes_size_is_read_with_no_other_key() {
    let _turn = Turn::take();
    let (world, looks) = World::pausing_spyc_later(LOOKS);
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
    let home = world.home("ha", 0);
    let mut a = Spyc::start(&world, spyc, (&home, &world.project("alpha")), &[], None);
    a.wait_drawn("alpha-files.txt");
    let gate = hold_the_reader(&a, &looks);
    a.resize(31, 121);
    eventually(
        "spyc takes the window's change",
        || !window_change_waits(a.pid()),
        String::new,
    );
    a.type_keys(b":q\r");
    drop(gate);
    assert!(a.exit().success(), "the quit failed: {}", a.tail());
}

/// More than crossterm reads at a time, typed before the input reader looks
/// again: `:q` at its end quits with no other key typed.
#[test]
fn a_quit_at_the_end_of_a_long_burst_is_read_with_no_other_key() {
    let _turn = Turn::take();
    let (world, looks) = World::pausing_spyc_later(LOOKS);
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
    let home = world.home("ha", 0);
    let mut a = Spyc::start(&world, spyc, (&home, &world.project("alpha")), &[], None);
    a.wait_drawn("alpha-files.txt");
    let gate = hold_the_reader(&a, &looks);
    let mut keys = vec![b'j'; 1100];
    keys.extend(b":q\r");
    a.type_keys(&keys);
    drop(gate);
    assert!(a.exit().success(), "the quit failed: {}", a.tail());
}
