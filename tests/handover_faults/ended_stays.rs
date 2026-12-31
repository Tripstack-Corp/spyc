//! #2788: a shell or an agent that had ended, whichever way it did, stays so after
//! a quit, a crash of spyc and a restart of the machine. Its tab says which keys
//! start it, and they start it once. One that ran beside it starts again, or is
//! taken back.

use super::*;

/// Each program that ends: what it notes itself as, its name and what it does.
/// The first is in front, and ends by a `^c` typed at it.
const ENDS: [(&str, &str, &str); 6] = [
    ("c-int", "claude", "exec cat"),
    ("c-exit", "claude", EXITS),
    ("c-fail", "claude", FAILS),
    ("c-term", "claude", "exec cat"),
    ("c-kill", "claude", "exec cat"),
    ("b-kill", "bash", "exec cat"),
];
/// Ends by itself so once it is let: at once when it runs again.
const EXITS: &str = "exit 0";
const FAILS: &str = "exit 1";

/// The file that lets the programs that do `end` do so, once it says it.
fn lets(world: &World, end: &str) -> PathBuf {
    world.root.join(end.replace(' ', "-"))
}

/// The two that run on.
const LIVE: [(&str, &str, &str); 2] = [
    ("agent", "claude", "exec cat"),
    ("shell", "bash", "exec cat"),
];

