//! A spyc that ends in the middle of a `p` or of an `:undo`: what stands under the
//! name is whole or isn't there, and what isn't there is still in the inventory or
//! the graveyard.

use super::copied_in::{on_a_full_disk, too_big, yanked};
use super::read_back::{SPYC, a_frame_shows, pauses, wait_shown};
use super::*;
use rustix::process::Signal;

const PUT: &str = "copy.begun";
pub const UNDO: &str = "restore.halfway";
const CUT_SHORT: &str = "is still running and would be cut short";

pub fn names(dir: &Path) -> Vec<String> {
    let there = std::fs::read_dir(dir).into_iter().flatten();
    let mut names: Vec<_> = there
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

/// How spyc ends: by a signal, or, with none, by a quit agreed to.
const ENDS: [Option<Signal>; 3] = [Some(Signal::HUP), Some(Signal::TERM), None];

/// End `spyc`, and wait until it is at it: it has given its terminal back, or has
/// gone, its second over before the terminal had taken that.
pub fn end(spyc: &mut Attached, how: Option<Signal>) {
    if let Some(signal) = how {
        send_signal(spyc.child.process_id().expect("its pid"), signal);
    } else {
        spyc.type_keys(b":q\r");
        eventually("it asks", || a_frame_shows(&spyc.text(), 0, CUT_SHORT));
        spyc.type_keys(b"y");
    }
    eventually("it ends", || {
        spyc.text().contains("\x1b[?1049l") || spyc.child.try_wait().unwrap().is_some()
    });
}

/// How long spyc has for the clean-up as it ends.
#[derive(Clone, Copy, PartialEq)]
enum Has {
    /// The second that a user's spyc has, which a busy disk may outlast.
    ASecond,
    /// As long as it takes.
    TheTime,
}

/// A spyc that `keys` bring to `point`, held there.
fn at(dirs: &Dirs, point: &str, keys: &[u8], has: Has) -> (Attached, spyc_jar::pause::Gate) {
    let pauses = pauses(dirs, point);
    let mut env = vec![
        ("SPYC_PAUSE", Path::new(point)),
        ("SPYC_PAUSE_DIR", &*pauses),
    ];
    if has == Has::TheTime {
        env.push(("SPYC_END_UNTIMED", Path::new("1")));
    }
    let spyc = Attached::start_program(dirs, Path::new(SPYC), &[], &env);
    spyc.wait_drawn(&dirs.mark());
    spyc.type_keys(keys);
    (spyc, held_at(pauses.join(point)))
}

#[test]
fn a_put_cut_short_leaves_no_part_and_keeps_the_item() {
    for how in ENDS {
        let dirs = Dirs::new();
        too_big(&dirs);
        yanked(&dirs);
        std::fs::remove_file(dirs.project.join("big.txt")).unwrap();
        let (mut spyc, _held) = at(&dirs, PUT, b"p", Has::TheTime);
        end(&mut spyc, how);
        let _ = spyc.exit();
        assert!(
            spyc.text().contains("\x1b[?1049l"),
            "{how:?}: not given back"
        );
        assert_eq!(names(&dirs.project), [] as [&str; 0], "{how:?}");
        assert_eq!(names(&dirs.state.join("spyc/inventory")).len(), 2);
    }
}

pub const MANY: usize = 60;

fn small(n: usize) -> String {
    format!("number {n} of them\n").repeat(500)
}

/// `big.txt`, or a folder `many` of small files.
pub fn thing(dirs: &Dirs, many: bool) -> PathBuf {
    if !many {
        too_big(dirs);
        return dirs.project.join("big.txt");
    }
    let folder = dirs.project.join("many");
    std::fs::create_dir(&folder).unwrap();
    for n in 0..MANY {
        std::fs::write(folder.join(format!("{n}.txt")), small(n)).unwrap();
    }
    folder
}

/// Whether all of what [`thing`] made is there, `len` its length.
fn is_whole(at: &Path, many: bool, len: u64) -> bool {
    if !many {
        return std::fs::metadata(at).unwrap().len() == len;
    }
    let whole = |n| std::fs::read_to_string(at.join(format!("{n}.txt"))).ok() == Some(small(n));
    names(at).len() == MANY && (0..MANY).all(whole)
}

/// `at` goes to the graveyard.
pub fn removed(dirs: &Dirs, at: &Path) {
    let mut spyc = Attached::start_program(dirs, Path::new(SPYC), &[], &[]);
    spyc.wait_drawn(&dirs.mark());
    // The only thing there, so the cursor is on it.
    spyc.wait_drawn(&at.file_name().unwrap().to_string_lossy());
    spyc.type_keys(b"R");
    wait_shown(&spyc, "it asks", "(y/N)");
    spyc.type_keys(b"y");
    wait_shown(&spyc, "it is removed", "removed 1 item");
    spyc.quit_spyc();
    assert!(!at.exists(), "premise");
}

/// The next spyc's undo brings all of `thing`, and takes along what one that ended
/// left there.
fn undone(dirs: &Dirs, thing: &Path, many: bool, len: u64) {
    let name = thing.file_name().unwrap().to_string_lossy();
    let mut spyc = Attached::start_program(dirs, Path::new(SPYC), &[], &[]);
    spyc.wait_drawn(&dirs.mark());
    spyc.type_keys(b":undo\r");
    eventually("it is restored", || {
        a_frame_shows(&spyc.text(), 0, &format!("undo: restored {name}"))
    });
    assert_eq!(names(&dirs.project), [name]);
    assert!(is_whole(thing, many, len));
    spyc.quit_spyc();
}

/// A folder [`thing`] made that has gone is all in the graveyard.
pub fn removed_whole(dirs: &Dirs, folder: &Path) {
    assert!(!folder.exists(), "premise");
    undone(dirs, folder, true, 0);
}

/// A spyc that ends in the middle of an undo leaves all of the thing or, with it
/// still in the graveyard, none. Beside it there is nothing, or, when spyc had but a
/// second, what the undo made its files in, which goes with the next one.
fn an_undo_cut_short(many: bool, has: Has) {
    for how in ENDS {
        let dirs = Dirs::new();
        let thing = thing(&dirs, many);
        let len = std::fs::metadata(&thing).unwrap().len();
        removed(&dirs, &thing);
        let (mut spyc, held) = at(&dirs, UNDO, b":undo\r", has);
        end(&mut spyc, how);
        drop(held);
        let _ = spyc.exit();
        let (apart, left): (Vec<_>, Vec<_>) = names(&dirs.project)
            .into_iter()
            .partition(|name| name.starts_with(".spyc-copy-"));
        let allowed = usize::from(has == Has::ASecond);
        assert!(apart.len() <= allowed, "{how:?}: {apart:?} is left");
        if left.is_empty() {
            assert_eq!(names(&dirs.state.join("spyc/graveyard")).len(), 2);
        } else {
            let name = thing.file_name().unwrap().to_string_lossy();
            assert_eq!(left, [name], "{how:?}");
            assert!(is_whole(&thing, many, len), "{how:?}: a part of it is left");
            removed(&dirs, &thing);
        }
        undone(&dirs, &thing, many, len);
    }
}

#[test]
fn an_undo_of_a_large_file_cut_short_leaves_all_of_it_or_none() {
    an_undo_cut_short(false, Has::ASecond);
}

#[test]
fn an_undo_of_a_folder_cut_short_leaves_all_of_it_or_none() {
    an_undo_cut_short(true, Has::ASecond);
}

#[test]
fn a_spyc_given_the_time_takes_an_undo_of_a_large_file_along() {
    an_undo_cut_short(false, Has::TheTime);
}

#[test]
fn a_spyc_given_the_time_takes_an_undo_of_a_folder_along() {
    an_undo_cut_short(true, Has::TheTime);
}

/// The terminal is the shell's again before the undo has gone: what is typed then is
/// no command to spyc.
#[test]
fn a_spyc_that_has_given_its_terminal_back_obeys_no_key() {
    let dirs = Dirs::new();
    let thing = thing(&dirs, false);
    removed(&dirs, &thing);
    let (mut spyc, held) = at(&dirs, UNDO, b":undo\r", Has::TheTime);
    end(&mut spyc, Some(Signal::TERM));
    // Enter as a terminal's own keyboard protocol sends it, then a line's end, which the
    // shell's settings wait for.
    spyc.type_keys(b"!touch made\x1b[13u\n");
    std::thread::sleep(Duration::from_millis(300));
    drop(held);
    assert_eq!(spyc.exit().exit_code(), 128 + 15);
    assert_eq!(names(&dirs.project), [] as [&str; 0]);
}

/// What a killed spyc's undo had of a folder goes with the next one, which
/// brings all of it.
#[test]
fn the_next_undo_there_takes_what_a_killed_spyc_left() {
    let dirs = Dirs::new();
    let thing = thing(&dirs, true);
    removed(&dirs, &thing);
    let (mut spyc, _held) = at(&dirs, UNDO, b":undo\r", Has::ASecond);
    send_signal(spyc.child.process_id().expect("its pid"), Signal::KILL);
    let _ = spyc.exit();
    assert!(!thing.exists(), "a part of it is left");
    let left = names(&dirs.project);
    assert!(
        left.len() == 1 && left[0].starts_with(".spyc-copy-"),
        "premise: {left:?}"
    );
    undone(&dirs, &thing, true, 0);
}

/// An undo with no room for the file says so, and leaves nothing of it.
#[test]
fn an_undo_on_a_full_disk_says_why_and_leaves_no_part() {
    let dirs = Dirs::new();
    let thing = thing(&dirs, false);
    removed(&dirs, &thing);
    let mut spyc = on_a_full_disk(&dirs, &[]);
    spyc.type_keys(b":undo\r");
    let shows = |what: &str| a_frame_shows(&spyc.text(), 0, what);
    eventually("the undo fails", || {
        shows("undo: big.txt: ") || shows("undo: failed")
    });
    assert!(shows("File too large"), "no cause: {:?}", spyc.text());
    assert_eq!(names(&dirs.project), [] as [&str; 0]);
    assert_eq!(names(&dirs.state.join("spyc/graveyard")).len(), 2);
    spyc.quit_spyc();
}

/// A spyc told to end while it copies to a path too long for a folder beside the
/// file and undoes a remove: it takes what it had of both along.
#[test]
fn a_spyc_ended_in_a_copy_to_a_long_path_and_an_undo_takes_both_along() {
    for how in [Signal::HUP, Signal::TERM] {
        let dirs = Dirs::new();
        let folder = thing(&dirs, true);
        removed(&dirs, &folder);
        std::fs::write(dirs.project.join("other.txt"), "x\n").unwrap();
        let mut far = std::fs::canonicalize(dirs.root.path()).unwrap();
        // The next path that long and one more name make is one no call takes.
        let long = libc::PATH_MAX as usize - 18;
        while far.as_os_str().len() < long {
            let rest = long - far.as_os_str().len() - 1;
            far.push("d".repeat(if rest > 101 { 100 } else { rest }));
        }
        std::fs::create_dir_all(&far).unwrap();
        let points = format!("copy.made,{UNDO}");
        let pauses = pauses(&dirs, &points);
        let env = [
            ("SPYC_PAUSE", Path::new(&points)),
            ("SPYC_PAUSE_DIR", &*pauses),
            ("SPYC_END_UNTIMED", Path::new("1")),
        ];
        let mut spyc = Attached::start_program(&dirs, Path::new(SPYC), &[], &env);
        spyc.wait_drawn(&dirs.mark());
        spyc.wait_drawn("other.txt");
        spyc.type_keys(format!("c\x1b[200~{}\x1b[201~", far.display()).as_bytes());
        spyc.type_keys(b"\r");
        let copy = held_at(pauses.join("copy.made"));
        spyc.type_keys(b":undo\r");
        let undo = held_at(pauses.join(UNDO));
        assert_eq!(names(&far).len(), 1, "premise: {:?}", names(&far));
        end(&mut spyc, Some(how));
        // What it had of the folder is its own thread's to remove, and the last of
        // the two threads ends it.
        eventually("what was copied goes", || names(&far).is_empty());
        drop((copy, undo));
        let _ = spyc.exit();
        assert_eq!(names(&far), [] as [&str; 0], "{how:?}: of the copy");
        assert_eq!(names(&dirs.project), ["other.txt"], "{how:?}: of the undo");
        std::fs::remove_file(dirs.project.join("other.txt")).unwrap();
        undone(&dirs, &folder, true, 0);
    }
}
