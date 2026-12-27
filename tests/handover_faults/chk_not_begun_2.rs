//! A second checker's tests of a tab saved as its start waited for a slow
//! `spyc-jar` (#2563): what a restore of part of its session leaves for the next.

use super::super::two_restores::session_file;
use super::chk_not_begun::{
    end_all, gated, marks, old_spycs, owns, r_with, record, refused, shown, waiting_with,
};
use super::*;

/// The session's record, with a project more whose directory is away: a restore
/// of the session leaves that one in the record.
fn with_a_project_away(world: &World, name: &str) {
    let mut saved = record(world, name);
    let mut away = saved["projects"][0].clone();
    away["id"] = "01a2b32c-0000-7000-8000-000000000001".into();
    for dir in ["home", "start_dir", "left_cwd"] {
        away[dir] = world.root.join("away").to_str().unwrap().into();
    }
    away["label"] = "away".into();
    away["tabs"] = serde_json::json!([]);
    saved["projects"].as_array_mut().unwrap().push(away);
    std::fs::write(session_file(world, name), saved.to_string()).unwrap();
}

/// What the second restore's user does before the first one's `spyc-jar` answers.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Then {
    Nothing,
    Restarted,
    Crashed,
}

/// A tab's start waits, its spyc is killed, and `spyc -r` restores the session
/// but for a project whose directory is away. That tab waits again, and another
/// `spyc -r` restores what the first left of the session.
fn restored_again_as_the_first_waits(then: Then) {
    let _turn = Turn::take();
    let world = world_pausing_at("none-such");
    let home = home_running(&world, STUBBORN, true);
    let (mut a, go, name) = waiting_with(&world, &home, 1, &[], gated);
    crash(&mut a);
    with_a_project_away(&world, &name);
    let vars = [("SPYC_PAUSE", "none-such")];
    let dirs = (&*world.home("hb", 0), &*world.root);
    let b = Spyc::start_with(&world, &world.root.join("bin/spyc"), dirs, &["-r"], &vars);
    let (status, number) = judged_row(&b, &name);
    println!("first row {status}");
    b.type_keys(&[number]);
    eventually(
        "the first restore saves",
        || world.saved().iter().any(|m| m.pid == Some(b.pid())),
        || b.tail(),
    );
    std::thread::sleep(Duration::from_secs(3));
    shown(
        &world,
        &name,
        "restored but for the project away, its tab waiting",
    );
    let mut c = r_with(&world, "hc", &vars);
    let (status, number) = judged_row(&c, &name);
    println!("second row {status}");
    c.type_keys(&[number]);
    std::thread::sleep(Duration::from_secs(6));
    shown(&world, &name, "what it left restored by another");
    let by_second = world.starts().len();
    println!("second refused {}: {}", refused(&c), c.tail());
    if by_second > 0 {
        match then {
            Then::Nothing => {}
            Then::Restarted => {
                restart(&c);
                started(&world, 2, &c);
                std::thread::sleep(Duration::from_secs(3));
                shown(&world, &name, "restarted there");
            }
            Then::Crashed => crash(&mut c),
        }
    }
    std::fs::write(&go, "").unwrap();
    std::thread::sleep(Duration::from_secs(8));
    shown(&world, &name, "the first one's spyc-jar answered");
    println!("first: {}", b.tail());
    let running = running_programs(&world).len();
    end_all(&world);
    println!("VERDICT {then:?}: started by the second {by_second}, running {running}");
    assert_eq!((by_second, running), (0, 1), "{then:?}");
}

#[test]
fn chk2_a_part_restored_tab_that_waits_is_the_first_restores_alone() {
    restored_again_as_the_first_waits(Then::Nothing);
}

#[test]
fn chk2_a_part_restored_tab_that_waits_isnt_restarted_beside_it() {
    restored_again_as_the_first_waits(Then::Restarted);
}

#[test]
fn chk2_a_part_restored_tab_that_waits_starts_once_the_second_restore_killed() {
    restored_again_as_the_first_waits(Then::Crashed);
}

/// The case left open: a tab restarted, spyc killed before its save, a
/// part restore by `by`, and a later one by this build.
fn open_case(by: &Path) -> (usize, usize) {
    let world = world_pausing_at("autosave");
    let mut a = one_tab_in(&world, &home_running(&world, STUBBORN, true));
    saved_as(&world, "running", &a);
    let name = session_name(&world);
    let save = fifo(&world, "autosave");
    restart(&a);
    started(&world, 2, &a);
    let again = world.starts()[1].0;
    marked_as_running(&world, again, &a);
    let held = hold(&save, "the save that would name it stands");
    crash(&mut a);
    drop(held);
    std::fs::remove_file(&save).unwrap();
    with_a_project_away(&world, &name);
    let vars = [("SPYC_PAUSE", "none-such")];
    let mut k = Spyc::start_with(
        &world,
        by,
        (&world.home("hk", 0), &world.root),
        &["-r"],
        &vars,
    );
    let (_, number) = judged_row(&k, &name);
    k.type_keys(&[number]);
    eventually("it has the tab", || owns(&world, &k, again), || k.tail());
    std::thread::sleep(Duration::from_secs(4));
    shown(&world, &name, "restored in part");
    crash(&mut k);
    let (z, status, number) = spyc_r_row_in(&world, &name, "hz");
    println!("row {status}");
    z.type_keys(&[number]);
    std::thread::sleep(Duration::from_secs(8));
    shown(&world, &name, "after the later restore");
    println!("{}", z.tail());
    let seen = (world.starts().len(), running_programs(&world).len());
    end_all(&world);
    seen
}

