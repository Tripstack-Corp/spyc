//! #2574: a key typed as the window changes size. crossterm takes the change
//! first and forgets that the terminal had input too, so the key would
//! wait in the terminal until another is typed. The input reader's bell is such
//! a change too (#2610).

use super::detach_window::hold;
use super::subshell::{PROMPT, shown_since};
use super::*;

/// The point the input reader stands at before it looks for input.
const LOOKS: &str = "input.looks";
/// The input reader told to leave the terminal be, and not yet rung.
const PARKS: &str = "input.parks";

/// Whether `SIGWINCH` waits for `pid` to take it.
#[cfg(target_os = "linux")]
fn window_change_waits(pid: i32) -> bool {
    let status = std::fs::read_to_string(format!("/proc/{pid}/status")).unwrap();
    let mask = |name: &str| {
        let set = status.lines().find_map(|l| l.strip_prefix(name)).unwrap();
        u64::from_str_radix(set.trim(), 16).unwrap()
    };
    (mask("SigPnd:") | mask("ShdPnd:")) & (1 << (libc::SIGWINCH - 1)) != 0
}

/// Until spyc has taken the window's change it was sent. macOS doesn't say, so
/// a rest: one too short misses the fault, and fails nothing.
fn window_change_taken(pid: i32) {
    #[cfg(target_os = "linux")]
    eventually(
        "spyc takes the window's change",
        || !window_change_waits(pid),
        String::new,
    );
    #[cfg(not(target_os = "linux"))]
    let _ = pid;
    std::thread::sleep(Duration::from_millis(300));
}

/// Tell spyc of a change of its window, as its bell does.
fn ring(a: &Spyc) {
    use rustix::process::{Pid, Signal, kill_process};
    kill_process(Pid::from_raw(a.pid()).unwrap(), Signal::WINCH).unwrap();
}

/// Type `keys`, and give them the time to reach the terminal: too short a
/// rest misses the fault, and fails nothing.
fn typed(a: &Spyc, keys: &[u8]) {
    a.type_keys(keys);
    std::thread::sleep(Duration::from_millis(300));
}

/// Hold spyc's input reader before its next look, which the window's change
/// brings: an idle reader looks only once something comes (#2610).
fn hold_the_reader(a: &Spyc, looks: &Path) -> Gate {
    make_fifo(looks);
    ring(a);
    hold(looks, "the input reader stands before its look")
}

/// How often the input reader's thread has waited.
#[cfg(target_os = "linux")]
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

/// #2610: the input reader doesn't look at its terminal on a clock. Eight
/// keys over two seconds are a few waits each; a slow machine makes no more.
#[cfg(target_os = "linux")]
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
    window_change_taken(a.pid());
    typed(&a, b":q\r");
    drop(gate);
    assert!(a.exit().success(), "the quit failed: {}", a.tail());
}

/// A ring that came once the input reader had parked for `$`, before the
/// terminal was handed over, and `:q` typed as the subshell ended: the reader's
/// first look finds both, and spyc quits with no other key typed.
#[test]
fn a_quit_typed_ahead_beside_a_ring_left_from_before_a_subshell_is_read() {
    let _turn = Turn::take();
    let (world, points) = World::pausing_spyc_later(&[PARKS, LOOKS].join(","));
    let [parks, looks] = [PARKS, LOOKS].map(|point| points.with_file_name(point));
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
    let (home, alpha) = (world.home("ha", 0), world.project("alpha"));
    let vars = [("PS1", PROMPT), ("ENV", "")];
    let mut a = Spyc::start_with(&world, spyc, (&home, &alpha), &[], &vars);
    a.wait_drawn("alpha-files.txt");
    let from = a.seen.lock().unwrap().len();
    make_fifo(&parks);
    a.type_keys(b"$");
    let gate = hold(&parks, "spyc has told its input reader to park");
    // The first has the reader park; the second is left for its next look.
    for _ring in 0..2 {
        ring(&a);
        window_change_taken(a.pid());
    }
    drop(gate);
    eventually(
        "the subshell prompts",
        || shown_since(&a, from).contains(PROMPT),
        || a.tail(),
    );
    make_fifo(&looks);
    a.type_keys(b"exit\r");
    let gate = hold(&looks, "the input reader stands before its first look");
    typed(&a, b":q\r");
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
    // macOS's terminal holds 1,022 bytes unread and has its writer wait for
    // the rest, so the reader is let go on beside the typing. A rest too short
    // misses the fault, and fails nothing.
    let lets_go = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(300));
        drop(gate);
    });
    a.type_keys(&keys);
    lets_go.join().unwrap();
    assert!(a.exit().success(), "the quit failed: {}", a.tail());
}
