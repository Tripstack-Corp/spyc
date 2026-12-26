//! #2360: from a `-r` pick until the save that lists what its restore took or
//! kept, no other spyc's look offers the session's jars, and no discard asked
//! for before the pick ends them. The restore is held between the two, its
//! jars asked (`restore.read`). A spyc killed there hides no jar.

use super::detach_window::{
    LOOKED, Stopped, crashed_plain, hold, judged_row, listed, ownerless, signal,
};
use super::kept_for_later::{another_spyc, answer, looks_landed};
use super::two_restores::read_fifo;
use super::*;

/// A `-r` spyc, its home `hd`, whose restore stands at `restore.read` while
/// the FIFO this returns holds it.
fn spyc_r_held(world: &World) -> (Spyc, PathBuf) {
    let (pauses, fifo) = read_fifo(world);
    let home = world.home("hd", 0);
    let d = Spyc::start_with(
        world,
        Path::new(env!("CARGO_BIN_EXE_spyc")),
        (&home, &world.root),
        &["-r"],
        &[
            ("SPYC_PAUSE", "restore.read"),
            ("SPYC_PAUSE_DIR", pauses.to_str().unwrap()),
        ],
    );
    (d, fifo)
}

fn answers_with_no_owner(jar: &Path) {
    eventually(
        "the stopped jar answers again, with no owner",
        || described(jar, "pid").is_some() && ownerless(jar),
        String::new,
    );
}

/// A pick (D) finds the first tab's jar stopped, so its restore is about to
/// keep that jar. Held there, nothing saved, the jar answers again, and a spyc
/// started then (C) offers neither tab's jar. Let go, D says it kept the jar,
/// and both programs run on.
#[test]
fn a_look_offers_no_jar_a_pick_is_about_to_keep() {
    let _turn = Turn::take();
    let (world, name, jars) = crashed_plain();
    let programs: Vec<i32> = (jars.iter())
        .map(|j| answered_pid(j, "program_pid"))
        .collect();
    let stopped = Stopped::jars(&jars[..1]);
    let (d, fifo) = spyc_r_held(&world);
    let number = listed(&d, &name);
    d.type_keys(&[number]);
    let gate = hold(&fifo, "D's restore stands, the jars asked");
    drop(stopped);
    answers_with_no_owner(&jars[0]);
    let c = another_spyc(&world, "hc", "gamma");
    let said = looks_landed(&world, 1, &c);
    assert_eq!(
        said,
        [format!("{LOOKED}0")],
        "a look offered jars a pick in spyc {} is about to take or keep, which d then Y \
         there would end; {}",
        d.pid(),
        c.tail()
    );
    let asked = d.text().len();
    drop(gate);
    eventually(
        "D says it kept the jar that didn't answer",
        || {
            squeezed(d.text().get(asked..).unwrap_or_default())
                .contains("keptsavedforalaterrestore")
        },
        || d.tail(),
    );
    assert!(programs.iter().all(|p| alive(*p)), "a program was ended");
}

/// The same pick, its spyc killed where it is held: the next look offers both
/// jars, as no spyc's.
#[test]
fn a_spyc_killed_in_its_pick_hides_no_jar() {
    let _turn = Turn::take();
    let (world, name, jars) = crashed_plain();
    let stopped = Stopped::jars(&jars[..1]);
    let (mut d, fifo) = spyc_r_held(&world);
    let number = listed(&d, &name);
    d.type_keys(&[number]);
    let gate = hold(&fifo, "D's restore stands, the jars asked");
    signal(d.pid(), rustix::process::Signal::KILL);
    let _ = d.exit();
    drop(gate);
    drop(stopped);
    answers_with_no_owner(&jars[0]);
    let c = another_spyc(&world, "hc", "gamma");
    let said = looks_landed(&world, 1, &c);
    assert_eq!(
        said,
        [format!("{LOOKED}{}", jars.len())],
        "a killed spyc's pick hides a jar: {}",
        c.tail()
    );
}

/// The first tab's jar doesn't answer D's picker, then does. C offers both
/// jars, and its user types `d`. D's user picks the row, and D stands held,
/// nothing saved. C's `Y` then ends neither program and names D. D's pick
/// asked the jars again, so, let go, it takes both programs back.
#[test]
fn a_discard_ends_no_jar_a_pick_is_about_to_take() {
    let _turn = Turn::take();
    let (world, name, jars) = crashed_plain();
    let programs: Vec<i32> = (jars.iter())
        .map(|j| answered_pid(j, "program_pid"))
        .collect();
    let stopped = Stopped::jars(&jars[..1]);
    let (d, fifo) = spyc_r_held(&world);
    let (status, number) = judged_row(&d, &name);
    assert!(
        squeezed(&status).starts_with("noanswer"),
        "premise: the row of the session whose jar is stopped: {status:?}"
    );
    drop(stopped);
    answers_with_no_owner(&jars[0]);
    let c = another_spyc(&world, "hc", "gamma");
    eventually(
        "C offers the jars as no spyc's",
        || squeezed(&c.text()).contains("nospycowns"),
        || c.tail(),
    );
    let offered = c.text().len();
    answer(
        &world,
        &c,
        b"d",
        "C asks whether to end the programs",
        || squeezed(c.text().get(offered..).unwrap_or_default()).contains("endtheirprograms?"),
    );
    d.type_keys(&[number]);
    let gate = hold(&fifo, "D's restore stands, the jars asked");
    let shown = c.text().len();
    let said = || squeezed(c.text().get(shown..).unwrap_or_default());
    answer(
        &world,
        &c,
        b"Y",
        "C ends the programs or says why not",
        || !programs.iter().all(|p| alive(*p)) || said().contains("notended"),
    );
    assert!(
        programs.iter().all(|p| alive(*p)),
        "d then Y in C ended a program D's pick was about to take back; C: {}",
        c.tail()
    );
    assert!(
        said().contains(&format!("heldbyspyc{}", d.pid())),
        "C's refusal names the spyc that picked the session: {}",
        said()
    );
    drop(gate);
    eventually(
        "D takes both programs back, the jar silent as its picker opened too",
        || jars.iter().all(|j| answered_owner(j) == Some(d.pid())),
        || d.tail(),
    );
    let now: Vec<i32> = (jars.iter())
        .map(|j| answered_pid(j, "program_pid"))
        .collect();
    assert_eq!(now, programs, "a program was started again");
}
