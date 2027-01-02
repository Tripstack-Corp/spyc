//! What says that a failed start's program may still run, over the saves its
//! own spyc makes: the start's mark, until its jar is known gone, and the tab's
//! save, which names the jar and the program and says that a kill went to them.
//! A crash at any of those saves starts no second copy.

use super::super::panics::{quit, restart_tab};
use super::told_unheard::shown_since;
use super::*;

/// A tab whose first start failed once its program ran, saved since: its jar
/// told to end, and standing before it acts on that.
struct Failed {
    a: Spyc,
    program: i32,
    jar: i32,
    mark: PathBuf,
    token: PathBuf,
    /// Its jar, held as it acts on what its owner sent.
    stands: Option<Gate>,
}

/// [`Failed`] in `world`, the tab running `program`.
fn failed(world: &mut World, program: &str) -> Failed {
    (world.knobs).push(("SPYC_PANIC_AT", "tui.jar-parts.err:1".into()));
    let acts = world.pause_fifo();
    let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
    let (home, dir) = (home_running(world, program), world.project("alpha"));
    let a = Spyc::start(world, spyc, (&home, &dir), &[], None);
    let stands = hold(&acts, "the new jar stands as it acts on its owner");
    let f = failed_as(world, a, stands, 1);
    assert_eq!(saved_jar(world), f.jar, "the jar its save names");
    f
}

/// [`Failed`] in `world`, the tab one that `spyc -r` left ended, as the program
/// and the jar its session names have, and that `^a R` then starts.
fn failed_restored(world: &mut World, program: &str) -> Failed {
    let mut a = one_tab_in(world, &home_running(world, program));
    saved_as(world, "running", &a);
    let first = world.starts()[0].0;
    let jar = jar_of_program(world, first);
    crash(&mut a);
    kill_now(jar);
    kill_now(first);
    (world.knobs).push(("SPYC_PANIC_AT", "tui.jar-parts.err:1".into()));
    let acts = world.pause_fifo();
    let r = restored(world);
    left_ended(world, 1, &r);
    start_ended(&r);
    let stands = hold(&acts, "the new jar stands as it acts on its owner");
    failed_as(world, r, stands, 2)
}

/// The pid of the jar the saved tab names.
fn saved_jar(world: &World) -> i32 {
    let tab = saved_tabs(world).remove(0);
    i32::try_from(tab["jar_process"]["pid"].as_i64().unwrap_or(0)).unwrap()
}

/// [`Failed`] once `a`, whose tab's start is the `nth` program's, has saved it.
fn failed_as(world: &World, a: Spyc, stands: Gate, nth: usize) -> Failed {
    started(world, nth, &a);
    let program = world.starts()[nth - 1].0;
    eventually(
        "a save made once the start had failed",
        || {
            let tabs = saved_tabs(world);
            tabs.len() == 1 && tabs[0]["jar_program"]["pid"] == program
        },
        || format!("saved {:?}\n{}", saved_tabs(world), a.tail()),
    );
    let tab = saved_tabs(world).remove(0);
    assert_eq!(tab["program_state"], "told_to_end", "{tab}");
    let socket = PathBuf::from(tab["jar_socket"].as_str().expect("its jar"));
    let stem = socket.file_stem().unwrap().display().to_string();
    let tokens = world.state().join("spyc/jar-tokens");
    let (mark, token) = (tokens.join(format!(".{stem}.starting")), tokens.join(stem));
    let said: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&mark).unwrap()).unwrap();
    let jar = i32::try_from(said["start"]["jar"]["pid"].as_i64().unwrap()).unwrap();
    assert!(alive(jar) && alive(program), "{said}");
    Failed {
        a,
        program,
        jar,
        mark,
        token,
        stands: Some(stands),
    }
}

impl Failed {
    fn saves_a_focus(&self, world: &World) {
        saves_a_focus(world, &self.a);
    }

