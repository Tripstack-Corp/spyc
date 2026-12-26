//! A checker's tests of `SavedTab::not_begun` (#2563), run against real
//! processes: each looks for a second start of the tab's program, or a tab
//! that should start and doesn't.

use super::super::detach_window::{Stopped, listed, spyc_r_picks};
use super::super::two_restores::{session_file, spyc_r_held_at_read};
use super::began_nothing::none_starts_beside;
use super::not_begun::killed_waiting;
use super::*;
use crate::test_programs;

/// The record of session `name`.
fn record(world: &World, name: &str) -> serde_json::Value {
    let text = std::fs::read_to_string(session_file(world, name)).unwrap();
    serde_json::from_str(&text).unwrap()
}

fn tabs_of(record: &serde_json::Value) -> Vec<serde_json::Value> {
    let projects = record["projects"].as_array().unwrap().iter();
    (projects
        .filter_map(|p| p["tabs"].as_array())
        .flatten()
        .cloned())
    .collect()
}

/// Whether a tab of session `name`'s record says that nothing had begun.
fn says(world: &World, name: &str) -> bool {
    tabs_of(&record(world, name))
        .iter()
        .any(|t| t["not_begun"] == true)
}

/// Every start mark: its file and what it says.
fn marks(world: &World) -> Vec<(PathBuf, String)> {
    (std::fs::read_dir(world.state().join("spyc/jar-tokens"))
        .into_iter()
        .flatten()
        .flatten())
    .map(|e| e.path())
    .filter(|p| p.extension().is_some_and(|x| x == "starting"))
    .map(|p| (p.clone(), std::fs::read_to_string(p).unwrap_or_default()))
    .collect()
}

/// A spyc whose `n` tabs wait for a slow `spyc-jar`, a save made meanwhile
/// that says so of each; `vars` are that spyc's alone.
fn waiting_with(
    world: &World,
    home: &Path,
    n: usize,
    vars: &[(&str, &str)],
    script: impl Fn(&Path, &Path, &Path) -> String,
) -> (Spyc, PathBuf, String) {
    let bin = world.root.join("bin");
    std::fs::create_dir(&bin).unwrap();
    let spyc = bin.join("spyc");
    copy_program(env!("CARGO_BIN_EXE_spyc"), &spyc).unwrap();
    let (asked, go) = (world.root.join("jar-asked"), world.root.join("jar-go"));
    let slow = script(&asked, &go, Path::new(env!("CARGO_BIN_EXE_spyc-jar")));
    write_program(bin.join("spyc-jar"), slow).unwrap();
    let a = Spyc::start_with(world, &spyc, (home, &world.project("alpha")), &[], vars);
    eventually(
        "spyc asks the slow spyc-jar its build",
        || asked.exists(),
        || a.tail(),
    );
    eventually(
        "a save says that no tab's start had begun anything",
        || {
            let tabs = saved_tabs(world);
            tabs.len() == n && tabs.iter().all(|t| t["not_begun"] == true)
        },
        || format!("{:?}\n{}", saved_tabs(world), a.tail()),
    );
    let name = session_name(world);
    (a, go, name)
}

fn gated(asked: &Path, go: &Path, jar: &Path) -> String {
    test_programs::gated_jar(Some(asked), go, jar)
}

/// [`waiting_with`], then its starts go on, each program named by its mark, and
/// spyc is killed before a save that names them. The session's name.
fn went_on(world: &World, home: &Path, n: usize) -> String {
    let (mut a, go, name) = waiting_with(world, home, n, &[], gated);
    let save = fifo(world, "autosave");
    std::fs::write(&go, "").unwrap();
    let held = hold(&save, "the save of the running tabs stands");
    started(world, n, &a);
    for (pid, _) in world.starts() {
        marked_as_running(world, pid, &a);
    }
    crash(&mut a);
    drop(held);
    std::fs::remove_file(&save).unwrap();
    assert!(says(world, &name), "premise: no save since");
    name
}

/// A `-r` spyc in a home of its own.
fn r_with(world: &World, home: &str, vars: &[(&str, &str)]) -> Spyc {
    let home = world.home(home, 0);
    let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
    Spyc::start_with(world, spyc, (&home, &world.root), &["-r"], vars)
}

fn owns(world: &World, r: &Spyc, program: i32) -> bool {
    (world.jars().iter()).any(|s| {
        pid_of(s, "program_pid") == Some(program) && pid_of(s, "owner_pid") == Some(r.pid())
    })
}

fn refused(r: &Spyc) -> bool {
    squeezed(&r.text()).contains("can'tberestarted")
}

/// `r` ends with each of `programs` its own or refused, or starts another.
fn settles(world: &World, r: &Spyc, programs: &[i32]) {
    eventually(
        "the -r spyc has the programs, refuses, or starts another",
        || {
            world.starts().len() > programs.len()
                || refused(r)
                || programs.iter().all(|p| owns(world, r, *p))
        },
        || format!("starts {:?}\n{}", world.starts(), r.tail()),
    );
}

fn end_all(world: &World) {
    for pid in running_programs(world) {
        kill_now(pid);
    }
}

