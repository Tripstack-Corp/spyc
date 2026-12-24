//! #2556: spyc's end as a crash (its terminal closed, a panic) while a tab's
//! or a capture's start, or a take-back, is under way. A start stands on its
//! worker at a pause point (`tab.jar-started`, `capture.jar-started`,
//! `jar-spawned`, `restart.before-kill`) while spyc's loop ends, and goes on
//! once the `App` has gone (`app.gone`) or before the loop's end is acted on
//! (`upgrade.left-loop`), so that what it does then, or what dropping it
//! does, shows. No program that ran is ended, and one just started runs on.

use rustix::process::{Pid, Signal, kill_process};

use super::panics::{F12, restart_tab};
use super::*;

const APP_GONE: &str = "app.gone";
const LEFT_LOOP: &str = "upgrade.left-loop";
const TAB_STARTED: &str = "tab.jar-started";
const CAPTURE_STARTED: &str = "capture.jar-started";
const JAR_SPAWNED: &str = "jar-spawned";
const BEFORE_KILL: &str = "restart.before-kill";

/// How long spyc is held once a start it dropped was let go. It bounds only
/// how surely a wrong build is caught: a Kill it queued has gone out by then.
/// A right one passes however long this is.
const TO_TELL_ITS_JAR: Duration = Duration::from_millis(500);

/// A world whose spycs stop at each of these tests' points once its FIFO is
/// made ([`stop_at`]).
fn world() -> World {
    let mut world = World::new();
    std::fs::create_dir(world.root.join("sp")).unwrap();
    let points = [
        APP_GONE,
        LEFT_LOOP,
        TAB_STARTED,
        CAPTURE_STARTED,
        JAR_SPAWNED,
        BEFORE_KILL,
    ];
    world.spyc_pausing = Some(points.join(","));
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    // macOS scans a new executable on its first run: not inside the waits.
    let _ = std::process::Command::new(env!("CARGO_BIN_EXE_spyc"))
        .arg("--version")
        .fork_output();
    world
}

/// From now, the next spyc to reach `point` stops there.
fn stop_at(world: &World, point: &str) -> PathBuf {
    let fifo = world.root.join("sp").join(point);
    let made = std::process::Command::new(crate::fork_lock::tool("mkfifo"))
        .arg(&fifo)
        .fork_status()
        .unwrap();
    assert!(made.success(), "mkfifo {}", fifo.display());
    fifo
}

/// The gate that holds the spyc of `a` at `fifo`'s point, once it stands
/// there.
fn stands(a: &Spyc, fifo: &Path) -> Gate {
    let mut held = None;
    eventually(
        &format!("spyc stands at {}", fifo.display()),
        || {
            held = held.take().or_else(|| opened_to_write(fifo));
            held.is_some()
        },
        || a.tail(),
    );
    held.expect("the point's gate")
}

/// A closable spyc running [`TABS`] tabs in project `alpha`, to go as `goes`
/// says.
fn closable(world: &World, goes: Goes) -> Spyc {
    let a = Spyc::spawn(
        world,
        Path::new(env!("CARGO_BIN_EXE_spyc")),
        (&world.home("ha", TABS), &world.project("alpha")),
        &[],
        goes.vars(),
        true,
    );
    a.wait_drawn("alpha-files.txt");
    a
}

/// How spyc goes while the start stands.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Goes {
    /// Its terminal closed, the `SIGHUP` held back: the start goes on once
    /// the `App` has gone.
    Closed,
    /// The same, the start landing on a loop that has ended, never drained.
    ClosedThenLanded,
    /// The `SIGHUP` a closed terminal sends.
    HungUp,
    /// A panic on its UI thread (`tui.command`).
    Panicked,
    /// A panic on its input reader (`tui.input`).
    ReaderPanicked,
}

impl Goes {
    /// What spyc is started with, to go so.
    const fn vars(self) -> &'static [(&'static str, &'static str)] {
        match self {
            Self::Panicked => &[("SPYC_PANIC_AT", "tui.command")],
            Self::ReaderPanicked => &[("SPYC_PANIC_AT", "tui.input")],
            _ => &[],
        }
    }

    /// Have `a` go so, but for a hangup.
    fn go(self, a: &mut Spyc) {
        match self {
            Self::Panicked => a.type_keys(b":panic-here\r"),
            Self::ReaderPanicked => a.type_keys(F12),
            _ => a.close_terminal(),
        }
    }
}

