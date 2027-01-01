//! #2610: a tab's program has the window's size as it is now, never one the
//! window had. A change while `$` or the editor has the terminal goes to that
//! program alone, and the input reader hears its bell as a window's change.

use super::subshell::{PROMPT, drawn_after, shown_since};
use super::*;

/// Every width a tab's program was given, up to `last`, as the log of its jar
/// at `socket` has them: a width given twice running is there once.
fn widths_until(world: &World, socket: &Path, last: u16, a: &Spyc) -> Vec<u16> {
    let token = (world.state().join("spyc/jar-tokens")).join(socket.file_stem().unwrap());
    let token = spyc_jar::client::read_token_file(&token).unwrap();
    let (mut jar, _) = connect_jar(socket, Role::Reader, &token);
    jar.send(&Msg::Replay { from: 0 }).unwrap();
    let mut given: Vec<u16> = Vec::new();
    let mut patience = patience::Patience::new("the tab's program is given the window's width");
    while given.last() != Some(&last) {
        if let Some(Msg::Resized { cols, .. }) = jar.recv(READ_POLL).unwrap() {
            given.push(cols);
            given.dedup();
        }
        patience.tick(|| format!("wanted {last}, given {given:?}; {}", a.tail()));
    }
    given
}

/// A spyc with `tabs` tabs, whose `$` prompts with [`PROMPT`].
fn started(tabs: usize) -> (World, Spyc) {
    let world = World::new();
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
    let (home, alpha) = (world.home("ha", tabs), world.project("alpha"));
    let vars = [("PS1", PROMPT), ("ENV", "")];
    let a = Spyc::start_with(&world, spyc, (&home, &alpha), &[], &vars);
    a.wait_drawn("alpha-files.txt");
    running(&world, &[(a.pid(), tabs)]);
    (world, a)
}

/// A visit to `$`, the window made `cols` wide during it.
fn visit(a: &Spyc, cols: u16) {
    let from = a.seen.lock().unwrap().len();
    a.type_keys(b"$");
    eventually(
        "the subshell prompts",
        || shown_since(a, from).contains(PROMPT),
        || a.tail(),
    );
    a.resize(30, cols);
    a.type_keys(b"echo left-$((6*7)); exit\r");
    drawn_after(a, from, "left-42");
}

/// The window made narrower during each of two visits to `$`: its tab's
/// program is given each width once, and none again that the window has left.
#[test]
fn a_window_resized_in_two_visits_to_a_subshell_never_goes_back_a_size() {
    let _turn = Turn::take();
    let (world, a) = started(1);
    let jar = world.jars().remove(0);
    for cols in [110, 100] {
        visit(&a, cols);
        widths_until(&world, &jar, cols, &a);
    }
    // A last change, handled after everything the visits left the loop.
    a.resize(30, 90);
    assert_eq!(
        widths_until(&world, &jar, 90, &a),
        [120, 110, 100, 90],
        "a size the window no longer had"
    );
}

/// A tab out of view is given the new width too: drawing resizes only the one
/// in view.
#[test]
fn a_window_resized_during_a_visit_to_a_subshell_reaches_every_tab() {
    let _turn = Turn::take();
    let (world, a) = started(2);
    visit(&a, 110);
    for jar in world.jars() {
        assert_eq!(widths_until(&world, &jar, 110, &a), [120, 110]);
    }
}

/// Set, [`becomes_a_spyc_that_blocks_window_changes`] runs this spyc.
const BLOCKED: &str = "SPYC_TEST_BLOCKED_SPYC";

/// Run by [`started_blocked`]: a process's blocked signals stay blocked in
/// what it becomes.
#[test]
#[ignore = "run by started_blocked"]
fn becomes_a_spyc_that_blocks_window_changes() {
    use nix::sys::signal::{SigSet, SigmaskHow, Signal, pthread_sigmask};
    use std::os::unix::process::CommandExt;
    let Some(spyc) = std::env::var_os(BLOCKED) else {
        return;
    };
    let mut change = SigSet::empty();
    change.add(Signal::SIGWINCH);
    pthread_sigmask(SigmaskHow::SIG_BLOCK, Some(&change), None).unwrap();
    panic!("no spyc: {}", std::process::Command::new(spyc).exec());
}

/// A spyc with one tab, started with `SIGWINCH` blocked.
fn started_blocked(world: &World) -> Spyc {
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let a = Spyc::start_with(
        world,
        &std::env::current_exe().unwrap(),
        (&world.home("ha", 1), &world.project("alpha")),
        &[
            "--exact",
            "window_changed::becomes_a_spyc_that_blocks_window_changes",
            "--ignored",
            "--nocapture",
        ],
        &[(BLOCKED, env!("CARGO_BIN_EXE_spyc"))],
    );
    a.wait_drawn("alpha-files.txt");
    running(world, &[(a.pid(), 1)]);
    // Its input reader looks at the terminal by itself for 10 s, for a late
    // answer to spyc's questions. A rest too short for a slow machine misses
    // the fault, and fails nothing.
    std::thread::sleep(Duration::from_secs(12));
    #[cfg(target_os = "linux")]
    {
        let status = std::fs::read_to_string(format!("/proc/{}/status", a.pid())).unwrap();
        let set = status.lines().find_map(|l| l.strip_prefix("SigBlk:"));
        let set = u64::from_str_radix(set.unwrap().trim(), 16).unwrap();
        assert_ne!(set & (1 << (libc::SIGWINCH - 1)), 0, "premise: it blocks");
    }
    a
}

/// `^d` ends it with no other key typed, its input reader waiting for one by
/// the time it is told to stop.
#[test]
fn a_detach_ends_a_spyc_started_with_window_changes_blocked() {
    let _turn = Turn::take();
    let (world, stops) = World::pausing_spyc_at("reader.stops");
    let mut a = started_blocked(&world);
    a.type_keys(b"\x04\x04");
    let gate = detach_window::hold(&stops, "spyc is about to stop its input reader");
    // It looks again 10 ms after a key.
    std::thread::sleep(Duration::from_millis(500));
    drop(gate);
    assert!(a.exit().success(), "the ^d failed: {}", a.tail());
}

/// Its window's change reaches its tab's program with no key typed.
#[test]
fn a_spyc_started_with_window_changes_blocked_hears_them() {
    let _turn = Turn::take();
    let world = World::new();
    let a = started_blocked(&world);
    a.resize(30, 110);
    assert_eq!(widths_until(&world, &world.jars()[0], 110, &a), [120, 110]);
}
