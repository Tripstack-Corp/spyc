//! A copy or a move whose destination leads back into what it copies.

use std::fs;
use std::io;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

use super::{FileOp, FileOutcome, run_file_op};
#[cfg(target_os = "linux")]
use crate::fs::ops::halfway;
use crate::fs::ops::{copy_selection_to, move_selection_to};
use tempfile::TempDir;

/// What each way of pointing a copy or a move back at its own source leaves. No
/// source's bytes may go.
#[cfg(target_os = "linux")]
#[test]
fn no_copy_or_move_over_a_link_loses_its_source() {
    let mut lost = Vec::new();
    for (place, far) in [("one disk", false), ("two disks", true)] {
        for moves in [false, true] {
            for case in [
                "a link to the file",
                "a hard link",
                "a folder's link back",
                "a file's link back in a folder",
                "a link to the folder",
                "the folder's own link",
            ] {
                let near = tempfile::tempdir().unwrap();
                let other = tempfile::tempdir_in("/dev/shm").unwrap();
                let from = near.path().join("from");
                let to = if far {
                    other.path().join("to")
                } else {
                    near.path().join("to")
                };
                std::fs::create_dir_all(from.join("d/sub")).unwrap();
                std::fs::create_dir_all(to.join("d")).unwrap();
                std::fs::write(from.join("f"), "bytes f").unwrap();
                std::fs::write(from.join("d/sub/g"), "bytes g").unwrap();
                std::fs::write(from.join("d/h"), "bytes h").unwrap();
                let named = match case {
                    "a link to the file" => {
                        symlink(from.join("f"), to.join("f")).unwrap();
                        "f"
                    }
                    "a hard link" => {
                        if far {
                            continue;
                        }
                        std::fs::hard_link(from.join("f"), to.join("f")).unwrap();
                        "f"
                    }
                    "a folder's link back" => {
                        symlink(from.join("d/sub"), to.join("d/sub")).unwrap();
                        "d"
                    }
                    "a file's link back in a folder" => {
                        symlink(from.join("d/h"), to.join("d/h")).unwrap();
                        "d"
                    }
                    "a link to the folder" => {
                        std::fs::remove_dir(to.join("d")).unwrap();
                        symlink(from.join("d"), to.join("d")).unwrap();
                        "d"
                    }
                    _ => {
                        symlink(".", from.join("d/me")).unwrap();
                        "d"
                    }
                };
                let source = from.join(named);
                let did = if moves {
                    move_selection_to(&[&source], &to)
                } else {
                    copy_selection_to(&[&source], &to)
                };
                let held =
                    |at: &Path, bytes: &str| std::fs::read_to_string(at).is_ok_and(|b| b == bytes);
                let wants: &[(&str, &str)] = if named == "f" {
                    &[("f", "bytes f")]
                } else {
                    &[("d/sub/g", "bytes g"), ("d/h", "bytes h")]
                };
                for (at, bytes) in wants {
                    let (here, there) = (held(&from.join(at), bytes), held(&to.join(at), bytes));
                    eprintln!(
                        "LINKS {place}, move {moves}, {case}: {at} at the source {here}, at the end {there}, said {did:?}"
                    );
                    if !(here || there && moves) {
                        lost.push(format!("{place}, move {moves}, {case}: {at} {did:?}"));
                    }
                }
            }
        }
    }
    assert!(lost.is_empty(), "{lost:#?}");
}

/// Folders `from` and `to`, the second on another disk when `far`.
struct Two {
    near: TempDir,
    other: Option<TempDir>,
}

impl Two {
    /// `from` has the files `f`, `d/a`, `d/b` and `d/sub/g`, each holding its path,
    /// and `to` an empty `d`.
    fn new(far: bool) -> Self {
        let near = tempfile::tempdir().unwrap();
        let other = far.then(|| tempfile::tempdir_in("/dev/shm").unwrap());
        let two = Self { near, other };
        fs::create_dir_all(two.from("d/sub")).unwrap();
        for at in ["f", "d/a", "d/b", "d/sub/g"] {
            fs::write(two.from(at), at).unwrap();
        }
        fs::create_dir_all(two.to("d")).unwrap();
        two
    }

