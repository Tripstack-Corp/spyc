//! #2878: a tab whose start failed is named by two sessions, and `^a R`, which
//! gives it a new id in one of them, fails as well. spyc killed, both sessions
//! are restored, at the same moment too: the tab's program starts once.

use super::super::dead_owner::restore_noted;
use super::super::two_restores::{fifos, session_file};
use super::chk_not_begun::{end_all, marks, r_with, record, shown};
use super::restored_in_part_twice::settles;
use super::*;

/// The other session that names the tab.
pub const COPY: &str = "COPY";

/// The one tab of session `name`: its id and state.
pub fn tab_of(world: &World, name: &str) -> (String, String) {
    let tab = record(world, name)["projects"][0]["tabs"][0].clone();
    let text = |field: &str| tab[field].as_str().unwrap_or_default().to_string();
    (text("pane_id"), text("program_state"))
}

/// Another session's file, [`COPY`], that names the tabs of session `name` as its
/// own does now.
pub fn copied(world: &World, name: &str) {
    let mut copy = record(world, name);
    copy["id"] = 8.into();
    copy["name"] = COPY.into();
    copy["pid"] = (u32::MAX / 2).into();
    copy["projects"][0]["tabs"][0]["unopened"] = true.into();
    let beside = session_file(world, name).with_file_name("8.json");
    std::fs::write(beside, copy.to_string()).unwrap();
}

/// A spyc whose `spyc-jar` runs nothing until the file it gives is there, its one
/// tab in [`COPY`] too, by the id it had before `^a R`. And the session's name.
pub fn failed_twice_beside_a_copy(world: &World) -> (Spyc, String, PathBuf) {
    let bin = world.root.join("bin");
    std::fs::create_dir(&bin).unwrap();
    let (spyc, goes) = (bin.join("spyc"), world.root.join("jar-goes"));
    copy_program(env!("CARGO_BIN_EXE_spyc"), &spyc).unwrap();
    write_program(
        bin.join("spyc-jar"),
        format!(
            "#!/bin/sh\n[ -e '{}' ] || exit 1\nexec '{}' \"$@\"\n",
            goes.display(),
            env!("CARGO_BIN_EXE_spyc-jar")
        ),
    )
    .unwrap();
    let home = world.home("ha", 1);
    let a = Spyc::start(world, &spyc, (&home, &world.project("alpha")), &[], None);
    saved_as(world, "ended", &a);
    let name = session_name(world);
    copied(world, &name);
    let (before, _) = tab_of(world, &name);
    start_ended(&a);
    eventually(
        "the restarted tab, its start failed, is saved by its new id",
        || {
            let (id, state) = tab_of(world, &name);
            id != before && state == "ended"
        },
        || format!("{:?}\n{}", tab_of(world, &name), a.tail()),
    );
    assert_eq!(world.starts().len(), 0, "premise: nothing ran");
    assert_eq!(tab_of(world, COPY).0, before, "premise: the id before");
    (a, name, goes)
}

/// [`failed_twice_beside_a_copy`], killed. The session's name.
pub fn failed_twice_in_two_sessions(world: &World) -> String {
    let (mut a, name, _) = failed_twice_beside_a_copy(world);
    crash(&mut a);
    shown(world, &name, "both starts failed, spyc killed");
    name
}

/// Both sessions restored, [`COPY`] first where `copy_first`, the second as the
/// first one's start stands at `point`.
fn starts_once(point: Option<&str>, copy_first: bool) {
    let _turn = Turn::take();
    let world = world_pausing_at("none-such");
    let name = failed_twice_in_two_sessions(&world);
    let mut sessions = [name.as_str(), COPY];
    if copy_first {
        sessions.reverse();
    }
    let points: Vec<&str> = point.into_iter().collect();
    let pauses = fifos(&world, "px", &points);
    let vars = [
        ("SPYC_PAUSE", point.unwrap_or("none-such")),
        ("SPYC_PAUSE_DIR", pauses.to_str().unwrap()),
    ];
    let x = r_with(&world, "hx", &vars);
    let (_, number) = judged_row(&x, sessions[0]);
    x.type_keys(&[number]);
    let stands = point.map(|p| hold(&pauses.join(p), "the first restore's start stands"));
    println!("first: {}", restore_noted(&world, &x));
    if stands.is_none() {
        settles(&world, &x);
    }
    shown(&world, &name, "the first restored");
    let y = r_with(&world, "hy", &[("SPYC_PAUSE", "none-such")]);
    let (_, number) = judged_row(&y, sessions[1]);
    y.type_keys(&[number]);
    println!("second: {}", restore_noted(&world, &y));
    shown(&world, &name, "the second restored");
    drop(stands);
    eventually(
        "the tab's program starts",
        || !world.starts().is_empty(),
        || format!("{}\n{}", x.tail(), y.tail()),
    );
    settles(&world, &x);
    settles(&world, &y);
    shown(&world, &name, "both settled");
    let (all, left) = (world.starts().len(), marks(&world));
    let said = format!("{left:?}\n{}\n{}", x.tail(), y.tail());
    end_all(&world);
    assert_eq!(all, 1, "{said}");
}

#[test]
fn a_tab_whose_restart_never_began_starts_once_in_two_spycs() {
    starts_once(None, false);
}

#[test]
fn a_tab_whose_restart_never_began_starts_once_in_two_spycs_the_other_session_first() {
    starts_once(None, true);
}

/// The first restore's start is about to look for the tab's last program, and
/// has said nothing yet.
#[test]
fn a_tab_whose_restart_never_began_starts_once_as_another_restore_looks() {
    starts_once(Some("start.looks"), false);
}

#[test]
fn a_tab_whose_restart_never_began_starts_once_as_the_other_sessions_restore_looks() {
    starts_once(Some("start.looks"), true);
}

/// The first restore's start is marked, its jar not started.
#[test]
fn a_tab_whose_restart_never_began_starts_once_as_another_restore_starts_it() {
    starts_once(Some("jar-marked"), false);
}

#[test]
fn a_tab_whose_restart_never_began_starts_once_as_the_other_sessions_restore_starts_it() {
    starts_once(Some("jar-marked"), true);
}
