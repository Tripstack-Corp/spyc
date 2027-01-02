//! A tab that two sessions name, each open in a spyc of its own, where what would
//! tell the first that the second runs it is late, lost or silent: a save made as
//! `^a R` looks, a crash then, a jar that doesn't answer and one that no spyc has.

use super::super::dead_owner::restore_noted;
use super::super::detach_window::Stopped;
use super::super::two_restores::session_file;
use super::chk_not_begun::{end_all, marks, record, shown};
use super::restart_never_began::{COPY, failed_twice_beside_a_copy, tab_of};
use super::restored_in_part_twice::settles;
use super::run_elsewhere::{copy_restored, refusals, refuses_beside, starts_once_that_has_gone};
use super::*;

/// A spyc whose tab's two starts failed, its session's name, and another that has
/// started the tab from [`COPY`].
fn run_by_another(world: &World) -> (Spyc, String, Spyc) {
    let (a, name, goes) = failed_twice_beside_a_copy(world);
    std::fs::write(goes, "").unwrap();
    let b = copy_restored(world);
    started(world, 1, &b);
    (a, name, b)
}

/// The other spyc has restarted the tab and saved it by the id it has since.
fn restarted_there(world: &World, b: &Spyc) {
    let was = tab_of(world, COPY).0;
    restart(b);
    started(world, 2, b);
    eventually(
        "the other session has the tab's new id",
        || {
            tab_of(world, COPY) != (was.clone(), "running".into())
                && tab_of(world, COPY).1 == "running"
        },
        || format!("{:?}\n{}", tab_of(world, COPY), b.tail()),
    );
}

/// `^a R` in `a`, held as it looks for what runs until its save of session
/// `name` says that the tab starts. What lets it go on.
fn looks_over_a_save(world: &World, a: &Spyc, name: &str) -> Gate {
    let looks = fifo(world, "start.looks");
    start_ended(a);
    let held = hold(&looks, "the restart stands as it looks");
    std::fs::remove_file(&looks).unwrap();
    eventually(
        "a save made as the restart looks",
        || tab_of(world, name).1 == "starting",
        || format!("{:?}\n{}", tab_of(world, name), a.tail()),
    );
    held
}

/// The other spyc saves too: its pane is made taller.
fn saves_too(world: &World, b: &Spyc) {
    let height = || record(world, COPY)["projects"][0]["pane_height_pct"].clone();
    let was = height();
    b.type_keys(b"\x01+");
    eventually("the other spyc saves", || height() != was, || b.tail());
}

/// The `n` programs started are all there are, and the last alone runs.
fn only_the_last_runs(world: &World, n: usize, s: &Spyc) {
    let (all, runs) = (world.starts(), running_programs(world));
    if all.len() != n {
        end_all(world);
    }
    assert_eq!((all.len(), runs), (n, vec![all[n - 1].0]), "{}", s.tail());
}

/// Both spycs save as the first's `^a R` looks: what ties its tab to the program
/// the other restarted is still there, for that look and for the next.
#[test]
fn saves_as_a_restart_looks_lose_no_tie_to_what_another_spyc_runs() {
    let _turn = Turn::take();
    let world = world_pausing_at("start.looks");
    let (a, name, b) = run_by_another(&world);
    restarted_there(&world, &b);
    let said = refusals(&world, &a);
    let held = looks_over_a_save(&world, &a, &name);
    saves_too(&world, &b);
    shown(&world, &name, "both saved as the restart looks");
    drop(held);
    eventually(
        "^a R is refused, or starts the tab",
        || refusals(&world, &a) > said || world.starts().len() > 2,
        || format!("starts {:?}\n{}", world.starts(), a.tail()),
    );
    only_the_last_runs(&world, 2, &a);
    refuses_beside(&world, (&a, &name), 2);
    starts_once_that_has_gone(&world, &a, 2);
}

/// The first spyc is killed as its `^a R` looks, both having saved: its session,
/// restored, starts nothing beside the program that the other restarted.
#[test]
fn a_crash_as_a_restart_looks_starts_nothing_another_spyc_runs() {
    let _turn = Turn::take();
    let world = world_pausing_at("start.looks");
    let (mut a, name, b) = run_by_another(&world);
    restarted_there(&world, &b);
    let held = looks_over_a_save(&world, &a, &name);
    saves_too(&world, &b);
    crash(&mut a);
    drop(held);
    shown(&world, &name, "killed as its restart looked");
    let c = restored_as(&world, &name);
    println!("{}", restore_noted(&world, &c));
    settles(&world, &c);
    only_the_last_runs(&world, 2, &c);
    end_all(&world);
}

/// Refused, the first spyc is killed, the other having restarted the tab: its
/// session, restored, starts nothing either.
#[test]
fn a_session_whose_restart_was_refused_starts_nothing_another_spyc_restarted() {
    let _turn = Turn::take();
    let world = world_pausing_at("none-such");
    let (mut a, name, b) = run_by_another(&world);
    restarted_there(&world, &b);
    refuses_beside(&world, (&a, &name), 2);
    crash(&mut a);
    let c = restored_as(&world, &name);
    println!("{}", restore_noted(&world, &c));
    settles(&world, &c);
    only_the_last_runs(&world, 2, &c);
    end_all(&world);
}

/// The jar that runs the other spyc's tab, by its pid.
fn its_jar(world: &World) -> i32 {
    let runs = world.starts()[0].0;
    let jars = world.jars();
    let its = (jars.iter()).find(|s| pid_of(s, "program_pid") == Some(runs));
    answered_pid(its.expect("the other spyc's jar"), "pid")
}

/// The other session's file and every mark go, as a cleaner or a user removes
/// them.
fn records_lost(world: &World) {
    std::fs::remove_file(session_file(world, COPY)).unwrap();
    for (mark, _) in marks(world) {
        std::fs::remove_file(mark).unwrap();
    }
}

/// `^a R` in `a` says `why` and starts nothing beside the one program.
fn refuses_saying(world: &World, a: &Spyc, why: &str) {
    let says = || (noted_by(world, a.pid()).iter()).any(|l| l.contains(why));
    start_ended(a);
    eventually(
        &format!("^a R says {why:?}, or starts the tab"),
        || says() || world.starts().len() > 1,
        || format!("starts {:?}\n{}", world.starts(), a.tail()),
    );
    only_the_last_runs(world, 1, a);
}

/// Only the jar could tell, and it doesn't answer: a wait that runs out isn't
/// that nothing runs.
#[test]
fn a_restart_starts_nothing_beside_a_jar_that_doesnt_answer() {
    let _turn = Turn::take();
    let world = world_pausing_at("none-such");
    let (a, _, _b) = run_by_another(&world);
    let jar = its_jar(&world);
    records_lost(&world);
    let stopped = Stopped::pids(vec![jar]);
    refuses_saying(&world, &a, "doesn't answer, so its program may still run");
    drop(stopped);
    refuses_saying(&world, &a, "another spyc");
    starts_once_that_has_gone(&world, &a, 1);
}

/// Only the jar could tell, and no spyc has it: its program runs all the same.
#[test]
fn a_restart_starts_nothing_beside_a_jar_no_spyc_has() {
    let _turn = Turn::take();
    let world = world_pausing_at("none-such");
    let (a, _, mut b) = run_by_another(&world);
    let runs = world.starts()[0].0;
    crash(&mut b);
    records_lost(&world);
    refuses_saying(
        &world,
        &a,
        &format!("this tab's program still runs (pid {runs})"),
    );
    starts_once_that_has_gone(&world, &a, 1);
}
