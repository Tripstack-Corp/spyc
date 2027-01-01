//! A `^d` while a tab opened again waits for the jar its last program ran in to
//! go: it waits for that tab, and whatever comes meanwhile, every program runs
//! on, none twice, and none is left that no session names.

use super::super::screen::shown;
use super::*;

const DETACH_WAITS: &str = "detach(Escstops):waitingforthetab";
/// What a user who did something during the wait is told at its end.
const AT_WORK: &str = "you'reatwork,sospycstays";

/// A spyc with a program running in alpha, and kbeta closed and opened again: its
/// tab waits for its last jar, which stands at the gate. The keys are at a list.
fn one_waits(world: &World, spyc: &Path) -> (Spyc, Gate) {
    let home = world.home("ha", 1);
    let alpha = world.project("alpha");
    // The k is for `to_files`.
    world.project("kbeta");
    let a = Spyc::start(world, spyc, (&home, &alpha), &[], None);
    a.wait_drawn("alpha-files.txt");
    started(world, 1, &a);
    to_files(&a.seen, |keys| a.type_keys(keys));
    a.type_keys(b" n\x15../kbeta\r");
    started(world, 2, &a);
    let runs = || {
        let tabs = saved_tabs(world);
        tabs.len() == 2 && tabs.iter().all(|t| t["program_state"] == "running")
    };
    eventually("both are saved as running", runs, || a.tail());
    let fifo = world.pause_fifo();
    to_files(&a.seen, |keys| a.type_keys(keys));
    a.type_keys(b" x");
    shows("(1running)?", || squeezed(&a.text()));
    a.type_keys(b"y");
    let going = standing(&fifo);
    a.type_keys(b" j");
    shows("[2]kbeta", || squeezed(&a.text()));
    a.type_keys(b"2");
    shows(WAITS, || squeezed(&a.text()));
    to_files(&a.seen, |keys| a.type_keys(keys));
    (a, going)
}

fn plain() -> (World, Spyc, Gate) {
    let world = world_of_slow_jars();
    let (a, going) = one_waits(&world, Path::new(env!("CARGO_BIN_EXE_spyc")));
    (world, a, going)
}

/// `keys` typed, spyc then says `what`.
fn says(a: &Spyc, keys: &[u8], what: &str) {
    let from = a.seen.lock().unwrap().len();
    a.type_keys(keys);
    shows(what, || drawn_since(&a.seen, from));
}

/// `n` starts in all and `runs` programs running, now and two seconds on.
fn stands(world: &World, n: usize, runs: usize, said: impl Fn() -> String) {
    let now = || (world.starts().len(), running_programs(world).len());
    eventually(
        &format!("{n} starts, {runs} running"),
        || now() == (n, runs),
        || format!("{:?}\n{}", now(), said()),
    );
    std::thread::sleep(Duration::from_secs(2));
    assert_eq!(now(), (n, runs), "{}", said());
}

/// The session's own jar has its spyc, which has every program.
fn attached(world: &World, n: usize, runs: usize, a: &Spyc) -> Terminal {
    eventually(
        "the session's own jar runs its spyc",
        || world.sessions().len() == 1 && pid_of(&world.sessions()[0], "program_pid").is_some(),
        || a.tail(),
    );
    let socket = world.sessions().remove(0);
    let own = answered_pid(&socket, "program_pid");
    let terminal = Terminal::attach(world, &socket);
    let owned = || {
        let jars = world.jars();
        jars.len() == runs && jars.iter().all(|s| pid_of(s, "owner_pid") == Some(own))
    };
    eventually("its spyc has every jar", owned, || {
        squeezed(&terminal.text())
    });
    stands(world, n, runs, || squeezed(&terminal.text()));
    terminal
}

fn left_with_every_program(world: &World, mut a: Spyc, n: usize, runs: usize) {
    assert!(a.exit().success(), "the ^d failed: {}", a.tail());
    let _terminal = attached(world, n, runs, &a);
    no_check_fired(world, "after the ^d");
}

#[test]
fn a_detach_goes_once_the_last_jar_has() {
    let _turn = Turn::take();
    let (world, a, going) = plain();
    says(&a, b"\x04\x04", DETACH_WAITS);
    assert_eq!(world.starts().len(), 2, "started beside its last jar");
    drop(going);
    left_with_every_program(&world, a, 3, 2);
}

/// `spyc attach -d` as the tab waits is told no, with and without a `^d` on.
/// Once the jar has gone it has the session.
#[test]
fn another_terminal_is_told_no_until_the_last_jar_has_gone() {
    let _turn = Turn::take();
    for detaches in [false, true] {
        let (world, mut a, going) = plain();
        let name = session_name(&world);
        if detaches {
            says(&a, b"\x04\x04", DETACH_WAITS);
        }
        let take = |home: &str| {
            let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
            let home = world.home(home, 0);
            Spyc::start(
                &world,
                spyc,
                (&home, &world.root),
                &["attach", "-d", &name],
                None,
            )
        };
        let mut b = take("hb");
        assert!(!b.exit().success(), "it has it: {}", b.tail());
        assert!(a.child.try_wait().unwrap().is_none(), "{}", a.tail());
        assert_eq!(world.starts().len(), 2, "started beside its last jar");
        drop(going);
        if !detaches {
            stands(&world, 3, 2, || a.tail());
            let b = take("hc");
            shows("files.txt", || squeezed(&b.text()));
            a.exit();
            stands(&world, 3, 2, || b.tail());
            continue;
        }
        left_with_every_program(&world, a, 3, 2);
    }
}