/// End `a` as `goes` says while a start stands at `start`, let that go on,
/// and see spyc's process out and every jar in `jars` hear it go.
fn goes_while(world: &World, a: &mut Spyc, start: Gate, goes: Goes, jars: &[PathBuf]) {
    let pid = a.spyc_pid();
    if goes == Goes::HungUp {
        kill_process(Pid::from_raw(pid).unwrap(), Signal::HUP).unwrap();
        eventually("spyc ends on its SIGHUP", || !alive(pid), || a.tail());
        drop(start);
    } else {
        let left = (goes == Goes::ClosedThenLanded).then(|| stop_at(world, LEFT_LOOP));
        let gone = stop_at(world, APP_GONE);
        goes.go(a);
        let start = if let Some(left) = left {
            let at_end = stands(a, &left);
            drop(start);
            std::thread::sleep(TO_TELL_ITS_JAR);
            drop(at_end);
            None
        } else {
            Some(start)
        };
        let gone = stands(a, &gone);
        drop(start);
        std::thread::sleep(TO_TELL_ITS_JAR);
        drop(gone);
        eventually("spyc ends", || !alive(pid), || a.tail());
    }
    for point in std::fs::read_dir(world.root.join("sp")).unwrap() {
        std::fs::remove_file(point.unwrap().path()).unwrap();
    }
    eventually(
        "every jar hears its spyc go",
        || jars.iter().all(|s| answered_owner(s).is_none()),
        || format!("jars {jars:?}"),
    );
}

/// What spyc `pid` noted as its terminal closed, `held` starts under way.
fn noted_its_end(world: &World, pid: i32, held: usize) {
    let noted = noted_by(world, pid);
    let said = noted
        .iter()
        .find(|l| l.contains("the terminal closed"))
        .unwrap_or_else(|| panic!("no end noted: {noted:?}"));
    if held == 0 {
        assert!(said.contains("every tab runs on in its jar"), "{said}");
    } else {
        assert!(
            !said.contains("every tab runs on")
                && said.contains(&format!("{held} still starting or being taken back")),
            "a start under way is said to run: {said}"
        );
    }
}

/// A closable `spyc -r` that has picked the session `name`, to go as `goes`
/// says.
fn restoring(world: &World, name: &str, goes: Goes) -> Spyc {
    let b = Spyc::spawn(
        world,
        Path::new(env!("CARGO_BIN_EXE_spyc")),
        (&world.home("hb", 0), &world.root),
        &["-r"],
        goes.vars(),
        true,
    );
    let mut number = None;
    eventually(
        "the -r picker lists the session",
        || {
            number = picker_number(&b.text(), name);
            number.is_some()
        },
        || b.tail(),
    );
    b.type_keys(&[number.unwrap()]);
    b
}

/// `spyc -r` with a tab's jar taken back and its pane not yet on the loop, as
/// spyc `goes`: every tab's program runs on, and the next `spyc -r` takes
/// each back.
fn a_restore_loses_nothing_as_it(goes: Goes) {
    let _turn = Turn::take();
    let world = world();
    let (mut a, before) = super::panics::plain_with(&world, false, &[]);
    kill_process(Pid::from_raw(a.pid()).unwrap(), Signal::KILL).unwrap();
    let _ = a.exit();
    let jars: Vec<PathBuf> = before.jars.keys().cloned().collect();
    let name = world.saved().pop().expect("the session").name;
    let landing = stop_at(&world, TAB_STARTED);
    let mut b = restoring(&world, &name, goes);
    let held = stands(&b, &landing);
    let pid = b.spyc_pid();
    wait_owned(&world, &jars, pid);
    goes_while(&world, &mut b, held, goes, &jars);
    nothing_lost(
        &world,
        &before,
        "a spyc -r that ended as it took the tabs back",
    );
    if matches!(goes, Goes::Closed | Goes::ClosedThenLanded) {
        noted_its_end(&world, pid, usize::from(goes == Goes::Closed));
    }
    let _back = bring_back(&world, &before, Back::Restore);
    nothing_lost(&world, &before, "back after a restore cut short");
}

