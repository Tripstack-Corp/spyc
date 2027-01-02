//! A tab restored while the jar its ended program ran in is still going waits
//! for it, and whatever comes meanwhile, `^a R` (#2680), a `^d`, an
//! `:upgrade` or a crash, the program starts once that jar has gone, once. And
//! a copy restored with no claim on its session (#2476) starts nothing beside
//! the original's program and never says to end it, moved by `^d` and
//! `:upgrade` too.

use super::super::detach_window::LOOKED;
use super::super::ended_tab::to_files;
use super::super::kept_for_later::{looks, looks_landed_while};
use super::super::saved_since::marking;
use super::super::starting_tab::drawn_since;
use super::super::upgrade::{copied_to, newer_install, upgraded_there};
use super::*;

#[path = "leaves_beside_its_jar.rs"]
mod leaves_beside_its_jar;

/// What a waiting tab says, and what `^a R` flashes on one.
const WAITS: &str = "Itsprogramhasended.Restarting";
const LEFT_TO_IT: &str = "thistabisalreadyrestarting";

/// A world whose jars stop with their files gone, once the test makes the FIFO.
fn world_of_slow_jars() -> World {
    let world = World::new().jars_pausing_at("files-gone");
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    world
}

/// Wait until `drawn` holds `what`.
fn shows(what: &str, drawn: impl Fn() -> String) {
    eventually(
        &format!("spyc says {what}"),
        || drawn().contains(what),
        &drawn,
    );
}

/// The jar standing at `fifo`, held; one that comes there later goes by.
fn standing(fifo: &Path) -> Gate {
    let going = hold(fifo, "the program's jar stands, its files gone");
    std::fs::remove_file(fifo).unwrap();
    going
}

/// Let the jar go: the tab starts, making `n` starts in all, `runs` of which
/// run.
fn starts_once(world: &World, going: Gate, s: &Spyc, n: usize, runs: usize) {
    drop(going);
    started(world, n, s);
    eventually(
        "no jar is on its way out",
        || running_programs(world).len() == runs,
        || format!("{:?}\n{}", world.starts(), s.tail()),
    );
    assert_eq!(world.starts().len(), n, "{}", s.tail());
}

/// `spyc -r` after a quit whose jar is still going waits for the jar. A `^d`
/// there waits for the tab, `^a R` leaves the start to itself, and a `kill -9`
/// loses nothing: the next `spyc -r` waits too, a second live spyc restores only a
/// copy, which starts nothing, and the tab starts once.
#[test]
fn a_tab_restored_as_a_quits_jar_goes_starts_once() {
    let _turn = Turn::take();
    let world = world_of_slow_jars();
    let mut a = one_tab(&world);
    saved_as(&world, "running", &a);
    let name = session_name(&world);
    let fifo = world.pause_fifo();
    a.type_keys(b"\x01k:q\r");
    shows("quitanyway?", || squeezed(&a.text()));
    a.type_keys(b"y");
    let going = standing(&fifo);
    assert!(a.exit().success(), "the quit failed: {}", a.tail());

    let mut r = restored_as(&world, &name);
    shows(WAITS, || on_screen(&r.text()));
    to_files(&r.seen, |keys| r.type_keys(keys));
    r.type_keys(b"\x04\x04");
    shows("detach(Escstops):waitingforthetab", || squeezed(&r.text()));
    r.type_keys(b"\x1b");
    shows("detach:stoppedwaiting", || squeezed(&r.text()));
    r.type_keys(b"\x01R");
    shows(LEFT_TO_IT, || on_screen(&r.text()));
    saved_as(&world, "starting_told", &r);
    crash(&mut r);

    let (r, _, number) = spyc_r_row_in(&world, &name, "hr2");
    r.type_keys(&[number]);
    shows(WAITS, || on_screen(&r.text()));
    eventually(
        "the session is saved as the -r spyc's",
        || world.saved().iter().any(|m| m.pid == Some(r.pid())),
        || r.tail(),
    );
    let (copy, status, number) = spyc_r_row_in(&world, &name, "hr3");
    assert!(status.starts_with("running"), "{status}");
    copy.type_keys(&[number]);
    shows("restoredacopyof", || squeezed(&copy.text()));
    r.type_keys(b"\x01R");
    shows(LEFT_TO_IT, || on_screen(&r.text()));
    assert_eq!(world.starts().len(), 1, "started beside its last jar");

    starts_once(&world, going, &r, 2, 1);
    saved_as_one_of(&world, &r);
    no_check_fired(&world, "after the -r");
}

/// `kill -9` in the middle of a quit's close, the program ignoring the end it
/// was told: that runs on in its jar, and `spyc -r` takes it back, one copy.
#[test]
fn a_tab_whose_spyc_was_killed_in_mid_close_is_taken_back() {
    let _turn = Turn::take();
    let world = World::new();
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let mut a = one_tab_in(&world, &home_running(&world, STUBBORN));
    saved_as(&world, "running", &a);
    let name = session_name(&world);
    let first = world.starts()[0].0;
    a.type_keys(b"\x01k:q\r");
    shows("quitanyway?", || squeezed(&a.text()));
    a.type_keys(b"y");
    shows("toexit", || squeezed(&a.text()));
    crash(&mut a);
    assert!(alive(first), "premise: it ignored its end");
    let r = restored_as(&world, &name);
    taken_back(&world, first, &r);
    assert_eq!(world.starts().len(), 1, "{}", r.tail());
    no_check_fired(&world, "after the -r");
}