/// Every saved session, what each tab of it says, the marks and the starts.
fn shown(world: &World, name: &str, when: &str) {
    println!("== {when} (session {name})");
    let dir = world.state().join("spyc/sessions");
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        let text = std::fs::read_to_string(e.path()).unwrap_or_default();
        let Ok(r) = serde_json::from_str::<serde_json::Value>(&text) else {
            continue;
        };
        println!(
            "  {} {} pid {}",
            e.file_name().display(),
            r["name"],
            r["pid"]
        );
        for t in tabs_of(&r) {
            println!(
                "    {} {} not_begun={} unopened={} jar={} program={}",
                t["pane_id"],
                t["program_state"],
                t["not_begun"],
                t["unopened"],
                t["jar_socket"],
                t["jar_program"]["pid"]
            );
        }
    }
    for (p, t) in marks(world) {
        let start =
            serde_json::from_str::<serde_json::Value>(&t).unwrap_or_default()["start"].clone();
        println!(
            "  mark {}: {} jar {} program {}",
            p.display(),
            start["tab"],
            start["jar"]["pid"],
            start["program"]["pid"]
        );
    }
    println!(
        "  starts {:?} running {:?}",
        world.starts(),
        running_programs(world)
    );
}

/// Two tabs whose starts went on since the save, spyc killed; the jar of the
/// first doesn't answer `spyc -r`, which keeps it for a later restore and
/// restores the rest. That later restore, with the first spyc still there or
/// gone, starts no second copy of a program that runs in that jar.
fn kept_for_a_later_restore(gone: bool, saved: bool) {
    let _turn = Turn::take();
    let world = world_pausing_at("autosave");
    let name = went_on(&world, &world.home("ha", 2), 2);
    shown(&world, &name, "spyc killed, both programs running");
    let first: PathBuf = tabs_of(&record(&world, &name))[0]["pane_id"]
        .as_str()
        .map(|id| {
            let mark = marks(&world)
                .into_iter()
                .find(|(_, t)| t.contains(id))
                .expect("its mark");
            let mark: serde_json::Value = serde_json::from_str(&mark.1).unwrap();
            mark["start"]["socket"].as_str().unwrap().into()
        })
        .unwrap();
    let programs: Vec<i32> = world.starts().into_iter().map(|(p, _)| p).collect();
    let stopped = Stopped::jars(std::slice::from_ref(&first));
    let go = fifo(&world, "restore.saved");
    let pause = if saved { "restore.saved" } else { "none-such" };
    let mut k = r_with(&world, "hk", &[("SPYC_PAUSE", pause)]);
    let number = listed(&k, &name);
    let asked = k.text().len();
    k.type_keys(&[number]);
    let held = saved.then(|| hold(&go, "it stands, its own session saved"));
    if !saved {
        eventually(
            "the restore keeps the jar that didn't answer for a later one",
            || {
                squeezed(k.text().get(asked..).unwrap_or_default())
                    .contains("keptsavedforalaterrestore")
            },
            || k.tail(),
        );
    }
    eventually(
        "that spyc saves what it restored",
        || world.saved().iter().any(|m| m.pid == Some(k.pid())),
        || k.tail(),
    );
    drop(stopped);
    shown(&world, &name, "restored but for the jar that didn't answer");
    if gone {
        crash(&mut k);
        drop(held);
        eventually(
            "every jar has no owner",
            || {
                world
                    .jars()
                    .iter()
                    .all(|j| super::super::detach_window::ownerless(j))
            },
            String::new,
        );
    }
    assert_eq!(
        world.starts().len(),
        2,
        "premise: nothing started twice yet"
    );
    let (z, status, number) = spyc_r_row_in(&world, &name, "hz");
    z.type_keys(&[number]);
    let kept = answered_pid(&first, "program_pid");
    eventually(
        "the later restore has the kept jar's program, refuses, or starts another",
        || world.starts().len() > 2 || refused(&z) || owns(&world, &z, kept),
        || format!("row {status}; starts {:?}\n{}", world.starts(), z.tail()),
    );
    std::thread::sleep(Duration::from_secs(4));
    shown(&world, &name, "after the later restore");
    println!("{}", z.tail());
    let seen = (world.starts().len(), running_programs(&world).len());
    assert_eq!(
        seen,
        (2, 2),
        "(started, running), first {programs:?}: {}",
        z.tail()
    );
}

#[test]
fn chk_a_kept_jars_program_is_not_started_again_the_first_restore_gone() {
    kept_for_a_later_restore(true, false);
}

#[test]
fn chk_a_kept_jars_program_is_not_started_again_beside_the_first_restore() {
    kept_for_a_later_restore(false, false);
}

#[test]
fn chk_a_kept_jars_program_is_not_started_again_the_first_restore_killed_as_it_saved() {
    kept_for_a_later_restore(true, true);
}

/// What is done to the tab the first restore took, before the next restore.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Then {
    Restarted,
    Closed,
    JarKilled,
}

/// Two tabs saved as they waited for a slow `spyc-jar`, their starts gone on
/// since, spyc killed. `spyc -r` takes the second back and keeps the first,
/// whose jar doesn't answer, for a later restore; `then` is done to a tab, and
/// that later `spyc -r` is made. `word` is whether the record says that
/// nothing had begun: without it, it is as an older spyc saved it.
fn a_later_restore_after(then: Then, word: bool) {
    a_later_restore_by(then, word, Path::new(env!("CARGO_BIN_EXE_spyc")));
}