    /// End its jar at once, as a crash of it would, its Kill unread.
    fn kill_jar(&mut self) {
        let jar = rustix::process::Pid::from_raw(self.jar).unwrap();
        rustix::process::kill_process(jar, rustix::process::Signal::KILL).unwrap();
        eventually("the jar is reaped", || !alive(self.jar), String::new);
        drop(self.stands.take());
    }

    /// Whether its mark and its jar's token are both there.
    fn kept(&self) -> bool {
        self.mark.exists() && self.token.exists()
    }

    fn both_go(&self) {
        eventually(
            "the mark and the token go with that save",
            || !self.mark.exists() && !self.token.exists(),
            || self.a.tail(),
        );
    }
}

/// One more save by `a`, made once `keys` changed what `says` reads of it.
fn saves(world: &World, a: &Spyc, keys: &[u8], says: impl Fn(&World) -> serde_json::Value) {
    let before = says(world);
    a.type_keys(keys);
    eventually(
        "one more save",
        || says(world) != before,
        || format!("still {before}\n{}", a.tail()),
    );
}

fn focus(world: &World) -> serde_json::Value {
    the_session(world)["projects"][0]["pane_focused"].clone()
}

/// The keys that change the focus the save has.
fn other_focus(world: &World) -> &'static [u8] {
    if focus(world) == true { FILES } else { PANE }
}

/// One more save by `a`, the pane's focus changed.
fn saves_a_focus(world: &World, a: &Spyc) {
    saves(world, a, other_focus(world), focus);
}

/// The one saved session.
fn the_session(world: &World) -> serde_json::Value {
    (std::fs::read_dir(world.state().join("spyc/sessions")).unwrap())
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "json"))
        .find_map(|e| serde_json::from_str(&std::fs::read_to_string(e.path()).ok()?).ok())
        .unwrap_or_default()
}

const FILES: &[u8] = b"\x01k";
const PANE: &[u8] = b"\x01j";
/// Ends with its terminal.
const PLAIN: &str = "NOTE; exec cat";

/// The jar stands over two saves, and the mark with it; the first save after it
/// has gone takes the mark. `spyc -r` after that starts the tab, one copy.
#[test]
fn a_failed_starts_mark_stays_until_its_jar_has_gone() {
    let _turn = Turn::take();
    let mut world = World::new().jars_pausing_at("owner-acts");
    let mut f = failed(&mut world, PLAIN);
    assert!(f.kept(), "the first save took the mark");
    f.saves_a_focus(&world);
    f.saves_a_focus(&world);
    std::thread::sleep(Duration::from_millis(300));
    assert!(f.kept(), "a save took the mark, its jar running");
    f.kill_jar();
    assert!(f.kept(), "no save was made since");
    f.saves_a_focus(&world);
    f.both_go();
    eventually("its program ends", || !alive(f.program), String::new);
    crash(&mut f.a);
    world.knobs.clear();
    let r = restored(&world);
    started(&world, 2, &r);
    assert_eq!(running_programs(&world).len(), 1, "{}", r.tail());
}

/// A crash after a save made while the jar stands. `spyc -r` starts the tab once
/// the jar has acted on the Kill, or has gone, and nothing while it stands.
#[test]
fn a_crash_after_a_save_of_a_failed_start_starts_no_second_copy() {
    for jar in ["acts", "goes", "stands"] {
        let _turn = Turn::take();
        let mut world = World::new().jars_pausing_at("owner-acts");
        let mut f = failed(&mut world, PLAIN);
        crash(&mut f.a);
        world.knobs.clear();
        match jar {
            "acts" => drop(f.stands.take()),
            "goes" => f.kill_jar(),
            _ => {}
        }
        if jar != "stands" {
            eventually("its program ends", || !alive(f.program), String::new);
            let r = restored(&world);
            started(&world, 2, &r);
            assert_eq!(running_programs(&world).len(), 1, "{jar}: {}", r.tail());
            continue;
        }
        let mut r = restored(&world);
        eventually(
            "the restore leaves the tab for a later one, or starts a program",
            || shown_since(&r, 0).contains("keptsavedforalater") || world.starts().len() > 1,
            || r.tail(),
        );
        assert_eq!(world.starts().len(), 1, "{jar}: {}", r.tail());
        drop(f.stands.take());
        quit(&mut r);
    }
}