#[test]
fn a_restore_loses_nothing_as_its_terminal_closes() {
    a_restore_loses_nothing_as_it(Goes::Closed);
}

#[test]
fn a_restore_loses_nothing_that_lands_after_its_terminal_closed() {
    a_restore_loses_nothing_as_it(Goes::ClosedThenLanded);
}

#[test]
fn a_restore_loses_nothing_as_it_is_hung_up() {
    a_restore_loses_nothing_as_it(Goes::HungUp);
}

#[test]
fn a_restore_loses_nothing_as_spyc_panics() {
    a_restore_loses_nothing_as_it(Goes::Panicked);
}

#[test]
fn a_restore_loses_nothing_as_the_input_reader_panics() {
    a_restore_loses_nothing_as_it(Goes::ReaderPanicked);
}

/// Every program a world's tabs started and the jar that holds it.
fn every_program(world: &World) -> Before {
    let jars = world
        .jars()
        .into_iter()
        .map(|s| {
            let program = answered_pid(&s, "program_pid");
            (s, program)
        })
        .collect();
    let mut starts = world.starts();
    starts.sort();
    Before {
        jars,
        starts,
        owners: Vec::new(),
    }
}

/// A first start, its program running and its pane not yet on the loop, as
/// spyc `goes`: the program runs on, and `spyc -r` takes it back.
fn a_first_start_is_kept_as_it(goes: Goes) {
    let _turn = Turn::take();
    let world = world();
    let landing = stop_at(&world, TAB_STARTED);
    let mut a = closable(&world, goes);
    let held = stands(&a, &landing);
    let pid = a.spyc_pid();
    eventually(
        "every tab's program runs in a jar spyc owns, and a save lists each",
        || {
            let jars = world.jars();
            world.starts().len() == TABS
                && jars.len() == TABS
                && jars.iter().all(|s| pid_of(s, "owner_pid") == Some(pid))
                && (world.saved().iter()).any(|m| jars.iter().all(|j| m.jars.contains(j)))
        },
        || format!("jars {:?}, saved {:?}", world.jars(), world.saved()),
    );
    let before = every_program(&world);
    let jars: Vec<PathBuf> = before.jars.keys().cloned().collect();
    goes_while(&world, &mut a, held, goes, &jars);
    nothing_lost(&world, &before, "a spyc that ended as a tab started");
    let _back = bring_back(&world, &before, Back::Restore);
    nothing_lost(&world, &before, "back after a start cut short");
}

#[test]
fn a_first_start_is_kept_as_the_terminal_closes() {
    a_first_start_is_kept_as_it(Goes::Closed);
}

#[test]
fn a_first_start_is_kept_that_lands_after_the_terminal_closed() {
    a_first_start_is_kept_as_it(Goes::ClosedThenLanded);
}

#[test]
fn a_first_start_is_kept_as_spyc_is_hung_up() {
    a_first_start_is_kept_as_it(Goes::HungUp);
}

#[test]
fn a_first_start_is_kept_as_spyc_panics() {
    a_first_start_is_kept_as_it(Goes::Panicked);
}