/// [`a_later_restore_after`], the first restore made by `by`.
fn a_later_restore_by(then: Then, word: bool, by: &Path) {
    let _turn = Turn::take();
    let world = world_pausing_at("autosave");
    let home = world.root.join("hs");
    std::fs::create_dir(&home).unwrap();
    let note = format!("echo $$ $(pwd -P) >> {}", world.starts_file().display());
    let tab = format!("\"sh -c '{}'\"", STUBBORN.replace("NOTE", &note));
    let config = format!("[pane]\njars = true\ntabs = [{tab}, {tab}]\n");
    std::fs::write(home.join(".spycrc.toml"), config).unwrap();
    let name = went_on(&world, &home, 2);
    if !word {
        let file = session_file(&world, &name);
        let text = std::fs::read_to_string(&file).unwrap();
        let mut saved: serde_json::Value = serde_json::from_str(&text).unwrap();
        for tab in saved["projects"][0]["tabs"].as_array_mut().unwrap() {
            tab.as_object_mut().unwrap().remove("not_begun");
        }
        std::fs::write(&file, serde_json::to_vec(&saved).unwrap()).unwrap();
    }
    let id = tabs_of(&record(&world, &name))[0]["pane_id"].clone();
    let first: PathBuf = (marks(&world).into_iter())
        .filter_map(|(_, t)| serde_json::from_str::<serde_json::Value>(&t).ok())
        .find(|m| m["start"]["tab"] == id)
        .and_then(|m| m["start"]["socket"].as_str().map(PathBuf::from))
        .expect("the first tab's mark");
    let kept = answered_pid(&first, "program_pid");
    let stopped = Stopped::jars(std::slice::from_ref(&first));
    let vars = [("SPYC_PAUSE", "none-such")];
    let mut k = Spyc::start_with(
        &world,
        by,
        (&world.home("hk", 0), &world.root),
        &["-r"],
        &vars,
    );
    let number = listed(&k, &name);
    let asked = k.text().len();
    k.type_keys(&[number]);
    eventually(
        "the restore keeps the jar that didn't answer for a later one",
        || {
            squeezed(k.text().get(asked..).unwrap_or_default())
                .contains("keptsavedforalaterrestore")
        },
        || k.tail(),
    );
    let other = (world.starts().into_iter().map(|(p, _)| p))
        .find(|p| *p != kept)
        .unwrap();
    eventually("it has the other", || owns(&world, &k, other), || k.tail());
    std::thread::sleep(Duration::from_secs(4));
    shown(
        &world,
        &name,
        &format!("{then:?}, word {word}: restored but for the first"),
    );
    drop(stopped);
    let (mut ran, mut running) = (2, 2);
    match then {
        Then::Restarted => {
            restart(&k);
            started(&world, 3, &k);
            ran = 3;
        }
        Then::Closed => {
            k.type_keys(b"\x01x");
            std::thread::sleep(Duration::from_secs(1));
            println!("closing: {}", k.tail());
            k.type_keys(b"y");
            eventually("the other's program ends", || !alive(other), || k.tail());
            running = 1;
        }
        Then::JarKilled => kill_now(answered_pid(&first, "pid")),
    }
    std::thread::sleep(Duration::from_secs(4));
    shown(&world, &name, "before the later restore");
    let (z, status, number) = spyc_r_row_in(&world, &name, "hz");
    println!("row {status}");
    z.type_keys(&[number]);
    std::thread::sleep(Duration::from_secs(8));
    shown(&world, &name, "after the later restore");
    println!("later restore: {}", z.tail());
    println!("first restore: {}", k.tail());
    let seen = (world.starts().len(), running_programs(&world).len());
    end_all(&world);
    let _ = k.child.kill();
    println!(
        "VERDICT {then:?} word {word}: (started, running) {seen:?}, expected {:?}",
        (ran, running)
    );
    assert_eq!(
        seen,
        (ran, running),
        "(started, running) {then:?} word {word}"
    );
}

#[test]
fn chk_r_a_tab_restarted_since_a_part_restore_starts_no_second() {
    a_later_restore_after(Then::Restarted, true);
}

#[test]
fn chk_r_a_tab_restarted_since_a_part_restore_as_before() {
    a_later_restore_after(Then::Restarted, false);
}

#[test]
fn chk_r_a_tab_closed_since_a_part_restore_stays_closed() {
    a_later_restore_after(Then::Closed, true);
}

#[test]
fn chk_r_a_tab_closed_since_a_part_restore_as_before() {
    a_later_restore_after(Then::Closed, false);
}

#[test]
fn chk_r_a_kept_jar_killed_leaves_its_program_the_only_one() {
    a_later_restore_after(Then::JarKilled, true);
}

#[test]
fn chk_r_a_kept_jar_killed_as_before() {
    a_later_restore_after(Then::JarKilled, false);
}