/// This build makes the part restore.
#[test]
fn chk2_a_restarted_tab_restored_in_part_runs_once() {
    let _turn = Turn::take();
    let seen = open_case(Path::new(env!("CARGO_BIN_EXE_spyc")));
    assert_eq!(seen, (2, 1), "(started, running)");
}

/// A released spyc makes the part restore. Says what comes of it, and asserts
/// nothing: its save takes the mark and leaves the record as it was.
#[test]
fn chk2_note_the_case_left_open() {
    let _turn = Turn::take();
    for old in old_spycs() {
        let seen = open_case(&old);
        println!("VERDICT {} (started, running) {seen:?}", old.display());
    }
}

/// A quit as the tab waits, and a tab closed as it waits: neither leaves a mark,
/// and `spyc -r` starts the tab that was quit, once.
#[test]
fn chk2_a_tab_quit_or_closed_as_it_waits_leaves_no_mark() {
    let _turn = Turn::take();
    let world = world_pausing_at("none-such");
    let (mut a, go, name) = waiting_with(&world, &world.home("ha", 1), 1, &[], gated);
    a.type_keys(b"\x01k:q\r");
    let says = |what: &str| squeezed(&a.text()).contains(what);
    eventually("spyc asks to quit", || says("quitanyway?"), || a.tail());
    a.type_keys(b"y");
    assert!(a.exit().success(), "the quit failed: {}", a.tail());
    std::fs::write(&go, "").unwrap();
    shown(&world, &name, "quit as it waited");
    assert!(marks(&world).is_empty(), "{:?}", marks(&world));
    let (r, _, number) = spyc_r_row_in(&world, &name, "hr");
    r.type_keys(&[number]);
    started(&world, 1, &r);
    std::thread::sleep(Duration::from_secs(2));
    assert_eq!(
        (world.starts().len(), refused(&r)),
        (1, false),
        "{}",
        r.tail()
    );

    let world = world_pausing_at("none-such");
    let (a, go, name) = waiting_with(&world, &world.home("ha", 1), 1, &[], gated);
    a.type_keys(b"\x01x");
    std::thread::sleep(Duration::from_secs(1));
    a.type_keys(b"y");
    eventually("its mark goes", || marks(&world).is_empty(), || a.tail());
    std::fs::write(&go, "").unwrap();
    std::thread::sleep(Duration::from_secs(3));
    shown(&world, &name, "closed as it waited");
    assert_eq!(world.starts().len(), 0, "{}", a.tail());
}

/// How long thirty tabs take to run, restored at once, and their marks to go.
#[test]
fn chk2_note_thirty_tabs() {
    let _turn = Turn::take();
    for _ in 0..3 {
        let world = world_pausing_at("none-such");
        let mut a = one_tab(&world);
        saved_as(&world, "running", &a);
        let name = session_name(&world);
        let program = world.starts()[0].0;
        let jar = jar_of_program(&world, program);
        crash(&mut a);
        kill_now(jar);
        eventually("its program ends", || !alive(program), String::new);
        let mut saved = record(&world, &name);
        let one = saved["projects"][0]["tabs"][0].clone();
        let tabs = (0..30).map(|n| {
            let mut tab = one.clone();
            tab["pane_id"] = format!("01a2b32c-0000-7000-8000-0000000001{n:02}").into();
            tab["program_state"] = "ended".into();
            for key in ["jar_socket", "jar_process", "jar_program"] {
                tab.as_object_mut().unwrap().remove(key);
            }
            tab
        });
        saved["projects"][0]["tabs"] = tabs.collect::<Vec<_>>().into();
        std::fs::write(session_file(&world, &name), saved.to_string()).unwrap();
        // `REFUTE_SPYC`: what runs spyc in its place, as on a slow disk.
        let spyc = std::env::var_os("REFUTE_SPYC");
        let spyc = spyc.unwrap_or_else(|| env!("CARGO_BIN_EXE_spyc").into());
        let r = Spyc::start_with(
            &world,
            Path::new(&spyc),
            (&world.home("hr", 0), &world.root),
            &["-r"],
            &[("SPYC_PAUSE", "none-such")],
        );
        let (_, number) = judged_row(&r, &name);
        let begun = std::time::Instant::now();
        r.type_keys(&[number]);
        started(&world, 31, &r);
        let run = begun.elapsed();
        eventually("no mark is left", || marks(&world).is_empty(), || r.tail());
        println!(
            "VERDICT 30 tabs run after {run:?}, their marks gone after {:?}",
            begun.elapsed()
        );
        end_all(&world);
    }
}