/// Wait for `r` to own the jar that runs `program`.
fn taken_back(world: &World, program: i32, r: &Spyc) {
    let owned = |s: &PathBuf| {
        pid_of(s, "program_pid") == Some(program) && pid_of(s, "owner_pid") == Some(r.pid())
    };
    eventually(
        "spyc -r takes the program back",
        || world.jars().iter().any(owned),
        || r.tail(),
    );
}

/// Wait for `r`'s own save to say its tab runs.
fn saved_as_one_of(world: &World, r: &Spyc) {
    let running = world.starts().last().expect("it started").0;
    eventually(
        "the -r spyc's save names what it started",
        || {
            (saved_tabs(world).iter())
                .any(|t| t["jar_program"]["pid"].as_i64() == Some(i64::from(running)))
        },
        || format!("{:?}\n{}", saved_tabs(world), r.tail()),
    );
}

/// `:upgrade` in the session's own jar as a tab opened again waits, `^a R`
/// pressed: the new spyc waits too, and starts the program once.
#[test]
fn an_upgrade_as_a_tab_waits_for_its_jar_starts_it_once() {
    let _turn = Turn::take();
    let world = world_of_slow_jars();
    let installed = copied_to(&world, "bin");
    let home = world.home("ha", 1);
    let alpha = world.project("alpha");
    // The k is for `to_files`.
    world.project("kbeta");
    let mut a = Spyc::start(&world, &installed, (&home, &alpha), &[], None);
    a.wait_drawn("alpha-files.txt");
    started(&world, 1, &a);
    to_files(&a.seen, |keys| a.type_keys(keys));
    a.type_keys(b" n\x15../kbeta\r");
    started(&world, 2, &a);
    let (socket, own) = in_its_own_jar(&world, &mut a);
    let terminal = Terminal::attach(&world, &socket);
    shows("kbeta-files.txt", || squeezed(&terminal.text()));

    let fifo = world.pause_fifo();
    to_files(&terminal.seen, |keys| terminal.type_keys(keys));
    terminal.type_keys(b" x");
    shows("(1running)?", || squeezed(&terminal.text()));
    terminal.type_keys(b"y");
    let going = standing(&fifo);
    terminal.type_keys(b" j");
    shows("[2]kbeta", || squeezed(&terminal.text()));
    terminal.type_keys(b"2");
    shows(WAITS, || on_screen(&terminal.text()));
    terminal.type_keys(b"\x01R");
    shows(LEFT_TO_IT, || on_screen(&terminal.text()));

    newer_install(&installed);
    to_files(&terminal.seen, |keys| terminal.type_keys(keys));
    let from = terminal.seen.lock().unwrap().len();
    terminal.type_keys(b":upgrade\r");
    upgraded_there(&world, &socket, own, &terminal);
    shows(WAITS, || {
        on_screen(&String::from_utf8_lossy(
            &terminal.seen.lock().unwrap()[from..],
        ))
    });
    assert_eq!(world.starts().len(), 2, "started beside its last jar");
    starts_once(&world, going, &a, 3, 2);
    no_check_fired(&world, "after the upgrade");
}

/// `^d` from `a`: its session's socket and the spyc there, every tab's start
/// over.
fn in_its_own_jar(world: &World, a: &mut Spyc) -> (PathBuf, i32) {
    let settled = || {
        let tabs = saved_tabs(world);
        !tabs.is_empty() && tabs.iter().all(|t| t["program_state"] == "running")
    };
    eventually("every tab is saved as running", settled, || a.tail());
    a.type_keys(b"\x04\x04");
    assert!(a.exit().success(), "the ^d failed: {}", a.tail());
    eventually(
        "the session's own jar runs its spyc",
        || world.sessions().len() == 1 && pid_of(&world.sessions()[0], "program_pid").is_some(),
        || a.tail(),
    );
    let socket = world.sessions().remove(0);
    let own = answered_pid(&socket, "program_pid");
    (socket, own)
}

/// The folder the claims are in, blocked by a file until this drops.
struct Blocked(PathBuf);

impl Blocked {
    fn claims(world: &World) -> Self {
        let claims = world.state().join("spyc/sessions/claims");
        let _ = std::fs::rename(&claims, world.root.join("claims-aside"));
        std::fs::write(&claims, "not a directory").unwrap();
        Self(claims)
    }
}