/// The spyc is killed as its start asks the jar (`start.asked`), and one of the
/// session's projects has lost its directory: `spyc -r` takes the jar back and
/// leaves the rest in the record. The next `-r` of that record, its directory
/// back, starts nothing beside the program.
fn restored_in_part(point: Option<&str>, hold_saved: bool) {
    let _turn = Turn::take();
    let world = world_pausing_at("autosave");
    let home = home_running(&world, STUBBORN, true);
    let name = if let Some(point) = point {
        let (mut a, go, name) =
            waiting_with(&world, &home, 1, &[("SPYC_HANDOVER_FAULT", point)], gated);
        std::fs::write(&go, "").unwrap();
        a.killed_at(&world, point);
        name
    } else {
        went_on(&world, &home, 1)
    };
    assert!(says(&world, &name), "premise: no save since");
    let file = session_file(&world, &name);
    let mut saved = record(&world, &name);
    let mut away = saved["projects"][0].clone();
    let id = away["id"].as_str().unwrap().to_string();
    let flipped = if id.ends_with('0') { "1" } else { "0" };
    away["id"] = format!("{}{flipped}", &id[..id.len() - 1]).into();
    let gone = world.root.join("away");
    for dir in ["home", "start_dir", "left_cwd"] {
        away[dir] = gone.to_str().unwrap().into();
    }
    away["tabs"] = serde_json::json!([]);
    saved["projects"].as_array_mut().unwrap().push(away);
    std::fs::write(&file, serde_json::to_vec(&saved).unwrap()).unwrap();
    shown(&world, &name, "spyc killed in the start");
    let go = fifo(&world, "restore.saved");
    let pause = if hold_saved {
        "restore.saved"
    } else {
        "none-such"
    };
    let mut y = r_with(&world, "hy", &[("SPYC_PAUSE", pause)]);
    let (_, number) = judged_row(&y, &name);
    spyc_r_picks(&world, &y, number);
    let held = hold_saved.then(|| hold(&go, "it stands, its own session saved"));
    started(&world, 1, &y);
    let program = world.starts()[0].0;
    if !hold_saved {
        eventually(
            "the restoring spyc's own save names the program",
            || {
                saved_tabs(&world)
                    .iter()
                    .any(|t| t["jar_program"]["pid"] == program)
            },
            || format!("{:?}\n{}", saved_tabs(&world), y.tail()),
        );
        std::thread::sleep(Duration::from_secs(3));
    }
    shown(&world, &name, "restored in part");
    std::fs::create_dir(&gone).unwrap();
    crash(&mut y);
    drop(held);
    let (z, status, number) = spyc_r_row_in(&world, &name, "hz");
    println!("row {status}");
    z.type_keys(&[number]);
    std::thread::sleep(Duration::from_secs(6));
    shown(&world, &name, "after the next restore");
    let seen = (world.starts().len(), running_programs(&world).len());
    end_all(&world);
    assert_eq!(seen, (1, 1), "(started, running): {}", z.tail());
}

#[test]
fn chk_a_part_restored_session_starts_nothing_twice_killed_as_it_asks() {
    restored_in_part(Some("start.asked:1"), false);
}

#[test]
fn chk_a_part_restored_session_starts_nothing_twice_killed_once_it_runs() {
    restored_in_part(None, false);
}

#[test]
fn chk_a_part_restored_session_killed_as_it_saved_starts_nothing_twice() {
    restored_in_part(None, true);
}

#[test]
fn chk_a_part_restored_session_killed_as_it_asks_and_as_it_saved_starts_nothing_twice() {
    restored_in_part(Some("start.asked:1"), true);
}

/// Two `spyc -r` of the session at once: one stands with it read while the
/// other starts the tab, and is killed before its own save or lives on.
fn two_at_once(killed: bool, jars: bool) {
    let _turn = Turn::take();
    let world = world_pausing_at("none-such");
    let name = killed_waiting(&world, &home_running(&world, STUBBORN, true));
    let pauses = world.root.join("rp");
    std::fs::create_dir(&pauses).unwrap();
    let read = pauses.join("restore.read");
    let made = std::process::Command::new(crate::fork_lock::tool("mkfifo"))
        .arg(&read)
        .fork_status();
    assert!(made.unwrap().success());
    let x = spyc_r_held_at_read(&world, &pauses);
    let (_, number) = judged_row(&x, &name);
    x.type_keys(&[number]);
    let gate = hold(&read, "the first restore stands with the session read");
    let go = fifo(&world, "restore.started");
    let home = world.root.join("hy");
    std::fs::create_dir(&home).unwrap();
    std::fs::write(
        home.join(".spycrc.toml"),
        format!("[pane]\njars = {jars}\n"),
    )
    .unwrap();
    let mut y = Spyc::start_with(
        &world,
        Path::new(env!("CARGO_BIN_EXE_spyc")),
        (&home, &world.root),
        &["-r"],
        &[("SPYC_PAUSE", "restore.started")],
    );
    let (_, number) = judged_row(&y, &name);
    y.type_keys(&[number]);
    let held = hold(&go, "the second stands before its save, the tab started");
    started(&world, 1, &y);
    let program = world.starts()[0].0;
    if jars {
        marked_as_running(&world, program, &y);
    }
    if killed {
        let jar = jars.then(|| jar_of_program(&world, program));
        crash(&mut y);
        if let Some(jar) = jar {
            kill_now(jar);
        }
    }
    drop(held);
    std::fs::remove_file(&go).unwrap();
    shown(&world, &name, "the second restore's start made");
    drop(gate);
    eventually(
        "the first restore lands",
        || {
            refused(&x)
                || world.starts().len() > 1
                || world.saved().iter().any(|m| m.pid == Some(x.pid()))
        },
        || x.tail(),
    );
    std::thread::sleep(Duration::from_secs(2));
    shown(&world, &name, "both restores made");
    let seen = (world.starts().len(), running_programs(&world).len());
    drop(x);
    drop(y);
    let (z, _, number) = spyc_r_row_in(&world, &name, "hz");
    z.type_keys(&[number]);
    settles(&world, &z, &[program]);
    let last = (world.starts().len(), running_programs(&world).len());
    end_all(&world);
    assert_eq!(
        (seen, last),
        ((1, 1), (1, 1)),
        "(started, running): {}",
        z.tail()
    );
}

#[test]
fn chk_two_restores_at_once_start_one() {
    two_at_once(false, true);
}

#[test]
fn chk_two_restores_at_once_the_winner_killed_start_one() {
    two_at_once(true, true);
}

#[test]
fn chk_two_restores_at_once_the_winner_killed_with_jars_off_start_one() {
    two_at_once(true, false);
}