/// spyc is killed as a save takes the token of a failed start's jar, gone by
/// then, and hasn't taken its mark: `spyc -r` starts the tab, one copy.
#[test]
fn a_crash_between_the_token_and_the_mark_starts_one_copy() {
    let _turn = Turn::take();
    let point = "start.forgotten";
    let mut world = World::new().jars_pausing_at("owner-acts");
    world.knobs.push(("SPYC_HANDOVER_FAULT", point.into()));
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let mut f = failed(&mut world, PLAIN);
    f.kill_jar();
    // The save that said its start failed may take the token yet, spyc then
    // dead before these keys: the next one does otherwise.
    f.a.type_keys(other_focus(&world));
    f.a.killed_at(&world, point);
    assert!(f.mark.exists() && !f.token.exists(), "{}", f.a.tail());
    world.knobs.clear();
    let r = restored(&world);
    started(&world, 2, &r);
    assert_eq!(running_programs(&world).len(), 1, "{}", r.tail());
}

/// The program outlives its jar, which ended before it read the Kill. The next
/// save names it, and the mark and the token stay: `spyc -r` starts nothing
/// beside it, says so, and lets both go once it has ended.
#[test]
fn a_program_that_outlives_a_failed_starts_jar_stays_named() {
    let _turn = Turn::take();
    let mut world = World::new().jars_pausing_at("owner-acts");
    let mut f = failed(&mut world, STUBBORN);
    f.kill_jar();
    f.saves_a_focus(&world);
    std::thread::sleep(Duration::from_millis(300));
    assert!(alive(f.program), "premise: it ignores the hangup");
    assert!(f.kept(), "a save that names what runs took the mark");
    let tab = saved_tabs(&world).remove(0);
    assert_eq!(tab["jar_program"]["pid"], f.program, "{tab}");
    crash(&mut f.a);
    world.knobs.clear();
    let mut r = restored(&world);
    eventually(
        "the tab says that some of it runs, or a program starts",
        || {
            on_screen(&r.text()).contains("wasstillrunningwhenthesessionwasrestored")
                || world.starts().len() > 1
        },
        || r.tail(),
    );
    assert_eq!(world.starts().len(), 1, "{}", r.tail());
    kill_now(f.program);
    saves_a_focus(&world, &r);
    f.both_go();
    crash(&mut r);
}

/// That program's tab is closed after a save had named it: the mark and the token
/// are the last word of it, and stay until a save made once it has ended.
#[test]
fn a_tab_closed_after_a_save_named_what_runs_leaves_it_named() {
    let _turn = Turn::take();
    let mut world = World::new().jars_pausing_at("owner-acts");
    let mut f = failed(&mut world, STUBBORN);
    f.kill_jar();
    f.saves_a_focus(&world);
    saves(&world, &f.a, b"\x01x", |w| saved_tabs(w).len().into());
    assert_eq!(saved_tabs(&world).len(), 0, "{}", f.a.tail());
    std::thread::sleep(Duration::from_millis(300));
    assert!(alive(f.program), "premise: it ignores the hangup");
    assert!(f.kept(), "nothing names a program that runs");
    kill_now(f.program);
    saves(&world, &f.a, b"u", |w| the_session(w)["projects"].clone());
    f.both_go();
}

/// The tab is closed, so no save lists it: the mark stays while its jar runs,
/// and goes with the first save after that.
#[test]
fn a_closed_tabs_mark_stays_until_its_jar_has_gone() {
    let _turn = Turn::take();
    let mut world = World::new().jars_pausing_at("owner-acts");
    let mut f = failed(&mut world, PLAIN);
    saves(&world, &f.a, b"\x01x", |w| saved_tabs(w).len().into());
    assert_eq!(saved_tabs(&world).len(), 0, "{}", f.a.tail());
    std::thread::sleep(Duration::from_millis(300));
    assert!(f.kept(), "the mark went, its jar running");
    f.kill_jar();
    saves(&world, &f.a, b"u", |w| the_session(w)["projects"].clone());
    f.both_go();
}