/// spyc `goes` with a tab's jar running and not yet asked for its program:
/// that jar is told nothing, so nothing is started, and the other tab runs
/// on. The next `spyc -r` starts that program, once.
fn a_jar_not_yet_asked_is_left_to_itself_as_it(goes: Goes) {
    let _turn = Turn::take();
    let world = world();
    let spawned = stop_at(&world, JAR_SPAWNED);
    let mut a = closable(&world, goes);
    let held = stands(&a, &spawned);
    let pid = a.spyc_pid();
    eventually(
        "the other tab's program runs in a jar spyc owns, this one's jar runs, and both \
         tabs are saved",
        || {
            world.starts().len() == TABS - 1
                && world.jars().len() == TABS
                && world.saved().iter().any(|m| m.held == TABS)
                && (world.jars().iter())
                    .filter(|s| pid_of(s, "owner_pid") == Some(pid))
                    .count()
                    == TABS - 1
        },
        || format!("jars {:?}, starts {:?}", world.jars(), world.starts()),
    );
    let jars: Vec<i32> = (world.jars().iter())
        .map(|s| answered_pid(s, "pid"))
        .collect();
    let gone = stop_at(&world, APP_GONE);
    goes.go(&mut a);
    let gone = stands(&a, &gone);
    drop(held);
    std::thread::sleep(TO_TELL_ITS_JAR);
    assert!(
        jars.iter().all(|p| alive(*p)),
        "a jar was ended as spyc's loop was"
    );
    drop(gone);
    eventually("spyc ends", || !alive(pid), || a.tail());
    for point in [APP_GONE, JAR_SPAWNED] {
        std::fs::remove_file(world.root.join("sp").join(point)).unwrap();
    }
    if goes == Goes::Closed {
        noted_its_end(&world, pid, 1);
    }
    let ran = world.starts();
    assert_eq!(ran.len(), TABS - 1, "a start left at the end went on");
    assert!(
        ran.iter().all(|(p, _)| alive(*p)),
        "a program that ran was ended: {ran:?}"
    );
    let name = world.saved().pop().expect("the session").name;
    let b = restoring(&world, &name, Goes::Closed);
    let owner = b.spyc_pid();
    eventually(
        "the -r spyc runs every tab's program",
        || {
            let owned = |s: &PathBuf| pid_of(s, "owner_pid") == Some(owner);
            world.starts().len() >= TABS && world.jars().iter().filter(|s| owned(s)).count() == TABS
        },
        || b.tail(),
    );
    let starts = world.starts();
    assert!(
        starts.len() == TABS && starts.iter().all(|(p, _)| alive(*p)) && starts[0] == ran[0],
        "each tab's program runs once: {ran:?}, then {starts:?}"
    );
}

#[test]
fn a_jar_not_yet_asked_is_left_to_itself_as_the_terminal_closes() {
    a_jar_not_yet_asked_is_left_to_itself_as_it(Goes::Closed);
}

#[test]
fn a_jar_not_yet_asked_is_left_to_itself_as_spyc_panics() {
    a_jar_not_yet_asked_is_left_to_itself_as_it(Goes::Panicked);
}

/// `^a R` as spyc `goes`, every check passed and its kill not yet sent: the
/// kill doesn't go once spyc's loop has ended, so the program the tab had
/// runs on, nothing is started, and `spyc -r` takes it back.
fn a_restart_ends_nothing_once_spyc(goes: Goes) {
    let _turn = Turn::take();
    let world = world();
    let mut a = closable(&world, goes);
    let before = running(&world, &[(a.spyc_pid(), TABS)]);
    let jars: Vec<PathBuf> = before.jars.keys().cloned().collect();
    let killing = stop_at(&world, BEFORE_KILL);
    let mut held = None;
    restart_tab(&a, || {
        held = held.take().or_else(|| opened_to_write(&killing));
        held.is_some()
    });
    // The file view takes the `:` a panic is asked for with.
    a.type_keys(b"\x01k");
    goes_while(&world, &mut a, held.unwrap(), goes, &jars);
    nothing_lost(&world, &before, "a ^a R cut short before its kill");
    let _back = bring_back(&world, &before, Back::Restore);
    nothing_lost(&world, &before, "back after a ^a R cut short");
}

#[test]
fn a_restart_ends_nothing_once_the_terminal_has_closed() {
    a_restart_ends_nothing_once_spyc(Goes::Closed);
}

#[test]
fn a_restart_ends_nothing_once_spyc_is_hung_up() {
    a_restart_ends_nothing_once_spyc(Goes::HungUp);
}

#[test]
fn a_restart_ends_nothing_once_spyc_panicked() {
    a_restart_ends_nothing_once_spyc(Goes::Panicked);
}