fn noted_as(kinds: &[(&'static str, &str, &str)]) -> Vec<&'static str> {
    kinds.iter().map(|(noted, ..)| *noted).collect()
}

/// A stand-in in a directory of its own, its tab's lines.
fn tab_of(world: &World, (noted, name, then): (&str, &str, &str)) -> String {
    let dir = world.root.join(format!("bin-{noted}"));
    std::fs::create_dir(&dir).unwrap();
    let program = dir.join(name);
    let then = match then {
        EXITS | FAILS => format!(
            "exec {}",
            test_programs::runs_once_written(&lets(world, then))
        ),
        _ => then.to_string(),
    };
    let text = noting(world, noted, &then);
    write_program(&program, format!("#!/bin/sh\n{text}")).unwrap();
    format!("command = \"{}\"\n", program.display())
}

/// How many tabs the finished save has in each state: ended ones that name what
/// ran, and running ones.
fn ended_and_running(tabs: &[serde_json::Value]) -> (usize, usize) {
    let of = |state: &str| {
        let is = |t: &&serde_json::Value| {
            t["program_state"] == state
                && (t["jar_program"].is_object() || t["jar_process"].is_object())
        };
        tabs.iter().filter(is).count()
    };
    (of("ended"), of("running"))
}

/// A spyc whose tabs of `ends` have ended, each its own way, and been saved so,
/// beside those of [`LIVE`].
fn with_ended(world: &World, ends: &[(&'static str, &str, &str)]) -> Spyc {
    let a = ended_in(world, ends, Path::new(env!("CARGO_BIN_EXE_spyc")));
    eventually(
        "each that ends is saved as ended, naming what ran",
        || ended_and_running(&tabs_in_the_save(world)) == (ends.len(), LIVE.len()),
        || format!("{:#?}\n{}", tabs_in_the_save(world), drawn(&a)),
    );
    a
}

/// Those tabs in `spyc`, their programs ended.
fn ended_in(world: &World, ends: &[(&'static str, &str, &str)], spyc: &Path) -> Spyc {
    wires_nothing(world);
    let tabs: Vec<String> = (ends.iter().chain(&LIVE))
        .map(|kind| tab_of(world, *kind))
        .collect();
    let home = home_with(world, &tabs);
    let a = Spyc::start(world, spyc, (&home, &world.project("alpha")), &[], None);
    a.wait_drawn("alpha-files.txt");
    eventually(
        "every program notes its run, and a save lists its tab",
        || world.starts().len() == tabs.len() && tabs_in_the_save(world).len() == tabs.len(),
        || a.tail(),
    );
    let signal = |name: &str, signal| {
        for pid in runs(world, name) {
            detach_window::signal(pid, signal);
        }
    };
    for end in [EXITS, FAILS] {
        let (written, there) = (world.root.join("written"), lets(world, end));
        std::fs::write(&written, end).unwrap();
        std::fs::rename(written, there).unwrap();
    }
    signal("c-term", rustix::process::Signal::TERM);
    signal("c-kill", rustix::process::Signal::KILL);
    signal("b-kill", rustix::process::Signal::KILL);
    if ends.iter().any(|(noted, ..)| *noted == "c-int") {
        a.type_keys(b"\x01j\x03");
    }
    eventually(
        "each that ends has ended",
        || ends.iter().all(|(noted, ..)| running_of(world, noted) == 0),
        || drawn(&a),
    );
    a
}

/// How the session ends once those tabs have.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Goes {
    Quit,
    Crash,
    MachineDown,
}

fn goes(world: &World, a: &mut Spyc, how: Goes) {
    if how == Goes::Quit {
        a.type_keys(b"\x01k:q\r");
        // 2.4.1 wants the command twice.
        let twice = || squeezed(&a.text()).contains("pressagaintoquit");
        let asks = || squeezed(&a.text()).contains("quitanyway?[y/N]");
        eventually("spyc asks to quit", || asks() || twice(), || a.tail());
        a.type_keys(if twice() { b":q\r" } else { b"y" });
        assert!(a.exit().success(), "the quit failed: {}", a.tail());
        return;
    }
    crash(a);
    if how == Goes::MachineDown {
        end_every_jar(world);
        end_every(world, &noted_as(&LIVE));
        let jars = std::fs::read_dir(world.runtime().join("spyc/jars"));
        for socket in jars.unwrap().flatten() {
            let _ = std::fs::remove_file(socket.path());
        }
    }
}

/// `r`'s restore has settled: every tab of `ended` ended and never started again,
/// and each that ran runs, one copy.
fn settled_right(world: &World, r: &Spyc, ended: &[&str], when: &str) {
    let live = noted_as(&LIVE);
    eventually(
        &format!("{when}: each tab runs or has ended"),
        || {
            let tabs = tabs_saved_by(world, r);
            tabs.len() == ended.len() + live.len()
                && ended_and_running(&tabs) == (ended.len(), live.len())
                && live.iter().all(|name| running_of(world, name) == 1)
        },
        || format!("{when}: {:#?}\n{}", tabs_saved_by(world, r), drawn(r)),
    );
    for name in ended {
        assert_eq!(runs(world, name).len(), 1, "{when}: {name}: {}", drawn(r));
    }
    none_beside(world, &[ended, &live].concat(), when);
}

/// Each way a program can end, and each way the session can: the tab stays ended,
/// says so and names its keys. `:start-held` starts each once, and after one more
/// crash each is taken back, not started.
fn stays_ended(how: Goes) {
    let _turn = Turn::take();
    let world = World::new();
    let mut a = with_ended(&world, &ENDS);
    let name = session_name(&world);
    goes(&world, &mut a, how);
    let ended = noted_as(&ENDS);
    let when = format!("{how:?}");
    let mut r = restored_as(&world, &name);
    settled_right(&world, &r, &ended, &when);
    let again = if how == Goes::Crash { 1 } else { 2 };
    for name in noted_as(&LIVE) {
        assert_eq!(runs(&world, name).len(), again, "{when}: {name}");
    }
    println!("{when}:\n{}", drawn(&r));
    let screen = squeezed(&drawn(&r));
    for says in [
        "had ended when spyc last saved",
        "^a R runs it again",
        ":start-held",
    ] {
        assert!(
            screen.contains(&squeezed(says)),
            "{when}: {says:?}: {}",
            drawn(&r)
        );
    }

    start_held(&world, &r, ENDS.len());
    let all = [ended, noted_as(&LIVE)].concat();
    let one_each = || all.iter().all(|name| running_of(&world, name) == 1);
    let saved = || ended_and_running(&tabs_saved_by(&world, &r)) == (0, all.len());
    // The two that wait for the go have it, and end again at once.
    let ends_again = 2;
    eventually(
        "each runs, or ended again",
        || {
            ended_and_running(&tabs_saved_by(&world, &r)) == (ends_again, all.len() - ends_again)
                || (one_each() && saved())
        },
        || format!("{:#?}\n{}", tabs_saved_by(&world, &r), r.tail()),
    );
    let counts = || -> Vec<usize> { all.iter().map(|n| runs(&world, n).len()).collect() };
    let before = counts();
    for name in &ENDS {
        assert_eq!(runs(&world, name.0).len(), 2, "{when}: {}", name.0);
    }
    crash(&mut r);
    let (r, _, number) = spyc_r_row_in(&world, &name, "hz");
    r.type_keys(&[number]);
    eventually(
        "the next restore has each back",
        || ended_and_running(&tabs_saved_by(&world, &r)) == (ends_again, all.len() - ends_again),
        || format!("{:#?}\n{}", tabs_saved_by(&world, &r), r.tail()),
    );
    std::thread::sleep(Duration::from_secs(1));
    assert_eq!(counts(), before, "{when}: started again: {}", r.tail());
    none_beside(&world, &all, &when);
    no_check_fired(&world, &when);
    end_every(&world, &all);
}

#[test]
fn however_it_ended_it_stays_so_after_a_quit() {
    stays_ended(Goes::Quit);
}

#[test]
fn however_it_ended_it_stays_so_after_a_crash() {
    stays_ended(Goes::Crash);
}

#[test]
fn however_it_ended_it_stays_so_after_the_machine_went_down() {
    stays_ended(Goes::MachineDown);
}

/// The two that end in the tests that kill a restore.
const TWO_END: [(&str, &str, &str); 2] = [ENDS[1], ENDS[5]];

/// A `spyc -r` is killed so many ms after its pick, and the next one has every tab as
/// the first save had it.
#[test]
fn a_restore_killed_at_any_moment_leaves_what_had_ended() {
    let _turn = Turn::take();
    for how in [Goes::Quit, Goes::Crash, Goes::MachineDown] {
        for ms in [0, 15, 40, 80, 140, 220, 400, 900] {
            let world = World::new();
            let mut a = with_ended(&world, &TWO_END);
            let name = session_name(&world);
            goes(&world, &mut a, how);
            let (mut r, _, number) = spyc_r_row_in(&world, &name, "hq");
            r.type_keys(&[number]);
            std::thread::sleep(Duration::from_millis(ms));
            kill_wherever_it_is(&mut r);
            let when = format!("{how:?}, {ms} ms into the restore");
            let r = restored_as(&world, &name);
            settled_right(&world, &r, &noted_as(&TWO_END), &when);
            println!("{when}: right");
            no_check_fired(&world, &when);
            end_every(&world, &noted_as(&LIVE));
        }
    }
}

/// A `spyc -r` dies at each of the points that a restore reaches
/// (`src/handover_fault.rs`), and at the first and later tabs' of each.
#[test]
fn a_restore_that_dies_at_each_point_leaves_what_had_ended() {
    let _turn = Turn::take();
    for how in [Goes::Quit, Goes::MachineDown] {
        for point in ["start.asked:1", "start.asked:2"] {
            let world = World::new();
            let mut a = with_ended(&world, &TWO_END);
            let name = session_name(&world);
            goes(&world, &mut a, how);
            let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
            let home = world.home("hq", 0);
            let mut r = Spyc::start(&world, spyc, (&home, &world.root), &["-r"], Some(point));
            let (_, number) = detach_window::judged_row(&r, &name);
            r.type_keys(&[number]);
            let when = format!("{how:?}, {point}");
            eventually(
                "the restore dies at its point",
                || r.child.try_wait().unwrap().is_some(),
                || when.clone(),
            );
            kill_wherever_it_is(&mut r);
            let r = restored_as(&world, &name);
            settled_right(&world, &r, &noted_as(&TWO_END), &when);
            end_every(&world, &noted_as(&LIVE));
        }
    }
}

/// The name of the one session saved in `world`.
fn name_in_the_save(world: &World) -> String {
    let files = std::fs::read_dir(world.state().join("spyc/sessions")).unwrap();
    let names: Vec<String> = (files.flatten())
        .filter(|e| e.path().extension().is_some_and(|x| x == "json"))
        .map(|e| serde_json::from_slice(&std::fs::read(e.path()).unwrap()).unwrap())
        .map(|v: serde_json::Value| v["name"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(names.len(), 1, "{names:?}");
    names[0].clone()
}

/// A session that a released spyc quit from (`SPYC_OLD_BIN`, else this build's):
/// what its save says had ended stays ended, and where it says nothing, as 2.4.1's
/// does, each starts again, once.
#[test]
fn a_released_spycs_session_keeps_what_its_save_says_had_ended() {
    let _turn = Turn::take();
    let released = std::env::var_os("SPYC_OLD_BIN").map(PathBuf::from);
    let released = released.unwrap_or_else(|| env!("CARGO_BIN_EXE_spyc").into());
    let ends = [ENDS[1], ENDS[3], ENDS[5]];
    let world = World::new();
    let mut a = ended_in(&world, &ends, &released);
    // 2.4.1's save has no state of a program.
    let silent = |tabs: &[serde_json::Value]| tabs.iter().all(|t| t["program_state"].is_null());
    eventually(
        "it saves that each that ends has, or can't say",
        || {
            let tabs = tabs_in_the_save(&world);
            ended_and_running(&tabs).0 == ends.len() || silent(&tabs)
        },
        || format!("{:#?}\n{}", tabs_in_the_save(&world), a.tail()),
    );
    // 2.4.1 keeps no event log named for its session.
    let name = name_in_the_save(&world);
    goes(&world, &mut a, Goes::Quit);
    let saved = tabs_in_the_save(&world);
    let states: Vec<_> = saved.iter().map(|t| t["program_state"].clone()).collect();
    println!("{}: {states:?}", released.display());
    let stay = ended_and_running(&saved).0;
    assert!(stay == ends.len() || silent(&saved), "{saved:#?}");
    let r = restored_as(&world, &name);
    let every = [noted_as(&ends), noted_as(&LIVE)].concat();
    eventually(
        "each tab is back",
        || {
            let (ended, running) = ended_and_running(&tabs_saved_by(&world, &r));
            ended + running == every.len() && ended >= stay
        },
        || format!("{:#?}\n{}", tabs_saved_by(&world, &r), drawn(&r)),
    );
    std::thread::sleep(Duration::from_secs(1));
    for noted in &every {
        let ended = stay > 0 && ends.iter().any(|(name, ..)| name == noted);
        assert_eq!(
            runs(&world, noted).len(),
            if ended { 1 } else { 2 },
            "{noted}"
        );
    }
    none_beside(&world, &every, "after a released spyc");
    end_every(&world, &every);
}

/// `spyc -r` of a session that a running spyc has is a copy. What had ended there is
/// started by no more than any tab of a copy is, and the session's own tabs stay as
/// they were.
#[test]
fn a_copy_leaves_the_sessions_own_ended_tabs_as_they_were() {
    let _turn = Turn::take();
    let world = World::new();
    let a = with_ended(&world, &TWO_END);
    let name = session_name(&world);
    let (c, _, number) = spyc_r_row_in(&world, &name, "hc");
    c.type_keys(&[number]);
    eventually(
        "the copy is saved, none of it starting",
        || {
            let tabs = tabs_saved_by(&world, &c);
            tabs.len() == 4 && (tabs.iter()).all(|t| t["program_state"] != "starting")
        },
        || format!("{:#?}\n{}", tabs_saved_by(&world, &c), drawn(&c)),
    );
    std::thread::sleep(Duration::from_secs(2));
    for tab in tabs_saved_by(&world, &c) {
        println!(
            "copy: {} {} {}",
            tab["label"], tab["program_state"], tab["copy_of"]
        );
    }
    let all = [noted_as(&TWO_END), noted_as(&LIVE)].concat();
    for noted in &all {
        println!("{noted}: {:?}", runs(&world, noted));
    }
    println!("{}", drawn(&c));
    assert_eq!(runs(&world, "b-kill").len(), 1, "a command of the copy ran");
    assert_eq!(runs(&world, "shell").len(), 1, "a command of the copy ran");
    let own = tabs_saved_by(&world, &a);
    assert_eq!(ended_and_running(&own), (2, 2), "{own:#?}");
    end_every(&world, &all);
}