/// A start whose connection fails just after its jar's welcome is any other
/// failed start: its program ends, its save names it, the mark and the token go
/// with a save once the jar has, and `spyc -r` starts the tab, one copy.
#[test]
fn a_start_whose_connection_fails_is_saved_as_any_failed_start() {
    let _turn = Turn::take();
    let mut world = World::new();
    (world.knobs).push(("SPYC_PANIC_AT", "tui.connect.err:1".into()));
    let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
    let (home, dir) = (home_running(&world, PLAIN), world.project("alpha"));
    let mut a = Spyc::start(&world, spyc, (&home, &dir), &[], None);
    saved_as(&world, "told_to_end", &a);
    let tab = saved_tabs(&world).remove(0);
    let pid = |what: &str| i32::try_from(tab[what]["pid"].as_i64().unwrap()).unwrap();
    let (program, jar) = (pid("jar_program"), pid("jar_process"));
    eventually("its program ends", || !alive(program), || a.tail());
    eventually("its jar goes", || !alive(jar), || a.tail());
    // It may have ended before it noted its start.
    let ran = world.starts().len();
    saves_a_focus(&world, &a);
    let kept = || std::fs::read_dir(world.state().join("spyc/jar-tokens")).unwrap();
    eventually(
        "the mark and the token go with that save",
        || kept().next().is_none(),
        || format!("{:?}\n{}", kept().collect::<Vec<_>>(), a.tail()),
    );
    crash(&mut a);
    world.knobs.clear();
    let r = restored(&world);
    started(&world, ran + 1, &r);
    assert_eq!(running_programs(&world).len(), 1, "{}", r.tail());
}

/// Whether `a` has said since `from` that nothing was started.
fn refuses(a: &Spyc, from: usize) -> bool {
    let said = shown_since(a, from);
    said.contains("nothingwasstarted") || said.contains("can'trestart:")
}

/// The tab of a failed start whose program has ended says that `^a R` starts it,
/// and it does: one copy.
#[test]
fn a_restart_after_a_failed_start_starts_the_tab() {
    let _turn = Turn::take();
    let mut world = World::new().jars_pausing_at("owner-acts");
    let mut f = failed(&mut world, PLAIN);
    // Before its program is let end: the screen has only what stands there now.
    eventually(
        "the tab says that ^a R starts it once its program has ended",
        || on_screen(&f.a.text()).contains("startsitagainonceithasended"),
        || f.a.tail(),
    );
    drop(f.stands.take());
    eventually("its program ends", || !alive(f.program), || f.a.tail());
    // The next jar stands nowhere.
    std::fs::remove_file(world.root.join("p/owner-acts")).unwrap();
    let before = f.a.seen.lock().unwrap().len();
    restart_tab(&f.a, || world.starts().len() > 1 || refuses(&f.a, before));
    assert_eq!(world.starts().len(), 2, "{}", f.a.tail());
    assert_eq!(running_programs(&world).len(), 1, "{}", f.a.tail());
}

/// That program outlives its jar: `^a R` starts nothing beside it and says what
/// ends it, the save goes on naming it, and `spyc -r` starts the tab once it has
/// ended.
#[test]
fn a_restart_beside_what_a_failed_start_left_keeps_it_named() {
    let _turn = Turn::take();
    let mut world = World::new().jars_pausing_at("owner-acts");
    let mut f = failed(&mut world, STUBBORN);
    f.kill_jar();
    std::fs::remove_file(world.root.join("p/owner-acts")).unwrap();
    let from = f.a.seen.lock().unwrap().len();
    restart_tab(&f.a, || world.starts().len() > 1 || refuses(&f.a, from));
    let (said, kill) = (shown_since(&f.a, from), format!("kill{}", f.program));
    assert!(said.contains(&kill), "{}", f.a.tail());
    f.saves_a_focus(&world);
    let tab = saved_tabs(&world).remove(0);
    assert_eq!(tab["jar_program"]["pid"], f.program, "{tab}");
    assert_eq!(world.starts().len(), 1, "{}", f.a.tail());
    crash(&mut f.a);
    kill_now(f.program);
    world.knobs.clear();
    let r = restored(&world);
    started(&world, 2, &r);
    assert_eq!(running_programs(&world).len(), 1, "{}", r.tail());
}

