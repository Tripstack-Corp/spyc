//! An archive written while a file is still being copied into it. The write
//! takes what is there of the file so far, says it wrote it, and leaves nothing
//! pending, so it is refused until the copy is done. One that fails part-way
//! leaves nothing of the file to write.

use super::archives::{archives, files_named};
use super::read_back::{SPYC, a_frame_shows, pauses, wait_shown};
use super::read_back_saves::{ZIP, in_zip, listed, put};
use super::*;
use copy_asks::agree_to_replace;
use rustix::process::Signal;

#[path = "copy_asks.rs"]
pub mod copy_asks;

const POINT: &str = "copy.begun";
const TEXT: &str = "all of the file\n";

/// A spyc in the open archive, `big.txt` on its way in by `p`, or by `c` if
/// `by_c`. The copy goes on once what this returns is dropped.
fn on_its_way(dirs: &Dirs, by_c: bool) -> (Attached, spyc_jar::pause::Gate) {
    put(dirs, ZIP, &["a.txt"]);
    std::fs::write(dirs.project.join("big.txt"), TEXT).unwrap();
    let pauses = pauses(dirs, POINT);
    let env: &[(&str, &Path)] = &[
        ("SPYC_PAUSE", Path::new(POINT)),
        ("SPYC_PAUSE_DIR", &pauses),
    ];
    let spyc = Attached::start_program(dirs, Path::new(SPYC), &[], env);
    spyc.wait_drawn(&dirs.mark());
    let enter = || {
        eventually("on the archive", || dirs.context_shows(ZIP));
        spyc.type_keys(b"\r");
        eventually("the archive is entered", || dirs.context_shows("a.txt"));
    };
    eventually("on the file outside", || dirs.context_shows("big.txt"));
    if !by_c {
        spyc.type_keys(b"yyj");
        enter();
        spyc.type_keys(b"p");
        return (spyc, held_at(pauses.join(POINT)));
    }
    // An archive takes a copy once it is open.
    spyc.type_keys(b"j");
    enter();
    spyc.type_keys(b"u");
    eventually("on the archive", || dirs.context_shows(ZIP));
    spyc.type_keys(b"k");
    eventually("on the file outside", || dirs.context_shows("big.txt"));
    spyc.type_keys(format!("c{ZIP}\r").as_bytes());
    let held = held_at(pauses.join(POINT));
    spyc.type_keys(b"j");
    enter();
    (spyc, held)
}

fn a_write_waits_for_the_copy(by_c: bool) {
    let dirs = Dirs::new();
    let (mut spyc, held) = on_its_way(&dirs, by_c);
    let zip = dirs.project.join(ZIP);
    let before = spyc.text().len();
    spyc.type_keys(b":archive write\r");
    let refused = || a_frame_shows(&spyc.text(), before, "still being copied into pkg.zip");
    eventually("the write is answered", || {
        let failed = a_frame_shows(&spyc.text(), before, "NOT written");
        refused() || failed || in_zip(&zip, "big.txt").is_some()
    });
    assert_eq!(in_zip(&zip, "big.txt"), None, "a part of it is written");
    assert!(refused(), "it isn't said why: {:?}", spyc.text());
    drop(held);
    eventually("it is written", || {
        spyc.type_keys(b":archive write\r");
        let written = in_zip(&zip, "big.txt");
        assert!(
            written.as_deref().is_none_or(|text| text == TEXT),
            "a part of it is written: {written:?}"
        );
        written.is_some()
    });
    spyc.type_keys(b":q\ry");
    assert!(spyc.exit().success(), "{:?}", spyc.text());
}

#[test]
fn an_archive_isnt_written_with_a_part_of_a_file_being_put_in() {
    a_write_waits_for_the_copy(false);
}

#[test]
fn an_archive_isnt_written_while_a_file_is_copied_in() {
    a_write_waits_for_the_copy(true);
}

