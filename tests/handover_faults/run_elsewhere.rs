//! A tab that two sessions name, each open in a spyc of its own: nothing of it
//! runs in the first, and the second has started it. `^a R` in the first starts no
//! second program: it says that another spyc runs the tab, and starts it once that
//! program has ended.

use super::super::dead_owner::restore_noted;
use super::chk_not_begun::{end_all, r_with, shown};
use super::restart_never_began::{COPY, copied, failed_twice_beside_a_copy, tab_of};
use super::restored_in_part_twice::settles;
use super::*;

/// What `^a R` says of a tab that another spyc runs.
const REFUSED: &str = "another spyc runs this tab's program";

/// How often spyc `s` has noted [`REFUSED`].
pub fn refusals(world: &World, s: &Spyc) -> usize {
    let noted = noted_by(world, s.pid());
    noted.iter().filter(|l| l.contains(REFUSED)).count()
}

/// A spyc beside the one that runs, [`COPY`] restored in it.
pub fn copy_restored(world: &World) -> Spyc {
    let b = r_with(world, "hb", &[("SPYC_PAUSE", "none-such")]);
    let (_, number) = judged_row(&b, COPY);
    b.type_keys(&[number]);
    println!("{}", restore_noted(world, &b));
    settles(world, &b);
    // The page that asked for has the keys until it closes.
    b.wait_drawn("[EOF]");
    b.type_keys(b"q");
    b
}

/// `^a R` in `a` is refused beside `runs`, the last of the `n` programs started,
/// and the tab of its session `name` is the one it was.
pub fn refuses_beside(world: &World, (a, name): (&Spyc, &str), n: usize) {
    let (before, said) = (tab_of(world, name).0, refusals(world, a));
    let runs = world.starts()[n - 1].0;
    assert!(alive(runs), "premise: the other spyc's runs");
    start_ended(a);
    eventually(
        "^a R is refused, or starts the tab",
        || refusals(world, a) > said || world.starts().len() > n,
        || format!("starts {:?}\n{}", world.starts(), a.tail()),
    );
    let (all, running) = (world.starts().len(), running_programs(world));
    if all > n {
        end_all(world);
    }
    assert_eq!((all, running), (n, vec![runs]), "{}", a.tail());
    eventually(
        "the refused tab is saved by the id it had",
        || tab_of(world, name) == (before.clone(), "ended".to_string()),
        || format!("{:?}, was {before}\n{}", tab_of(world, name), a.tail()),
    );
}

/// The last of the `n` programs started ends, and `^a R` in `a` starts the tab.
pub fn starts_once_that_has_gone(world: &World, a: &Spyc, n: usize) {
    kill_now(world.starts()[n - 1].0);
    start_ended(a);
    started(world, n + 1, a);
    let running = running_programs(world);
    assert_eq!(running, vec![world.starts()[n].0], "{}", a.tail());
    end_all(world);
}

/// The tab's two starts failed in the first spyc.
#[test]
fn a_restart_after_one_that_never_began_starts_nothing_another_spyc_runs() {
    let _turn = Turn::take();
    let world = world_pausing_at("none-such");
    let (a, name, goes) = failed_twice_beside_a_copy(&world);
    std::fs::write(goes, "").unwrap();
    let b = copy_restored(&world);
    started(&world, 1, &b);
    shown(
        &world,
        &name,
        "the other session's spyc has started the tab",
    );
    refuses_beside(&world, (&a, &name), 1);
    refuses_beside(&world, (&a, &name), 1);
    starts_once_that_has_gone(&world, &a, 1);
}

/// The other spyc has restarted the tab since, which has an id of its own there.
#[test]
fn a_restart_starts_nothing_another_spyc_has_restarted() {
    let _turn = Turn::take();
    let world = world_pausing_at("none-such");
    let (a, name, goes) = failed_twice_beside_a_copy(&world);
    std::fs::write(goes, "").unwrap();
    let b = copy_restored(&world);
    started(&world, 1, &b);
    restart(&b);
    started(&world, 2, &b);
    refuses_beside(&world, (&a, &name), 2);
    starts_once_that_has_gone(&world, &a, 2);
}

/// Refused, the first spyc is killed: its session, restored, starts nothing
/// either.
#[test]
fn a_session_whose_restart_was_refused_starts_nothing_another_spyc_runs() {
    let _turn = Turn::take();
    let world = world_pausing_at("none-such");
    let (mut a, name, goes) = failed_twice_beside_a_copy(&world);
    std::fs::write(goes, "").unwrap();
    let b = copy_restored(&world);
    started(&world, 1, &b);
    let runs = world.starts()[0].0;
    refuses_beside(&world, (&a, &name), 1);
    crash(&mut a);
    let c = restored_as(&world, &name);
    println!("{}", restore_noted(&world, &c));
    settles(&world, &c);
    let seen = (world.starts().len(), running_programs(&world));
    end_all(&world);
    assert_eq!(seen, (1, vec![runs]), "{}\n{}", b.tail(), c.tail());
}

/// The tab ran in the first spyc and ended there. The other session leaves it
/// ended too, and its own `^a R` starts it.
#[test]
fn a_restart_of_an_ended_tab_starts_nothing_another_spyc_runs() {
    let _turn = Turn::take();
    let world = world_pausing_at("none-such");
    let a = one_tab(&world);
    saved_as(&world, "running", &a);
    let name = session_name(&world);
    copied(&world, &name);
    kill_now(world.starts()[0].0);
    eventually(
        "the save says that the tab has ended",
        || tab_of(&world, &name).1 == "ended",
        || a.tail(),
    );
    let b = copy_restored(&world);
    assert_eq!(world.starts().len(), 1, "premise: a command is left ended");
    start_ended(&b);
    started(&world, 2, &b);
    refuses_beside(&world, (&a, &name), 2);
    starts_once_that_has_gone(&world, &a, 2);
}

/// Each spyc has restarted the tab, so it has an id of its own in each: the one
/// whose program ended first starts nothing beside the other's either.
#[test]
fn a_restart_starts_nothing_once_both_spycs_have_restarted_the_tab() {
    let _turn = Turn::take();
    let world = world_pausing_at("none-such");
    let (a, name, goes) = failed_twice_beside_a_copy(&world);
    std::fs::write(goes, "").unwrap();
    let b = copy_restored(&world);
    started(&world, 1, &b);
    restart(&b);
    started(&world, 2, &b);
    kill_now(world.starts()[1].0);
    eventually(
        "the other session says that the tab has ended",
        || tab_of(&world, COPY).1 == "ended",
        || b.tail(),
    );
    start_ended(&a);
    started(&world, 3, &a);
    eventually(
        "the first session says that the tab runs",
        || tab_of(&world, &name).1 == "running",
        || a.tail(),
    );
    refuses_beside(&world, (&b, COPY), 3);
    starts_once_that_has_gone(&world, &b, 3);
}