    fn from(&self, at: &str) -> PathBuf {
        self.near.path().join("from").join(at)
    }

    fn to(&self, at: &str) -> PathBuf {
        let on = self.other.as_ref().unwrap_or(&self.near);
        on.path().join("to").join(at)
    }

    /// Nothing `from` had has gone or changed, and nothing was added to it.
    fn assert_source_whole(&self, how: &str) {
        for at in ["f", "d/a", "d/b", "d/sub/g"] {
            let held = fs::read_to_string(self.from(at));
            assert_eq!(held.ok().as_deref(), Some(at), "{how}");
        }
        assert_eq!(names(&self.from("d")), ["a", "b", "sub"], "{how}");
    }

    /// `did` was refused, naming the path at the end and the source it leads to.
    fn assert_refused(&self, did: Result<(), String>, end: &str, source: &str, how: &str) {
        let why = did.expect_err(how);
        for at in [self.to(end), self.from(source)] {
            assert!(why.contains(&at.display().to_string()), "{how}: {why}");
        }
        self.assert_source_whole(how);
    }
}

fn names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = (fs::read_dir(dir).unwrap())
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

/// Both ways to copy, and on another disk both ways to move, each as its worker
/// runs it.
fn each_way(test: impl Fn(&Two, &dyn Fn(&[PathBuf]) -> Result<(), String>, &str)) {
    for far in [false, cfg!(target_os = "linux")] {
        for moves in [false, true] {
            for each in [false, true] {
                if moves && !far {
                    continue;
                }
                let two = Two::new(far);
                let run = |sources: &[PathBuf]| {
                    let (paths, dest) = (sources.to_vec(), two.to(""));
                    let named = |src: &PathBuf| (src.clone(), dest.join(src.file_name().unwrap()));
                    let op = match (each, moves) {
                        (true, is_move) => FileOp::RenameEach {
                            // A folder there takes its source into it.
                            pairs: (paths.iter())
                                .map(|src| {
                                    if src.is_dir() {
                                        (src.clone(), dest.clone())
                                    } else {
                                        named(src)
                                    }
                                })
                                .collect(),
                            is_move,
                        },
                        (false, true) => FileOp::Move { paths, dest },
                        (false, false) => FileOp::Copy { paths, dest },
                    };
                    match run_file_op(op) {
                        FileOutcome::Copied { result, .. }
                        | FileOutcome::Moved { result, .. }
                        | FileOutcome::RenamedEach { result, .. } => result,
                        _ => panic!("neither a copy nor a move"),
                    }
                };
                test(
                    &two,
                    &run,
                    &format!("two disks {far}, a move {moves}, each {each}"),
                );
            }
        }
    }
}

#[test]
fn a_link_back_into_the_folder_is_refused_before_anything_is_written() {
    each_way(|two, run, how| {
        for (end, leads_to) in [
            ("d/a", "d/b"),
            ("d/b", "d/b"),
            ("d/a", "d/new"),
            ("d/sub", "d/sub"),
            ("d/sub", "d"),
            ("d", "d"),
        ] {
            let at = two.to(end);
            if at.is_dir() {
                fs::remove_dir(&at).unwrap();
            }
            symlink(two.from(leads_to), &at).unwrap();
            two.assert_refused(run(&[two.from("d")]), end, leads_to, how);
            fs::remove_file(&at).unwrap();
            fs::create_dir_all(two.to("d")).unwrap();
            assert!(names(&two.to("d")).is_empty(), "{how}: {end}");
        }
    });
}

/// Of several, the first may lead to a later one, which then goes with its bytes.
#[test]
fn a_link_back_into_another_of_several_is_refused_before_any_is_copied() {
    each_way(|two, run, how| {
        fs::write(two.from("first"), "first").unwrap();
        symlink(two.from("d/sub/g"), two.to("f")).unwrap();
        let several = [two.from("first"), two.from("f"), two.from("d")];
        two.assert_refused(run(&several), "f", "d/sub/g", how);
        assert!(!two.to("first").exists(), "{how}");
        assert!(two.from("first").exists(), "{how}");
    });
}