/// A spyc killed with `big.txt` still on its way in leaves a list for the next one
/// to keep that says so of it.
#[test]
fn a_killed_spycs_list_says_which_copy_hadnt_finished() {
    for by_c in [false, true] {
        let dirs = Dirs::new();
        let (mut spyc, _held) = on_its_way(&dirs, by_c);
        eventually("the change is listed", || {
            listed(&dirs).contains("added big.txt")
        });
        send_signal(spyc.child.process_id().expect("its pid"), Signal::KILL);
        let _ = spyc.exit();
        let mut next = Attached::start_program(&dirs, Path::new(SPYC), &[], &[]);
        next.wait_for("it says what is kept", "unwritten changes to pkg.zip");
        let list = files_named(&archives(&dirs), "changes.txt");
        let list = std::fs::read_to_string(&list[0]).unwrap();
        next.quit_spyc();
        assert!(
            list.contains("added big.txt (its copy hadn't finished when this was written)\n"),
            "by_c: {by_c}: {list}"
        );
    }
}

#[test]
fn a_list_says_nothing_of_a_copy_that_has_finished() {
    let dirs = Dirs::new();
    let (mut spyc, held) = on_its_way(&dirs, true);
    eventually("the list says it is on its way", || {
        listed(&dirs).contains("added big.txt (")
    });
    drop(held);
    eventually("the list has it as any other", || {
        listed(&dirs).contains("added big.txt\n")
    });
    send_signal(spyc.child.process_id().expect("its pid"), Signal::KILL);
    let _ = spyc.exit();
}

/// The most a file may hold on the disk [`on_a_full_disk`] has.
const ROOM: usize = 1 << 20;

/// A spyc whose files can't grow past [`ROOM`], as on a disk that fills up.
pub fn on_a_full_disk(dirs: &Dirs, env: &[(&str, &Path)]) -> Attached {
    let script = format!("trap '' XFSZ; ulimit -f {}; exec \"$0\"", ROOM / 512);
    let args = ["-c", script.as_str(), SPYC];
    let spyc = Attached::start_program(dirs, Path::new("/bin/sh"), &args, env);
    spyc.wait_drawn(&dirs.mark());
    spyc
}

/// `big.txt`, more than there is [`ROOM`] for.
pub fn too_big(dirs: &Dirs) {
    let text = TEXT.repeat(4 * ROOM / TEXT.len());
    std::fs::write(dirs.project.join("big.txt"), text).unwrap();
}

/// `big.txt` is in the inventory, put there by a spyc with room for it.
pub fn yanked(dirs: &Dirs) {
    let mut spyc = Attached::start_program(dirs, Path::new(SPYC), &[], &[]);
    spyc.wait_drawn(&dirs.mark());
    eventually("on the file outside", || dirs.context_shows("big.txt"));
    spyc.type_keys(b"yy");
    wait_shown(&spyc, "the file is yanked", "yanked 1");
    spyc.quit_spyc();
}

/// `big.txt` is brought into an archive of `members` by `p`, or by `c` if `by_c`,
/// on a disk with no room for all of it. The archive is then as it was.
fn a_copy_that_fails_brings_nothing(members: &[&str], by_c: bool) {
    let dirs = Dirs::new();
    put(&dirs, ZIP, members);
    let zip = dirs.project.join(ZIP);
    let was = in_zip(&zip, "big.txt");
    too_big(&dirs);
    if !by_c {
        yanked(&dirs);
    }
    let mut spyc = on_a_full_disk(&dirs, &[]);
    let enter = || {
        spyc.type_keys(b"j");
        eventually("on the archive", || dirs.context_shows(ZIP));
        spyc.type_keys(b"\r");
        eventually("the archive is entered", || dirs.context_shows("a.txt"));
    };
    eventually("on the file outside", || dirs.context_shows("big.txt"));
    enter();
    if by_c {
        spyc.type_keys(b"u");
        eventually("on the archive", || dirs.context_shows(ZIP));
        spyc.type_keys(b"k");
        eventually("on the file outside", || dirs.context_shows("big.txt"));
        spyc.type_keys(format!("c{ZIP}\r").as_bytes());
        if was.is_some() {
            agree_to_replace(&spyc);
        }
    } else {
        spyc.type_keys(b"p");
    }
    let shows = |what: &str| a_frame_shows(&spyc.text(), 0, what);
    eventually("the copy fails", || shows("File too large"));
    if by_c {
        enter();
    } else {
        // The item and its record.
        let kept = std::fs::read_dir(dirs.state.join("spyc/inventory")).unwrap();
        assert_eq!(kept.count(), 2, "the item isn't kept");
    }
    spyc.type_keys(b":archive write\r");
    eventually("the write is answered", || {
        shows("nothing to write") || shows("NOT written") || in_zip(&zip, "big.txt") != was
    });
    let now = in_zip(&zip, "big.txt");
    let len = |text: &Option<String>| text.as_ref().map(String::len);
    assert_eq!(len(&now), len(&was), "a part of it is written");
    assert!(
        shows("nothing to write"),
        "it is pending: {:?}",
        spyc.text()
    );
    let why = if by_c {
        "big.txt not copied into pkg.zip"
    } else {
        "not put into pkg.zip: big.txt"
    };
    assert!(shows(why), "it isn't said: {:?}", spyc.text());
    spyc.quit_spyc();
}