/// `^a R` as the terminal closes, its new program running and its pane not
/// yet on the loop: the new program runs on in its jar.
#[test]
fn a_restarted_program_is_kept_as_the_terminal_closes() {
    let _turn = Turn::take();
    let world = world();
    let mut a = closable(&world, Goes::Closed);
    let first = running(&world, &[(a.spyc_pid(), TABS)]);
    let landing = stop_at(&world, TAB_STARTED);
    let mut held = None;
    restart_tab(&a, || {
        held = held.take().or_else(|| opened_to_write(&landing));
        held.is_some()
    });
    eventually(
        "the replaced program's jar goes, and the new one runs",
        || world.starts().len() == TABS + 1 && world.jars().len() == TABS,
        || format!("jars {:?}, starts {:?}", world.jars(), world.starts()),
    );
    let before = every_program(&world);
    assert_ne!(before.jars, first.jars, "nothing was restarted");
    let jars: Vec<PathBuf> = before.jars.keys().cloned().collect();
    goes_while(&world, &mut a, held.unwrap(), Goes::Closed, &jars);
    nothing_lost(&world, &before, "a ^a R cut short once its program ran");
}

/// A `!` capture as the terminal closes, its program running and its host not
/// yet on the loop: it runs on in its jar, as a settled one's does.
#[test]
fn a_starting_capture_is_kept_as_the_terminal_closes() {
    let _turn = Turn::take();
    let world = world();
    let landing = stop_at(&world, CAPTURE_STARTED);
    let mut a = closable(&world, Goes::Closed);
    running(&world, &[(a.spyc_pid(), TABS)]);
    a.type_keys(
        format!(
            "!echo $$ $(pwd -P) >> {}; exec cat\r",
            world.starts_file().display()
        )
        .as_bytes(),
    );
    let held = stands(&a, &landing);
    eventually(
        "the capture's program starts",
        || world.starts().len() == TABS + 1 && world.jars().len() == TABS + 1,
        || a.tail(),
    );
    let before = every_program(&world);
    let jars: Vec<PathBuf> = before.jars.keys().cloned().collect();
    let pid = a.spyc_pid();
    goes_while(&world, &mut a, held, Goes::Closed, &jars);
    nothing_lost(&world, &before, "a spyc that ended as a capture started");
    noted_its_end(&world, pid, 1);
}

/// A tab closed while it starts, its pane landing on a loop that has ended
/// with its terminal: its program ends, as one that lands sooner does, and the
/// other tab's runs on.
#[test]
fn a_tab_closed_as_it_started_ends_though_the_terminal_closed() {
    let _turn = Turn::take();
    let world = world();
    let mut a = closable(&world, Goes::ClosedThenLanded);
    let pid = a.spyc_pid();
    let first = running(&world, &[(pid, TABS)]);
    let landing = stop_at(&world, TAB_STARTED);
    let mut held = None;
    restart_tab(&a, || {
        held = held.take().or_else(|| opened_to_write(&landing));
        held.is_some()
    });
    eventually(
        "the restarted tab's program runs, its pane still to land",
        || world.starts().len() == TABS + 1 && world.jars().len() == TABS,
        || format!("jars {:?}, starts {:?}", world.jars(), world.starts()),
    );
    let (kept, closed): (Vec<_>, Vec<_>) = (every_program(&world).jars.into_iter())
        .partition(|(jar, program)| first.jars.get(jar) == Some(program));
    let ([(jar, kept)], [(_, closed)]) = (kept.as_slice(), closed.as_slice()) else {
        panic!("premise: one tab restarted: {kept:?}, {closed:?}");
    };
    let from = a.text().len();
    a.type_keys(b"\x01x");
    eventually(
        "spyc asks whether to close the tab",
        || squeezed(&a.text()[from..]).contains("closerunningtab"),
        || a.tail(),
    );
    a.type_keys(b"y");
    eventually(
        "the session is saved without the closed tab",
        || world.saved().iter().any(|m| m.tabs == [jar.clone()]),
        || format!("{:?}", world.saved()),
    );
    let jars = std::slice::from_ref(jar);
    goes_while(&world, &mut a, held.unwrap(), Goes::ClosedThenLanded, jars);
    eventually(
        "the closed tab's program ends",
        || !alive(*closed),
        || format!("{closed} still runs"),
    );
    assert!(alive(*kept), "the other tab's program was ended");
    noted_its_end(&world, pid, 0);
}