/// The first of two folders of one name brings the link the second would follow.
#[test]
fn a_link_the_copy_itself_made_is_not_followed_back() {
    each_way(|two, run, how| {
        let first = two.near.path().join("first/d");
        fs::create_dir_all(&first).unwrap();
        symlink(two.from("d/sub"), first.join("sub")).unwrap();
        assert!(run(&[first, two.from("d")]).is_err(), "{how}");
        two.assert_source_whole(how);
    });
}

/// A copy of a folder over an earlier one whose files are hard links to the source,
/// as a backup's may be: each new file takes the link's place.
#[test]
fn a_hard_link_in_a_folder_is_replaced_and_the_source_stays() {
    let two = Two::new(false);
    fs::hard_link(two.from("d/a"), two.to("d/a")).unwrap();
    copy_selection_to(&[&two.from("d")], &two.to("")).unwrap();
    two.assert_source_whole("a copy");
    fs::write(two.to("d/a"), "changed").unwrap();
    two.assert_source_whole("then a change");
}

/// On one disk a folder isn't moved onto one with anything in it.
#[test]
fn a_move_on_one_disk_is_refused_as_it_was() {
    let two = Two::new(false);
    symlink(two.from("d/sub"), two.to("d/sub")).unwrap();
    let refused = move_selection_to(&[&two.from("d")], &two.to("")).unwrap_err();
    assert_eq!(
        refused.kind(),
        io::ErrorKind::DirectoryNotEmpty,
        "{refused}"
    );
    two.assert_source_whole("a move");
}

/// Nothing leads back here, but a source goes only once a file of its own has it.
#[cfg(target_os = "linux")]
#[test]
fn a_move_to_another_disk_keeps_what_did_not_get_a_file_of_its_own() {
    // Two that go to one file.
    let two = Two::new(true);
    fs::write(two.to("one"), "").unwrap();
    for at in ["d/a", "d/b"] {
        symlink("../one", two.to(at)).unwrap();
    }
    let kept = move_selection_to(&[&two.from("d")], &two.to("")).unwrap_err();
    two.assert_source_whole(&kept.to_string());

    // One written into a device.
    let two = Two::new(true);
    symlink("/dev/null", two.to("f")).unwrap();
    let kept = move_selection_to(&[&two.from("f")], &two.to("")).unwrap_err();
    two.assert_source_whole(&kept.to_string());

    // One that came while the others were copied.
    let two = Two::new(true);
    let late = two.from("d/late");
    halfway(move || fs::write(late, "late"));
    let moved = move_selection_to(&[&two.from("d")], &two.to(""));
    let there = |at: PathBuf| fs::read_to_string(at).is_ok_and(|held| held == "late");
    assert!(
        there(two.from("d/late")) || there(two.to("d/late")),
        "{moved:?}"
    );
}

#[cfg(target_os = "linux")]
#[test]
fn a_move_to_another_disk_moves_all_of_a_folder() {
    let two = Two::new(true);
    symlink("a", two.from("d/link")).unwrap();
    symlink("nowhere", two.from("d/dangling")).unwrap();
    fs::hard_link(two.from("d/a"), two.from("d/twin")).unwrap();
    fs::create_dir(two.from("d/empty")).unwrap();
    fs::write(two.to("d/a"), "an old one").unwrap();
    move_selection_to(&[&two.from("d"), &two.from("f")], &two.to("")).unwrap();
    let all = ["a", "b", "dangling", "empty", "link", "sub", "twin"];
    assert_eq!(names(&two.to("d")), all);
    for (at, held) in [
        ("f", "f"),
        ("d/a", "d/a"),
        ("d/link", "d/a"),
        ("d/twin", "d/a"),
        ("d/sub/g", "d/sub/g"),
    ] {
        assert_eq!(fs::read_to_string(two.to(at)).unwrap(), held, "{at}");
    }
    assert_eq!(fs::read_dir(two.from("")).unwrap().count(), 0);
}