impl Drop for Blocked {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// A copy restored with no claim, then moved by `^d` and by `:upgrade`: at
/// each its look for jars no spyc owns offers none, its tab is held, and
/// neither that nor `^a R` names the original's program with a `kill`. That
/// runs on, and `spyc -r` takes it back. So it does the codex beside it, whose
/// prompt leaves its tab unopened in the copy.
#[test]
fn a_copy_made_without_a_claim_says_the_same_after_a_ctrl_d_and_an_upgrade() {
    let _turn = Turn::take();
    let mut world = World::new();
    world.knobs.push(("SPYC_DEBUG", "1".into()));
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let installed = copied_to(&world, "bin");
    let (mut a, first, codex) = beside_a_prompted_codex(&world);
    let name = session_name(&world);
    crash(&mut a);
    let blocked = Blocked::claims(&world);
    let home = world.home("hc", 0);
    let mut copy = Spyc::start(&world, &installed, (&home, &world.root), &["-r"], None);
    let (_, number) = judged_row(&copy, &name);
    let looked = looks(&world).len();
    copy.type_keys(&[number]);
    offers_none(&world, looked, &copy.seen);
    held_beside(first, &copy.seen, |keys| copy.type_keys(keys));
    drop(blocked);

    to_files(&copy.seen, |keys| copy.type_keys(keys));
    let looked = looks(&world).len();
    copy.type_keys(b"\x04\x04");
    assert!(copy.exit().success(), "the ^d failed: {}", copy.tail());
    eventually(
        "the copy's own jar runs its spyc",
        || world.sessions().len() == 1 && pid_of(&world.sessions()[0], "program_pid").is_some(),
        || copy.tail(),
    );
    let socket = world.sessions().remove(0);
    let own = answered_pid(&socket, "program_pid");
    let terminal = Terminal::attach(&world, &socket);
    offers_none(&world, looked, &terminal.seen);
    held_beside(first, &terminal.seen, |keys| terminal.type_keys(keys));

    newer_install(&installed);
    to_files(&terminal.seen, |keys| terminal.type_keys(keys));
    let looked = looks(&world).len();
    terminal.type_keys(b":upgrade\r");
    upgraded_there(&world, &socket, own, &terminal);
    offers_none(&world, looked, &terminal.seen);
    held_beside(first, &terminal.seen, |keys| terminal.type_keys(keys));
    assert_eq!(world.starts().len(), 2, "a copy started one");
    assert!(alive(first), "a copy ended the original's program");

    let r = restored_as(&world, &name);
    taken_back(&world, first, &r);
    taken_back(&world, codex, &r);
    assert_eq!(running_programs(&world).len(), 2, "{}", r.tail());
    no_check_fired(&world, "after the -r");
}

/// A spyc with a program's tab and a codex given a prompt, its session saved
/// with both running: it, and the pid of each.
fn beside_a_prompted_codex(world: &World) -> (Spyc, i32, i32) {
    let home = world.root.join("ha");
    std::fs::create_dir(&home).unwrap();
    let program = marking(world, "program");
    let codex = format!("{} 'fix it'", marking(world, "codex"));
    std::fs::write(
        home.join(".spycrc.toml"),
        format!("[pane]\ntabs = [{program:?}, {codex:?}]\n"),
    )
    .unwrap();
    let a = one_tab_in(world, &home);
    eventually(
        "the save says both run",
        || {
            let tabs = saved_tabs(world);
            tabs.len() == 2 && tabs.iter().all(|t| t["program_state"] == "running")
        },
        || format!("saved {:?}\n{}", saved_tabs(world), a.tail()),
    );
    // The save says that one runs before the script has written that it does.
    let pid_of_a = |name: &str| {
        let is = |what: &Path| what.display().to_string().starts_with(name);
        let started = || Some((world.starts().iter()).find(|(_, what)| is(what))?.0);
        eventually(name, || started().is_some(), || a.tail());
        started().expect("just seen")
    };
    let (program, codex) = (pid_of_a("program:"), pid_of_a("codex:"));
    (a, program, codex)
}

/// Wait for the look of a spyc started since `before` of them were logged:
/// it offers no jar.
fn offers_none(world: &World, before: usize, seen: &Mutex<Vec<u8>>) {
    let drawn = || String::from_utf8_lossy(&seen.lock().unwrap()).into_owned();
    let said = looks_landed_while(world, before + 1, drawn);
    let none = format!("{LOOKED}0");
    assert!(said.iter().all(|l| *l == none), "{said:?}\n{}", drawn());
}

/// The copy's tab, drawn afresh, says it is held, and `^a R` that the
/// original's program `first` runs, neither with a way to end it.
fn held_beside(first: i32, seen: &Mutex<Vec<u8>>, type_keys: impl Fn(&[u8])) {
    shows("thisisacopy", || {
        squeezed(&String::from_utf8_lossy(&seen.lock().unwrap()))
    });
    let from = seen.lock().unwrap().len();
    type_keys(b"\x01R");
    let drawn = || drawn_since(seen, from);
    shows(&format!("stillruns(pid{first})"), drawn);
    let all = squeezed(&String::from_utf8_lossy(&seen.lock().unwrap()));
    assert!(!all.contains(&format!("kill{first}")), "{all}");
}