/// Both let go at one moment, five times over.
#[test]
fn chk_two_restores_racing_start_one() {
    let _turn = Turn::take();
    for round in 0..5 {
        let world = world_pausing_at("none-such");
        let name = killed_waiting(&world, &world.home("ha", 1));
        let mut spycs = Vec::new();
        let mut gates = Vec::new();
        for (home, dir) in [("h1", "p1"), ("h2", "p2")] {
            let pauses = world.root.join(dir);
            std::fs::create_dir(&pauses).unwrap();
            let read = pauses.join("restore.read");
            let made = std::process::Command::new(crate::fork_lock::tool("mkfifo"))
                .arg(&read)
                .fork_status();
            assert!(made.unwrap().success());
            let vars = [
                ("SPYC_PAUSE", "restore.read"),
                ("SPYC_PAUSE_DIR", pauses.to_str().unwrap()),
            ];
            let r = r_with(&world, home, &vars);
            let (_, number) = judged_row(&r, &name);
            r.type_keys(&[number]);
            gates.push(hold(&read, "a restore stands with the session read"));
            spycs.push(r);
        }
        drop(gates);
        started(&world, 1, &spycs[0]);
        eventually(
            "both restores save",
            || {
                spycs
                    .iter()
                    .all(|s| world.saved().iter().any(|m| m.pid == Some(s.pid())))
            },
            || format!("{}\n{}", spycs[0].tail(), spycs[1].tail()),
        );
        std::thread::sleep(Duration::from_secs(1));
        assert_eq!(world.starts().len(), 1, "round {round}");
    }
}

/// `-r` beside the spyc that still waits: a copy, which starts nothing; the
/// first spyc's own start then goes on, once.
#[test]
fn chk_a_restore_beside_the_living_spyc_starts_nothing() {
    let _turn = Turn::take();
    let world = world_pausing_at("none-such");
    let (a, go, name) = waiting_with(&world, &world.home("ha", 1), 1, &[], gated);
    let (r, status, number) = spyc_r_row_in(&world, &name, "hr");
    println!("row {status}");
    spyc_r_picks(&world, &r, number);
    assert!(
        says(&world, &name),
        "the copy took the word off another spyc's record"
    );
    std::fs::write(&go, "").unwrap();
    started(&world, 1, &a);
    let program = world.starts()[0].0;
    eventually(
        "the first spyc has it",
        || owns(&world, &a, program),
        || a.tail(),
    );
    std::thread::sleep(Duration::from_secs(2));
    assert_eq!(world.starts().len(), 1, "{}", r.tail());
}

/// The mark of the program that runs, its content cut short.
#[test]
fn chk_a_mark_cut_short_still_overrules_the_save() {
    marks_spoilt(|_, marks| {
        for (path, text) in marks {
            std::fs::write(path, &text[..text.len() / 2]).unwrap();
        }
    });
}

/// The mark emptied, as a crash of the machine's disk can leave one.
#[test]
fn chk_an_empty_mark_still_overrules_the_save() {
    marks_spoilt(|_, marks| {
        for (path, _) in marks {
            std::fs::write(path, "").unwrap();
        }
    });
}

/// The marks' directory can't be listed.
#[test]
fn chk_marks_that_cant_be_listed_overrule_the_save() {
    use std::os::unix::fs::PermissionsExt;
    marks_spoilt(|world, _| {
        let dir = world.state().join("spyc/jar-tokens");
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o300)).unwrap();
    });
}

/// A program that runs, its jar killed, the start's marks spoilt by `spoil`:
/// `spyc -r` starts none beside it.
fn marks_spoilt(spoil: impl Fn(&World, &[(PathBuf, String)])) {
    let _turn = Turn::take();
    let world = world_pausing_at("autosave");
    let name = went_on(&world, &home_running(&world, STUBBORN, true), 1);
    let program = world.starts()[0].0;
    kill_now(jar_of_program(&world, program));
    assert!(alive(program), "premise: the program runs on");
    let marks = marks(&world);
    assert!(!marks.is_empty(), "premise: a mark");
    spoil(&world, &marks);
    none_starts_beside(&world, &name, program);
}

/// The sessions' directory can't be written as `-r` restores: the tab is
/// refused, and a later restore starts at most one.
#[test]
fn chk_a_record_that_cant_be_written_starts_nothing() {
    use std::os::unix::fs::PermissionsExt;
    let _turn = Turn::take();
    let world = world_pausing_at("none-such");
    let name = killed_waiting(&world, &world.home("ha", 1));
    let sessions = world.state().join("spyc/sessions");
    let mode = |m| std::fs::set_permissions(&sessions, std::fs::Permissions::from_mode(m)).unwrap();
    let (mut r, _, number) = spyc_r_row_in(&world, &name, "hr");
    mode(0o500);
    r.type_keys(&[number]);
    std::thread::sleep(Duration::from_secs(4));
    println!("{}", r.tail());
    let started_then = world.starts().len();
    shown(&world, &name, "restored with the directory read-only");
    crash(&mut r);
    mode(0o700);
    let (z, _, number) = spyc_r_row_in(&world, &name, "hz");
    z.type_keys(&[number]);
    eventually(
        "it refuses, or starts",
        || refused(&z) || !world.starts().is_empty(),
        || z.tail(),
    );
    std::thread::sleep(Duration::from_secs(1));
    println!("then: starts {:?} refused {}", world.starts(), refused(&z));
    assert_eq!(started_then, 0);
    assert_eq!(
        (world.starts().len(), refused(&z)),
        (1, false),
        "{}",
        z.tail()
    );
}

