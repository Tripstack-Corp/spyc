//! A folder on its way to the graveyard as another spyc starts, or as its own is killed:
//! its archive is whole and its `.json` still to come, as a killed spyc leaves it.

use super::put_cut_short::{names, removed_whole, thing};
use super::read_back::{SPYC, a_frame_shows, pauses, wait_shown};
use super::*;
use rustix::process::Signal;

const PACKED: &str = "graveyard.packed";

/// A spyc that has `R` at `point`, held there.
fn at_its_removal(
    dirs: &Dirs,
    name: &str,
    point: &'static str,
) -> (Attached, spyc_jar::pause::Gate) {
    let pauses = pauses(dirs, point);
    let env = [
        ("SPYC_PAUSE", Path::new(point)),
        ("SPYC_PAUSE_DIR", &*pauses),
    ];
    let spyc = Attached::start_program(dirs, Path::new(SPYC), &[], &env);
    spyc.wait_drawn(&dirs.mark());
    spyc.wait_drawn(name);
    spyc.type_keys(b"R");
    wait_shown(&spyc, "it asks", "[y/N]");
    spyc.type_keys(b"y");
    (spyc, held_at(pauses.join(point)))
}

fn another_starts(dirs: &Dirs) {
    let mut spyc = Attached::start_program(dirs, Path::new(SPYC), &[], &[]);
    spyc.wait_drawn(&dirs.mark());
    spyc.quit_spyc();
}

/// What is in the graveyard was last written two days ago.
fn age_the_graveyard(dirs: &Dirs) {
    let dir = dirs.state.join("spyc/graveyard");
    let then = std::time::SystemTime::now() - Duration::from_hours(48);
    for name in names(&dir) {
        let file = std::fs::File::options().write(true).open(dir.join(name));
        file.unwrap().set_modified(then).unwrap();
    }
}

/// Its file is removed after, so the archive is all there is of it.
#[test]
fn a_folder_removed_as_other_spycs_start_comes_back_whole() {
    let dirs = Dirs::new();
    let folder = thing(&dirs, true);
    let (mut spyc, held) = at_its_removal(&dirs, "many", PACKED);
    another_starts(&dirs);
    age_the_graveyard(&dirs);
    another_starts(&dirs);
    drop(held);
    eventually("it is removed", || {
        a_frame_shows(&spyc.text(), 0, "removed 1 item")
    });
    spyc.quit_spyc();
    removed_whole(&dirs, &folder);
}

/// Its archive is whole and nothing of it removed yet, so an undo in another spyc would
/// find all of it there, and give the archive up.
#[test]
fn an_undo_in_another_spyc_waits_for_the_removal() {
    let dirs = Dirs::new();
    let folder = thing(&dirs, true);
    // As what came out of an archive has it.
    let then = std::time::UNIX_EPOCH + Duration::from_secs(1_000_000_000);
    for name in names(&folder) {
        let file = std::fs::File::options().write(true).open(folder.join(name));
        file.unwrap().set_modified(then).unwrap();
    }
    let (mut spyc, held) = at_its_removal(&dirs, "many", "graveyard.removes");
    let mut other = Attached::start_program(&dirs, Path::new(SPYC), &[], &[]);
    other.wait_drawn(&dirs.mark());
    other.type_keys(b":undo\r");
    eventually("the undo is refused", || {
        a_frame_shows(&other.text(), 0, "undo: it is still being removed")
    });
    drop(held);
    eventually("it is removed", || {
        a_frame_shows(&spyc.text(), 0, "removed 1 item")
    });
    spyc.quit_spyc();
    other.quit_spyc();
    removed_whole(&dirs, &folder);
}

#[test]
fn a_spyc_killed_in_a_removal_loses_nothing_and_leaves_nothing_for_good() {
    let dirs = Dirs::new();
    let folder = thing(&dirs, true);
    let (mut spyc, _held) = at_its_removal(&dirs, "many", PACKED);
    send_signal(spyc.child.process_id().expect("its pid"), Signal::KILL);
    let _ = spyc.exit();
    assert_eq!(names(&folder).len(), super::put_cut_short::MANY);
    let graveyard = dirs.state.join("spyc/graveyard");
    assert_eq!(names(&graveyard).len(), 1, "premise: its archive");
    age_the_graveyard(&dirs);
    another_starts(&dirs);
    assert_eq!(names(&graveyard), [] as [&str; 0]);
}