/// `^a R` on the tab of `f`, which ran `n` programs: until another has started or
/// it says that none was. What it said.
fn restarts(world: &World, f: &Failed, n: usize) -> String {
    let from = f.a.seen.lock().unwrap().len();
    restart_tab(&f.a, || world.starts().len() > n || refuses(&f.a, from));
    shown_since(&f.a, from)
}

/// The start of a restored tab fails, and its program ends: `^a R` starts the tab,
/// one copy, its jar gone or still standing as it is asked.
#[test]
fn a_restart_of_a_restored_tab_whose_start_failed_starts_it() {
    for goes in [false, true] {
        let _turn = Turn::take();
        let mut world = World::new().jars_pausing_at("owner-acts");
        let mut f = failed_restored(&mut world, PLAIN);
        let named = saved_jar(&world);
        // The next jar stands nowhere.
        std::fs::remove_file(world.root.join("p/owner-acts")).unwrap();
        if goes {
            drop(f.stands.take());
            eventually("its program ends", || !alive(f.program), || f.a.tail());
            // It may keep the exit for a minute, for an owner to take.
            kill_now(f.jar);
        }
        let stands = f.stands.take();
        let let_go = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(1));
            drop(stands);
        });
        let said = restarts(&world, &f, 2);
        let_go.join().unwrap();
        assert_eq!(world.starts().len(), 3, "its jar gone {goes}: {said}");
        assert!(!alive(f.program), "started beside it: {said}");
        assert_eq!(running_programs(&world).len(), 1, "{}", f.a.tail());
        assert_eq!(named, f.jar, "the jar its save named");
    }
}

/// That program outlives its jar: `^a R` starts nothing and gives the `kill` that
/// ends it, and once it has ended starts the tab, one copy.
#[test]
fn a_restart_of_a_restored_tab_beside_what_its_failed_start_left_gives_the_kill() {
    let _turn = Turn::take();
    let mut world = World::new().jars_pausing_at("owner-acts");
    let mut f = failed_restored(&mut world, STUBBORN);
    f.kill_jar();
    std::fs::remove_file(world.root.join("p/owner-acts")).unwrap();
    assert!(alive(f.program), "premise: it ignores the hangup");
    let said = restarts(&world, &f, 2);
    assert_eq!(world.starts().len(), 2, "started beside it: {said}");
    assert!(said.contains(&format!("kill{}", f.program)), "{said}");
    kill_now(f.program);
    let said = restarts(&world, &f, 2);
    assert_eq!(world.starts().len(), 3, "{said}");
    assert_eq!(running_programs(&world).len(), 1, "{}", f.a.tail());
}

/// Another spyc, its configuration in `home`, sweeps the dead jars' sockets, all
/// older than a sweep looks at, as it starts its first program.
fn swept_by_another(world: &World, home: &str) {
    let jars = world.runtime().join("spyc/jars");
    let dead = jars.join("00000000000000aa.sock");
    spyc_jar::dead_socket::dead_socket(&dead);
    std::fs::write(jars.join("00000000000000aa.sock.lock"), "").unwrap();
    for socket in std::fs::read_dir(&jars).unwrap().flatten() {
        let aged = std::process::Command::new(crate::fork_lock::tool("touch"))
            .args(["-h", "-d", "2020-01-01"])
            .arg(socket.path())
            .fork_status()
            .unwrap();
        assert!(aged.success(), "{}", socket.path().display());
    }
    let n = world.starts().len();
    let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
    let (dir, home) = (world.project(&format!("of-{home}")), world.home(home, 1));
    let mut other = Spyc::start(world, spyc, (&home, &dir), &[], None);
    started(world, n + 1, &other);
    assert!(!dead.exists(), "premise: it swept: {}", other.tail());
    crash(&mut other);
}