/// An `:upgrade` typed as the `^d` waits: one of them goes, or neither, and the
/// tab starts once.
#[test]
fn an_upgrade_as_a_detach_waits_for_a_last_jar_starts_it_once() {
    let _turn = Turn::take();
    let world = world_of_slow_jars();
    let installed = copied_to(&world, "bin");
    let (a, going) = one_waits(&world, &installed);
    newer_install(&installed);
    says(&a, b"\x04\x04", DETACH_WAITS);
    a.type_keys(b":upgrade\r");
    std::thread::sleep(Duration::from_secs(1));
    assert_eq!(world.starts().len(), 2, "started beside its last jar");
    drop(going);
    stands(&world, 3, 2, || a.tail());
    let _terminal = attached(&world, 3, 2, &a);
    no_check_fired(&world, "after the upgrade");
}

/// `:q` in the session's own jar, and its `y`. Its programs ended, `n` starts were
/// all there were.
fn quits_after(world: &World, terminal: &Terminal, n: usize) {
    to_files(&terminal.seen, |keys| terminal.type_keys(keys));
    terminal.type_keys(b":q\r");
    shows("quitanyway?", || on_screen(&terminal.text()));
    terminal.type_keys(b"y");
    eventually(
        "the session ends, every program with it",
        || world.sessions().is_empty() && running_programs(world).is_empty(),
        || on_screen(&terminal.text()),
    );
    assert_eq!(world.starts().len(), n, "{:?}", world.starts());
    no_check_fired(world, "after the quit");
}

/// What a terminal sent `text` shows, words run together: what is drawn over other
/// words is whole only there.
fn on_screen(text: &str) -> String {
    squeezed(&shown(text, (30, 120)))
}

/// `^d` then goes: the spyc of the session's own jar has the `runs` programs that run,
/// and its quit leaves no more than `n` starts in all.
fn then_leaves(world: &World, mut a: Spyc, n: usize, runs: usize) {
    to_files(&a.seen, |keys| a.type_keys(keys));
    a.type_keys(b"\x04\x04");
    assert!(a.exit().success(), "the ^d failed: {}", a.tail());
    eventually(
        "the session's own jar runs its spyc",
        || world.sessions().len() == 1 && pid_of(&world.sessions()[0], "program_pid").is_some(),
        || a.tail(),
    );
    let socket = world.sessions().remove(0);
    let own = answered_pid(&socket, "program_pid");
    let terminal = Terminal::attach(world, &socket);
    let owned = || {
        let jars = world.jars();
        jars.len() == runs && jars.iter().all(|s| pid_of(s, "owner_pid") == Some(own))
    };
    eventually("its spyc has every jar", owned, || {
        on_screen(&terminal.text())
    });
    assert_eq!(running_programs(world).len(), runs);
    quits_after(world, &terminal, n);
}

/// The waiting tab closed as a `^d` waits for it: spyc stays, its user at work, and
/// what the tab was to run never starts, its last jar gone or not.
#[test]
fn a_tab_closed_as_a_detach_waits_for_its_last_jar_starts_nothing() {
    let _turn = Turn::take();
    let (world, a, going) = plain();
    says(&a, b"\x04\x04", DETACH_WAITS);
    a.type_keys(b"\x01x");
    shows("closerunningtab'sh'?[y/N]", || on_screen(&a.text()));
    a.type_keys(b"y");
    shows(AT_WORK, || on_screen(&a.text()));
    drop(going);
    then_leaves(&world, a, 2, 1);
}

/// A `^d` that waits for a last jar, stopped with `Esc` or worked through: spyc
/// stays once that jar has gone, and the tab starts once.
#[test]
fn a_detach_stopped_or_worked_through_leaves_the_tab_to_start_once() {
    let _turn = Turn::take();
    for (keys, taken, stays) in [
        (&b"\x1b"[..], "stoppedwaiting;spycstays", None),
        (b"jjk", "^dasksagain", Some(AT_WORK)),
        (b"\x01R", LEFT_TO_IT, Some(AT_WORK)),
    ] {
        let (world, mut a, going) = plain();
        says(&a, b"\x04\x04", DETACH_WAITS);
        a.type_keys(keys);
        shows(taken, || on_screen(&a.text()));
        drop(going);
        started(&world, 3, &a);
        if let Some(stays) = stays {
            shows(stays, || on_screen(&a.text()));
        }
        let landed = || {
            let tabs = saved_tabs(&world);
            tabs.len() == 2 && tabs.iter().all(|t| t["program_state"] == "running")
        };
        eventually("both are saved as running", landed, || a.tail());
        assert!(a.child.try_wait().unwrap().is_none(), "{keys:?}: it left");
        then_leaves(&world, a, 3, 2);
    }
}