/// The claim is won and the record can't be written: the tab is refused, and a
/// later restore starts it once.
#[test]
fn chk_a_claimed_record_that_cant_be_written_starts_nothing() {
    use std::os::unix::fs::PermissionsExt;
    let _turn = Turn::take();
    let world = world_pausing_at("none-such");
    let name = killed_waiting(&world, &world.home("ha", 1));
    let sessions = world.state().join("spyc/sessions");
    std::fs::create_dir_all(sessions.join("claims")).unwrap();
    let mode = |m| std::fs::set_permissions(&sessions, std::fs::Permissions::from_mode(m)).unwrap();
    let (mut r, _, number) = spyc_r_row_in(&world, &name, "hr");
    mode(0o500);
    r.type_keys(&[number]);
    std::thread::sleep(Duration::from_secs(5));
    let first = (world.starts().len(), refused(&r));
    shown(&world, &name, "claimed, the directory read-only");
    println!("{}", r.tail());
    crash(&mut r);
    mode(0o700);
    let (z, _, number) = spyc_r_row_in(&world, &name, "hz");
    z.type_keys(&[number]);
    std::thread::sleep(Duration::from_secs(5));
    shown(&world, &name, "then");
    assert_eq!(first, (0, true));
    assert_eq!(
        (world.starts().len(), refused(&z)),
        (1, false),
        "{}",
        z.tail()
    );
}

/// Another tab's mark, of a program that runs, keeps no tab from starting.
#[test]
fn chk_another_tabs_mark_keeps_none_from_starting() {
    let _turn = Turn::take();
    let world = world_pausing_at("none-such");
    let name = killed_waiting(&world, &world.home("ha", 1));
    let dir = world.state().join("spyc/jar-tokens");
    std::fs::create_dir_all(&dir).unwrap();
    let mark = serde_json::json!({
        "pid": std::process::id(), "started": 5,
        "start": {"tab": "01a2b32c-0000-7000-8000-000000000001", "program": {"pid": 1, "started": 5}},
    });
    std::fs::write(dir.join(".0123456789abcdef.starting"), mark.to_string()).unwrap();
    let r = restored_as(&world, &name);
    eventually(
        "it refuses, or starts",
        || refused(&r) || !world.starts().is_empty(),
        || r.tail(),
    );
    assert!(!refused(&r), "{}", r.tail());
}

/// A save made once the start has gone to its jar doesn't say so.
#[test]
fn chk_a_save_made_once_the_start_goes_to_its_jar_doesnt_say_so() {
    let _turn = Turn::take();
    let world = world_pausing_at("jar-spawned");
    let stands = fifo(&world, "jar-spawned");
    let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
    let _ = std::process::Command::new(spyc)
        .arg("--version")
        .fork_output();
    let home = world.home("ha", 1);
    let a = Spyc::start(&world, spyc, (&home, &world.project("alpha")), &[], None);
    let gate = hold(&stands, "the start stands, its jar started");
    std::fs::remove_dir_all(world.state().join("spyc/sessions")).unwrap_or_default();
    a.type_keys(b"\x01kj");
    eventually(
        "a save since",
        || !saved_tabs(&world).is_empty(),
        || a.tail(),
    );
    let tabs = saved_tabs(&world);
    drop(gate);
    assert_eq!(tabs[0]["program_state"], "starting", "premise: {tabs:?}");
    assert!(tabs[0]["not_begun"].is_null(), "{tabs:?}");
}

/// With jars off no save says so, whenever it is made.
#[test]
fn chk_with_jars_off_no_save_says_so() {
    let _turn = Turn::take();
    let world = world_pausing_at("autosave.writing");
    let writing = fifo(&world, "autosave.writing");
    let home = home_running(&world, "NOTE; exec cat", false);
    let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
    let a = Spyc::start(&world, spyc, (&home, &world.project("alpha")), &[], None);
    drop(hold(&writing, "its first save stands"));
    std::fs::remove_file(&writing).unwrap();
    let mut said = false;
    for _ in 0..100 {
        said |= saved_tabs(&world).iter().any(|t| !t["not_begun"].is_null());
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(
        !saved_tabs(&world).is_empty(),
        "premise: saved; {}",
        a.tail()
    );
    assert!(!said, "{:?}", saved_tabs(&world));
}

/// `spyc -r` in a jar of its own, watched by a `spyc attach`, and a second
/// `-r` at once: one program.
#[test]
fn chk_a_restore_beside_an_attach_starts_one() {
    let _turn = Turn::take();
    let world = world_pausing_at("none-such");
    let name = killed_waiting(&world, &world.home("ha", 1));
    let mut r = restored_as(&world, &name);
    started(&world, 1, &r);
    std::thread::sleep(Duration::from_secs(2));
    r.type_keys(b"\x01k\x04");
    std::thread::sleep(Duration::from_secs(4));
    println!("^d: {}", r.tail());
    let home = world.home("hz", 0);
    let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
    let b = Spyc::start(&world, spyc, (&home, &world.root), &["attach", &name], None);
    std::thread::sleep(Duration::from_secs(4));
    println!("attach: {}", b.tail());
    let c = r_with(&world, "hc", &[("SPYC_PAUSE", "none-such")]);
    std::thread::sleep(Duration::from_secs(3));
    println!("-r beside it: {}", c.tail());
    if squeezed(&c.text()).contains(&name) {
        let number = listed(&c, &name);
        c.type_keys(&[number]);
        std::thread::sleep(Duration::from_secs(4));
    }
    shown(&world, &name, "-r beside an attach");
    println!("-r then: {}", c.tail());
    let seen = (world.starts().len(), running_programs(&world).len());
    let _ = r.child.kill();
    assert_eq!(seen, (1, 1));
}

/// A mark no one can read, of no tab here, keeps the tab from starting.
#[test]
fn chk_note_a_strange_mark_beside_a_tab_that_should_start() {
    let _turn = Turn::take();
    let world = world_pausing_at("none-such");
    let name = killed_waiting(&world, &world.home("ha", 1));
    let dir = world.state().join("spyc/jar-tokens");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join(".0123456789abcdef.starting"), "").unwrap();
    let r = restored_as(&world, &name);
    eventually(
        "it refuses, or starts",
        || refused(&r) || !world.starts().is_empty(),
        || r.tail(),
    );
    println!(
        "a strange mark: refused {} starts {:?}",
        refused(&r),
        world.starts()
    );
}