/// A closed tab's program runs on past its jar and its spyc: the sweep another
/// spyc makes leaves the mark and the token, and takes both once it has ended.
#[test]
fn a_sweep_leaves_the_mark_of_a_program_that_still_runs() {
    let _turn = Turn::take();
    let mut world = World::new().jars_pausing_at("owner-acts");
    let mut f = failed(&mut world, STUBBORN);
    saves(&world, &f.a, b"\x01x", |w| saved_tabs(w).len().into());
    assert_eq!(saved_tabs(&world).len(), 0, "{}", f.a.tail());
    crash(&mut f.a);
    f.kill_jar();
    world.knobs.clear();
    std::fs::remove_file(world.root.join("p/owner-acts")).unwrap();
    swept_by_another(&world, "hy");
    assert!(alive(f.program), "premise: it ignores the hangup");
    assert!(f.kept(), "the sweep dropped the last word of what runs");
    kill_now(f.program);
    swept_by_another(&world, "hz");
    assert!(!f.mark.exists() && !f.token.exists(), "it has ended");
}

/// A save made as a restart stands, its program running, names no program: the
/// one before it has ended, and nothing has named the new one yet.
#[test]
fn a_save_made_once_a_restarts_program_runs_names_no_other() {
    let _turn = Turn::take();
    let world = world_pausing_at("tab.jar-started");
    let a = one_tab(&world);
    saved_as(&world, "running", &a);
    let go = fifo(&world, "tab.jar-started");
    restart(&a);
    let held = hold(&go, "the restart stands, its program running");
    started(&world, 2, &a);
    saves_a_focus(&world, &a);
    let tab = saved_tabs(&world).remove(0);
    drop(held);
    let state = tab["program_state"].as_str().unwrap_or_default();
    assert!(state.starts_with("starting"), "{tab}");
    assert!(tab["jar_program"].is_null(), "names the one before: {tab}");
}

/// A quit waits for a start that has failed once its program ran, its jar not yet
/// told. No save says that program has ended, whose end nothing saw: `spyc -r`
/// starts the tab once it has, one copy.
#[test]
fn a_quit_never_saves_a_failed_starts_program_as_ended() {
    let _turn = Turn::take();
    let mut world = world_pausing_at("jar-told-marked");
    (world.knobs).push(("SPYC_PANIC_AT", "tui.jar-parts.err:1".into()));
    let go = fifo(&world, "jar-told-marked");
    let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
    let (home, dir) = (world.home("ha", 1), world.project("alpha"));
    let mut a = Spyc::start(&world, spyc, (&home, &dir), &[], None);
    let held = hold(&go, "the failed start stands, its jar not told");
    started(&world, 1, &a);
    let program = world.starts()[0].0;
    let shown = |what: &str| {
        eventually(what, || squeezed(&a.text()).contains(what), || a.tail());
    };
    a.type_keys(b"\x01k:q\r");
    shown("quitanyway?");
    a.type_keys(b"y");
    shown("stillstarting,toendthem");
    assert!(alive(program), "premise: nothing told it to end");
    drop(held);
    assert!(a.exit().success(), "{}", a.tail());
    let tab = saved_tabs(&world).remove(0);
    assert_ne!(tab["program_state"], "ended", "{tab}");
    std::fs::remove_file(go).unwrap();
    world.knobs.clear();
    eventually("its program ends", || !alive(program), String::new);
    let r = restored(&world);
    started(&world, 2, &r);
    assert_eq!(running_programs(&world).len(), 1, "{}", r.tail());
}
