//! #2225: a session a handover saved as no running spyc's, whose spyc died
//! before its jars said it had gone, comes back whole: `spyc -r` takes back
//! every jar that still names the dead spyc as its owner, once each jar says
//! it has none, and restores no copy that would leave them with no owner.
//! The pick acts on what the jars say once it is made, never on what they
//! said when the picker opened.

use super::detach_window::{crash, hold, spyc_r_row_in};
use super::*;

/// What the `-r` spyc `r` noted its restore came to, once it has.
pub fn restore_noted(world: &World, r: &Spyc) -> String {
    let mut restored = None;
    eventually(
        "the -r spyc says what its restore came to",
        || {
            restored = noted_by(world, r.pid())
                .into_iter()
                .find(|l| l.contains("restored") && !l.contains("being restored"));
            restored.is_some()
        },
        || r.tail(),
    );
    restored.expect("found above")
}

/// Wait for spyc `s` to note each of its [`TABS`] tabs started in its jar.
/// A jar names its owner before that spyc's loop has the tab, and a `^d`
/// typed between the two is refused, the tab still starting.
fn every_tab_started(world: &World, s: &Spyc) {
    let started = || {
        noted_by(world, s.pid())
            .iter()
            .filter(|l| l.contains("tab started:"))
            .count()
    };
    eventually(
        &format!("spyc {} notes its {TABS} tabs started", s.pid()),
        || started() >= TABS,
        || format!("noted {:?}; {}", noted_by(world, s.pid()), s.tail()),
    );
}

/// `spyc` `r` owns every jar in `before`, each holding the program it held.
fn taken_back_whole(world: &World, before: &Before, r: &Spyc) {
    let jars: Vec<PathBuf> = before.jars.keys().cloned().collect();
    wait_owned(world, &jars, r.pid());
    for (socket, program) in &before.jars {
        if let Err(why) = program_held(socket, *program) {
            panic!("after the -r spyc's restore: {why}");
        }
    }
}

/// A `^d` saves the session as no running spyc's, and its spyc dies at
/// `session.token-saved`, before its session's jar runs. Each jar has had
/// its owner's connection close and hasn't yet said so (held at
/// `owner-leaving`), as a jar starved under load: it still names the dead
/// spyc. `spyc -r` picks the session then: a spyc this process table shows
/// gone owns no jar, so the restore is no copy, and once the jars say their
/// owner has gone, it takes every one back.
#[test]
fn a_restore_takes_back_jars_whose_named_owner_has_died() {
    let _turn = Turn::take();
    let world = World::pausing_at("owner-leaving");
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
    let _ = std::process::Command::new(spyc)
        .arg("--version")
        .fork_output();
    let point = "session.token-saved";
    let (mut a, n) = plain(&world, spyc, ("ha", "alpha"), Runs::Tabs, Some(point));
    let before = running(&world, &[(a.pid(), n)]);
    every_tab_started(&world, &a);
    let killed = a.pid();
    let jars: Vec<PathBuf> = before.jars.keys().cloned().collect();
    let fifo = world.pause_fifo();
    a.type_keys(b"\x04");
    a.killed_at(&world, point);
    let saved = world.saved();
    let pick = saved
        .iter()
        .filter(|m| !m.running() && jars.iter().all(|j| m.jars.contains(j)))
        .max_by_key(|m| m.epoch)
        .unwrap_or_else(|| panic!("no saved session names {jars:?}: {saved:?}"));
    assert!(
        pick.pid.is_none(),
        "premise: the session is saved as no running spyc's: {saved:?}"
    );
    let home = world.home("restore-h", TABS);
    let r = Spyc::start(&world, spyc, (&home, &world.root), &["-r"], None);
    let mut number = None;
    eventually(
        &format!("the -r picker lists {}", pick.name),
        || {
            number = picker_number(&r.text(), &pick.name);
            number.is_some()
        },
        || r.tail(),
    );
    r.type_keys(&[number.expect("listed above")]);
    let restored = restore_noted(&world, &r);
    let naming = jars
        .iter()
        .filter(|s| pid_of(s, "owner_pid") == Some(killed))
        .count();
    let mut go = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(&fifo)
        .unwrap();
    go.write_all(&[0; TABS]).unwrap();
    std::fs::remove_file(&fifo).unwrap();
    drop(go);
    assert_eq!(
        naming,
        jars.len(),
        "premise: as the restore was noted, every jar still named the dead spyc {killed}"
    );
    assert!(
        !restored.contains("a copy"),
        "the restore was a copy, every jar still naming the dead spyc {killed}: {restored}"
    );
    taken_back_whole(&world, &before, &r);
    no_check_fired(&world, "after the restore");
}

/// `spyc -r` opens while a `^d` hands its session over, the handing spyc
/// alive and held before its session's jar starts: the picker marks the
/// session `running`. That spyc then dies, and the session is picked: the
/// pick asks the jars again, so the session comes back whole, its jars taken
/// back, never a copy made on what the picker found as it opened.
#[test]
fn a_pick_made_once_the_handing_spyc_died_restores_the_session_whole() {
    let _turn = Turn::take();
    let (world, go) = World::pausing_spyc_at("detach.jar-starting");
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
    let _ = std::process::Command::new(spyc)
        .arg("--version")
        .fork_output();
    let (mut a, n) = plain(&world, spyc, ("ha", "alpha"), Runs::Tabs, None);
    let before = running(&world, &[(a.pid(), n)]);
    every_tab_started(&world, &a);
    a.type_keys(b"\x04");
    let gate = hold(&go, "the ^d worker stands before the session's jar starts");
    let name = world
        .saved()
        .into_iter()
        .find(|m| m.pid.is_none())
        .unwrap_or_else(|| panic!("premise: saved as no running spyc's: {:?}", world.saved()))
        .name;
    assert!(world.sessions().is_empty(), "premise: no session jar yet");
    let (r, status, number) = spyc_r_row_in(&world, &name, "hd");
    assert!(
        status.starts_with("running"),
        "premise: the picker marks {name}, which a live spyc hands over, running: {status:?}"
    );
    crash(&mut a);
    drop(gate);
    r.type_keys(&[number]);
    let restored = restore_noted(&world, &r);
    assert!(
        !restored.contains("a copy"),
        "the pick, made once the handing spyc had died, restored a copy on what the picker \
         found as it opened: {restored}"
    );
    taken_back_whole(&world, &before, &r);
    no_check_fired(&world, "after the restore");
}