/// The first spyc-jar, its start marked, stands still while `-r` restores the
/// tab, and goes on afterwards: one program in all.
fn slow_jar_goes_on(point: &'static str) {
    let _turn = Turn::take();
    let world = world_pausing_at("autosave").jars_pausing_at(point);
    let home = world.home("ha", 1);
    let (mut a, go, name) = waiting_with(&world, &home, 1, &[], gated);
    let jars = world.pause_fifo();
    std::fs::write(&go, "").unwrap();
    let gate = hold(&jars, "the first jar stands");
    std::fs::remove_file(&jars).unwrap();
    crash(&mut a);
    shown(&world, &name, "spyc killed, its jar standing");
    let r = restored_as(&world, &name);
    std::thread::sleep(Duration::from_secs(5));
    shown(&world, &name, "restored, the first jar still standing");
    println!("refused {}\n{}", refused(&r), r.tail());
    drop(gate);
    eventually(
        "the tab runs, or is refused",
        || refused(&r) || !world.starts().is_empty(),
        || r.tail(),
    );
    std::thread::sleep(Duration::from_secs(5));
    shown(&world, &name, "the first jar let go on");
    assert_eq!(
        (world.starts().len(), refused(&r)),
        (1, false),
        "{}",
        r.tail()
    );
}

#[test]
fn chk_a_first_jar_slow_at_its_lock_starts_no_second() {
    slow_jar_goes_on("lock-taken");
}

/// The jar stands in its loader: a `spyc-jar` that has noted its pid and not
/// yet run anything of its own.
#[test]
fn chk_a_first_jar_still_loading_starts_no_second() {
    let _turn = Turn::take();
    let world = world_pausing_at("autosave");
    let home = world.home("ha", 1);
    let (loading, load) = (world.root.join("loading"), world.root.join("load"));
    let script = |asked: &Path, go: &Path, jar: &Path| {
        let slow = test_programs::jar_starting_on_go(&loading, &load, &world.root, jar);
        let real = world.root.join("bin/real-jar");
        write_program(&real, slow).unwrap();
        gated(asked, go, &real)
    };
    let (mut a, go, name) = waiting_with(&world, &home, 1, &[], script);
    std::fs::write(&go, "").unwrap();
    eventually("the first jar loads", || loading.exists(), || a.tail());
    crash(&mut a);
    shown(&world, &name, "spyc killed, its jar loading");
    let r = restored_as(&world, &name);
    std::thread::sleep(Duration::from_secs(5));
    shown(&world, &name, "restored, the first jar still loading");
    println!("refused {}\n{}", refused(&r), r.tail());
    let seen = world.starts().len();
    std::fs::write(&load, "").unwrap();
    std::thread::sleep(Duration::from_secs(8));
    shown(&world, &name, "the first jar let go on");
    println!("refused {}\n{}", refused(&r), r.tail());
    assert!(
        seen <= 1 && world.starts().len() <= 1,
        "{:?}",
        world.starts()
    );
}

/// `^a R` on the tab that waits, then its first start let go: one program, and
/// what the record says of each.
#[test]
fn chk_a_restart_of_a_waiting_tab_starts_one() {
    let _turn = Turn::take();
    let world = world_pausing_at("none-such");
    let (mut a, go, name) = waiting_with(&world, &world.home("ha", 1), 1, &[], gated);
    a.type_keys(b"\x01R");
    std::thread::sleep(Duration::from_secs(1));
    a.type_keys(b"y");
    std::thread::sleep(Duration::from_secs(4));
    shown(&world, &name, "^a R as it waits");
    println!("{}", a.tail());
    std::fs::write(&go, "").unwrap();
    std::thread::sleep(Duration::from_secs(4));
    shown(&world, &name, "its spyc-jar answers");
    let before = world.starts().len();
    crash(&mut a);
    let r = restored_as(&world, &name);
    std::thread::sleep(Duration::from_secs(5));
    shown(&world, &name, "restored");
    println!("refused {}\n{}", refused(&r), r.tail());
    assert!(before <= 1 && running_programs(&world).len() <= 1);
}

/// `^d` as the tab waits: no record says so once the session is handed on.
#[test]
fn chk_a_detach_of_a_waiting_tab_says_so_no_more() {
    let _turn = Turn::take();
    let world = world_pausing_at("none-such");
    let (a, go, name) = waiting_with(&world, &world.home("ha", 1), 1, &[], gated);
    a.type_keys(b"\x01k\x04");
    std::thread::sleep(Duration::from_secs(4));
    shown(&world, &name, "^d as it waits");
    std::fs::write(&go, "").unwrap();
    std::thread::sleep(Duration::from_secs(6));
    shown(&world, &name, "its spyc-jar answers");
    println!("{}", a.tail());
    assert!(world.starts().len() <= 1, "{:?}", world.starts());
}