#[test]
fn a_put_into_an_archive_that_fails_part_way_brings_nothing() {
    a_copy_that_fails_brings_nothing(&["a.txt"], false);
}

/// macOS clones the file, which takes no room.
#[cfg(target_os = "linux")]
#[test]
fn a_copy_into_an_archive_that_fails_part_way_brings_nothing() {
    a_copy_that_fails_brings_nothing(&["a.txt"], true);
}

/// macOS clones the file, which takes no room.
#[cfg(target_os = "linux")]
#[test]
fn a_copy_over_a_member_that_fails_part_way_leaves_the_member() {
    a_copy_that_fails_brings_nothing(&["a.txt", "big.txt"], true);
}

/// `c` of a `big.txt` there is no room for, over another in an ordinary folder.
/// macOS clones the file, which takes no room.
#[cfg(target_os = "linux")]
#[test]
fn a_copy_that_fails_part_way_keeps_the_file_it_was_to_replace() {
    let dirs = Dirs::new();
    too_big(&dirs);
    let dest = dirs.project.join("dest");
    std::fs::create_dir(&dest).unwrap();
    std::fs::write(dest.join("big.txt"), TEXT).unwrap();
    let mut spyc = on_a_full_disk(&dirs, &[]);
    // Folders are listed first.
    spyc.type_keys(b"j");
    eventually("on the file", || dirs.context_shows("big.txt"));
    spyc.type_keys(b"cdest\r");
    agree_to_replace(&spyc);
    eventually("the copy fails", || {
        a_frame_shows(&spyc.text(), 0, "File too large")
    });
    let kept = std::fs::read_to_string(dest.join("big.txt")).unwrap();
    assert_eq!(kept.len(), TEXT.len(), "the old file is gone");
    let there = std::fs::read_dir(&dest).unwrap();
    assert_eq!(there.count(), 1, "something is left beside it");
    spyc.quit_spyc();
}

/// A `p` of `big.txt` in an ordinary folder has begun its file when `meanwhile` is
/// done there, and then has no room for all of it. What is at the name then.
fn a_put_that_fails(meanwhile: impl FnOnce(&Dirs, &Path)) -> (Dirs, PathBuf) {
    let dirs = Dirs::new();
    too_big(&dirs);
    yanked(&dirs);
    let big = dirs.project.join("big.txt");
    std::fs::remove_file(&big).unwrap();
    let pauses = pauses(&dirs, POINT);
    let env: &[(&str, &Path)] = &[
        ("SPYC_PAUSE", Path::new(POINT)),
        ("SPYC_PAUSE_DIR", &pauses),
    ];
    let mut spyc = on_a_full_disk(&dirs, env);
    spyc.type_keys(b"p");
    let held = held_at(pauses.join(POINT));
    assert!(!big.exists(), "a part of it has its name");
    meanwhile(&dirs, &big);
    drop(held);
    eventually("the put fails", || {
        a_frame_shows(&spyc.text(), 0, "File too large")
    });
    spyc.quit_spyc();
    (dirs, big)
}

#[test]
fn a_put_that_fails_leaves_no_part_of_the_file() {
    let (_dirs, big) = a_put_that_fails(|_, _| {});
    assert!(!big.exists(), "a part is left");
}

/// Another program saves its own `big.txt`, as an editor does.
#[test]
fn a_put_that_fails_leaves_the_file_another_program_saved_there() {
    const THEIRS: &str = "another program's\n";
    let (_dirs, big) = a_put_that_fails(|dirs, big| {
        let new = dirs.root.path().join("new");
        std::fs::write(&new, THEIRS).unwrap();
        std::fs::rename(new, big).unwrap();
    });
    assert_eq!(std::fs::read_to_string(big).ok().as_deref(), Some(THEIRS));
}