/// The released binaries to drive, `REFUTE_OLD`'s colon-separated directories.
fn old_spycs() -> Vec<PathBuf> {
    let dirs = std::env::var("REFUTE_OLD").unwrap_or_default();
    dirs.split(':')
        .filter(|d| !d.is_empty())
        .map(|d| Path::new(d).join("spyc"))
        .collect()
}

fn old_restore(world: &World, exe: &Path, name: &str) -> Spyc {
    let home = world.home("ho", 0);
    let vars = [("SPYC_PAUSE", "none-such")];
    let r = Spyc::start_with(world, exe, (&home, &world.root), &["-r"], &vars);
    let (_, number) = judged_row(&r, name);
    r.type_keys(&[number]);
    r
}

/// A 3.0 spyc restores the session, saves it, and is killed; this build
/// restores what it saved. With nothing begun, neither starts anything; with a
/// program that runs, its jar killed, none starts beside it.
#[test]
fn chk_a_released_spyc_between_starts_nothing_twice() {
    let olds = old_spycs();
    if olds.is_empty() {
        println!("not run: REFUTE_OLD names no released spyc");
    }
    for old in olds {
        for ran in [false, true] {
            let _turn = Turn::take();
            let world = world_pausing_at("autosave");
            let home = home_running(&world, STUBBORN, true);
            let name = if ran {
                let name = went_on(&world, &home, 1);
                kill_now(jar_of_program(&world, world.starts()[0].0));
                name
            } else {
                killed_waiting(&world, &home)
            };
            let mut o = old_restore(&world, &old, &name);
            eventually(
                "the released spyc restores the session and saves it",
                || world.saved().iter().any(|m| m.pid == Some(o.pid())),
                || o.tail(),
            );
            std::thread::sleep(Duration::from_secs(4));
            shown(
                &world,
                &name,
                &format!(
                    "{} restored it, ran {ran}, refused {}",
                    old.display(),
                    refused(&o)
                ),
            );
            let by_old = world.starts().len();
            crash(&mut o);
            let (z, _, number) = spyc_r_row_in(&world, &name, "hz");
            z.type_keys(&[number]);
            eventually(
                "this build restores what it saved",
                || world.saved().iter().any(|m| m.pid == Some(z.pid())),
                || z.tail(),
            );
            std::thread::sleep(Duration::from_secs(3));
            shown(
                &world,
                &name,
                &format!("this build then, refused {}", refused(&z)),
            );
            let seen = (by_old, world.starts().len());
            end_all(&world);
            let one = usize::from(ran);
            assert_eq!(
                seen,
                (one, one),
                "{} ran {ran}: {}",
                old.display(),
                z.tail()
            );
        }
    }
}

/// A released spyc makes the part restore, which leaves the word it doesn't
/// know in the record; this build makes the later one.
#[test]
fn chk_o_a_tab_restarted_in_a_released_spyc_starts_no_second() {
    let olds = old_spycs();
    let Some(old) = olds.last() else {
        println!("not run: REFUTE_OLD names no released spyc");
        return;
    };
    a_later_restore_by(Then::Restarted, true, old);
}

/// Two projects, each with a tab saved as it waited for a slow `spyc-jar`,
/// their starts gone on since and spyc killed. The second project's directory
/// is away as `spyc -r` brings the first back: the record then lists the second
/// project's tab alone, as its mark says, and says of none that nothing had
/// begun, so a later `spyc -r` starts no second copy.
#[test]
fn chk_a_project_away_leaves_a_record_that_says_so_of_no_tab() {
    let _turn = Turn::take();
    let world = world_pausing_at("autosave");
    let name = went_on(&world, &world.home("ha", 2), 2);
    let file = session_file(&world, &name);
    let mut saved = record(&world, &name);
    let away = world.root.join("away");
    let mut second = saved["projects"][0].clone();
    let id = second["id"].as_str().unwrap().to_string();
    let last = if id.ends_with('0') { "1" } else { "0" };
    second["id"] = format!("{}{last}", &id[..id.len() - 1]).into();
    for dir in ["home", "start_dir", "left_cwd"] {
        second[dir] = away.to_str().unwrap().into();
    }
    second["label"] = "away".into();
    let tabs = saved["projects"][0]["tabs"].as_array_mut().unwrap();
    let mut moved = tabs.pop().unwrap();
    let id_away = moved["pane_id"].clone();
    moved["cwd"] = away.to_str().unwrap().into();
    second["tabs"] = serde_json::json!([moved]);
    saved["projects"].as_array_mut().unwrap().push(second);
    std::fs::write(&file, serde_json::to_vec(&saved).unwrap()).unwrap();
    shown(&world, &name, "spyc killed, both programs running");
    let k = r_with(&world, "hk", &[("SPYC_PAUSE", "none-such")]);
    let (_, number) = judged_row(&k, &name);
    spyc_r_picks(&world, &k, number);
    std::thread::sleep(Duration::from_secs(5));
    shown(&world, &name, "restored but for the project away");
    let left = tabs_of(&record(&world, &name));
    assert_eq!(left.len(), 1, "{left:?}");
    assert_eq!(left[0]["pane_id"], id_away, "{left:?}");
    assert_eq!(left[0]["program_state"], "running", "{left:?}");
    assert!(left[0]["not_begun"].is_null(), "{left:?}");
    assert_eq!(world.starts().len(), 2);
}