/// A link another program made there is that program's, wherever it leads.
#[test]
fn a_put_that_fails_leaves_the_link_another_program_made_there() {
    let (_dirs, big) = a_put_that_fails(|_, big| {
        std::os::unix::fs::symlink("nowhere", big).unwrap();
    });
    assert_eq!(std::fs::read_link(big).ok(), Some("nowhere".into()));
}

/// Another program saves its own `big.txt` as a `p` copies one that there is room
/// for: that file stays, and the item too.
#[test]
fn a_put_leaves_the_file_saved_there_as_it_copied_and_keeps_the_item() {
    const THEIRS: &str = "another program's\n";
    let dirs = Dirs::new();
    let big = dirs.project.join("big.txt");
    std::fs::write(&big, TEXT).unwrap();
    yanked(&dirs);
    std::fs::remove_file(&big).unwrap();
    let pauses = pauses(&dirs, POINT);
    let env: &[(&str, &Path)] = &[
        ("SPYC_PAUSE", Path::new(POINT)),
        ("SPYC_PAUSE_DIR", &pauses),
    ];
    let mut spyc = Attached::start_program(&dirs, Path::new(SPYC), &[], env);
    spyc.wait_drawn(&dirs.mark());
    spyc.type_keys(b"p");
    let held = held_at(pauses.join(POINT));
    let new = dirs.root.path().join("new");
    std::fs::write(&new, THEIRS).unwrap();
    std::fs::rename(new, &big).unwrap();
    drop(held);
    let shows = |what: &str| a_frame_shows(&spyc.text(), 0, what);
    eventually("the put is answered", || {
        shows("already exists") || shows("put 1 file(s)")
    });
    assert_eq!(std::fs::read_to_string(&big).unwrap(), THEIRS);
    let kept = std::fs::read_dir(dirs.state.join("spyc/inventory")).unwrap();
    assert_eq!(kept.count(), 2, "the item is in neither place");
    spyc.quit_spyc();
}

/// `c` brings a `big.txt` in over the one a `p` still copies, which then has no
/// room for all of its own.
#[test]
fn a_file_copied_in_over_one_still_being_put_in_stays_when_the_put_fails() {
    let dirs = Dirs::new();
    put(&dirs, ZIP, &["a.txt"]);
    too_big(&dirs);
    yanked(&dirs);
    std::fs::write(dirs.project.join("big.txt"), TEXT).unwrap();
    let pauses = pauses(&dirs, POINT);
    let env: &[(&str, &Path)] = &[
        ("SPYC_PAUSE", Path::new(POINT)),
        ("SPYC_PAUSE_DIR", &pauses),
    ];
    let mut spyc = on_a_full_disk(&dirs, env);
    let enter = || {
        spyc.type_keys(b"j");
        eventually("on the archive", || dirs.context_shows(ZIP));
        spyc.type_keys(b"\r");
        eventually("the archive is entered", || dirs.context_shows("a.txt"));
    };
    eventually("on the file outside", || dirs.context_shows("big.txt"));
    enter();
    spyc.type_keys(b"p");
    let held = held_at(pauses.join(POINT));
    spyc.type_keys(b"u");
    eventually("on the archive", || dirs.context_shows(ZIP));
    spyc.type_keys(b"k");
    eventually("on the file outside", || dirs.context_shows("big.txt"));
    spyc.type_keys(format!("c{ZIP}\r").as_bytes());
    agree_to_replace(&spyc);
    let shows = |what: &str| a_frame_shows(&spyc.text(), 0, what);
    eventually("the copy is done", || shows("copied 1 item"));
    drop(held);
    eventually("the put fails", || shows("File too large"));
    enter();
    spyc.type_keys(b":archive write\r");
    let zip = dirs.project.join(ZIP);
    eventually("the write is answered", || {
        shows("nothing to write") || shows("NOT written") || in_zip(&zip, "big.txt").is_some()
    });
    assert_eq!(in_zip(&zip, "big.txt").as_deref(), Some(TEXT));
    spyc.quit_spyc();
}
