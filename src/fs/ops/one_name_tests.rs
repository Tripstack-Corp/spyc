//! Two names that are one on the disk they go to, `Case` and `case` where it ignores
//! case: the first is brought whole, the second is skipped, and the rest comes too.
//!
//! No folder of such a disk holds both, so most of these have what a name leads to stand
//! for it: a link where the second goes, to where the first does. The last is of a real
//! folder with both.

use super::tests::names;
use super::*;
use std::os::unix::fs::symlink;
use tempfile::{TempDir, tempdir};

pub(super) type Brings = fn(&[&Path], &Path) -> io::Result<()>;
pub(super) const BOTH: [(&str, Brings); 2] =
    [("copy", copy_selection_to), ("move", move_selection_to)];

/// The folders `one`, `two` and `to`.
pub(super) struct Three(TempDir);

impl Three {
    pub(super) fn new() -> Self {
        let three = Self(tempdir().unwrap());
        for name in ["one", "two", "to"] {
            fs::create_dir(three.at(name)).unwrap();
        }
        three
    }

    pub(super) fn at(&self, name: &str) -> PathBuf {
        self.0.path().join(name)
    }

    pub(super) fn write(&self, name: &str, held: &str) -> PathBuf {
        let at = self.at(name);
        fs::create_dir_all(at.parent().unwrap()).unwrap();
        fs::write(&at, held).unwrap();
        at
    }

    pub(super) fn held(&self, name: &str) -> String {
        fs::read_to_string(self.at(name)).unwrap_or_else(|e| format!("{name}: {e}"))
    }
}

pub(super) fn refs(paths: &[PathBuf]) -> Vec<&Path> {
    paths.iter().map(PathBuf::as_path).collect()
}

/// An empty one too, which has no bytes to tell that it is there.
#[test]
fn the_second_of_two_files_is_skipped_and_what_is_after_it_is_brought() {
    for (verb, bring) in BOTH {
        for (first, second) in [("1", "2"), ("", "2"), ("1", ""), ("", "")] {
            let how = format!("{verb}, {first:?} then {second:?}");
            let three = Three::new();
            let picked = [
                three.write("one/a", first),
                three.write("two/a", second),
                three.write("two/after", "3"),
            ];
            let why = bring(&refs(&picked), &three.at("to")).expect_err(&how);
            assert!(why.to_string().contains("two/a"), "{how}: {why}");
            assert_eq!(three.held("to/a"), first, "{how}");
            assert_eq!(three.held("to/after"), "3", "{how}");
            assert_eq!(three.held("two/a"), second, "{how}");
            assert_eq!(picked[0].exists(), verb == "copy", "{how}");
            assert_eq!(picked[2].exists(), verb == "copy", "{how}");
        }
    }
}

/// All of the second, the files that the first hasn't got too.
#[test]
fn the_second_of_two_folders_is_skipped_with_all_that_is_in_it() {
    for (verb, bring) in BOTH {
        let three = Three::new();
        three.write("one/d/x", "1");
        three.write("two/d/x", "2");
        three.write("two/d/only", "2");
        let picked = [
            three.at("one/d"),
            three.at("two/d"),
            three.write("two/z", "3"),
        ];
        let why = bring(&refs(&picked), &three.at("to")).expect_err(verb);
        assert!(why.to_string().contains("two/d"), "{verb}: {why}");
        assert_eq!(names(&three.at("to/d")), ["x"], "{verb}");
        assert_eq!(three.held("to/d/x"), "1", "{verb}");
        assert_eq!(three.held("to/z"), "3", "{verb}");
        assert_eq!(names(&three.at("two/d")), ["only", "x"], "{verb}");
    }
}

/// A file and a folder, either first, and a link.
#[test]
fn two_of_different_kinds_are_not_mixed() {
    for (verb, bring) in BOTH {
        for first in ["file", "folder", "link"] {
            let how = format!("{verb}, a {first} first");
            let three = Three::new();
            match first {
                "file" => drop(three.write("one/a", "1")),
                "folder" => drop(three.write("one/a/x", "1")),
                _ => symlink(three.at("two/a"), three.at("one/a")).unwrap(),
            }
            let second = if first == "file" { "two/a/x" } else { "two/a" };
            three.write(second, "2");
            let picked = [
                three.at("one/a"),
                three.at("two/a"),
                three.write("two/z", "3"),
            ];
            bring(&refs(&picked), &three.at("to")).expect_err(&how);
            assert_eq!(three.held("to/z"), "3", "{how}");
            assert_eq!(three.held(second), "2", "{how}");
            match first {
                "file" => assert_eq!(three.held("to/a"), "1", "{how}"),
                "folder" => assert_eq!(three.held("to/a/x"), "1", "{how}"),
                _ => assert!(fs::read_link(three.at("to/a")).is_ok(), "{how}"),
            }
        }
    }
}

/// `d/deep` with the files `m` and `n`, which go to one place, and a file beside them.
/// Which of the two is first is the disk's to say.
fn two_twos_deep(three: &Three) {
    for name in ["m", "n", "z"] {
        three.write(&format!("one/d/deep/{name}"), name);
    }
    three.write("one/d/z", "z");
    fs::create_dir_all(three.at("to/d/deep")).unwrap();
    symlink("m", three.at("to/d/deep/n")).unwrap();
}

fn assert_one_of_each(three: &Three) {
    let file = three.held("to/d/deep/m");
    assert!(["m", "n"].contains(&file.as_str()), "{file}");
    assert_eq!(three.held("to/d/deep/z"), "z");
    assert_eq!(three.held("to/d/z"), "z");
}

#[test]
fn of_two_deep_in_a_folder_one_is_copied_with_the_rest() {
    let three = Three::new();
    two_twos_deep(&three);
    let why = copy_selection_to(&[&three.at("one/d")], &three.at("to")).unwrap_err();
    assert_one_of_each(&three);
    assert!(why.to_string().contains("d/deep/"), "{why}");
}

/// Two folders in what is copied, brought as a folder brings what it holds.
#[test]
fn two_folders_deep_in_a_folder_are_not_mixed() {
    let three = Three::new();
    three.write("one/k/x", "1");
    three.write("two/k/x", "2");
    three.write("two/k/only", "2");
    let from = [three.at("one/k"), three.at("two/k")];
    let mut copies = Copies::of(&refs(&from), Apart::default(), "copy");
    // Another name for it, where the disk has one.
    let ignores_case = cfg!(target_os = "macos");
    let second = if ignores_case { "to/K" } else { "to/k" };
    let second = three.at(second);
    copy_tree_recursive(&from[0], &three.at("to/k"), false, &mut copies).unwrap();
    copy_tree_recursive(&from[1], &second, false, &mut copies).unwrap();
    let why = copies.whole().unwrap_err().to_string();
    // With the folder it makes files in.
    drop(copies);
    assert_eq!(names(&three.at("to/k")), ["x"]);
    assert_eq!(three.held("to/k/x"), "1");
    assert!(why.contains("two/k"), "{why}");
}

/// As `lib64` may lead to `lib`: that is how the user has it, and they aren't one name,
/// whichever of them comes first.
#[test]
fn two_folders_that_a_link_joins_there_both_come() {
    for (folder, link) in [("lib", "lib64"), ("lib64", "lib")] {
        let three = Three::new();
        three.write("one/usr/lib/a", "a");
        three.write("one/usr/lib64/b", "b");
        let to = three.at("to/usr");
        fs::create_dir_all(to.join(folder)).unwrap();
        symlink(folder, to.join(link)).unwrap();
        copy_selection_to(&[&three.at("one/usr")], &three.at("to")).unwrap();
        assert_eq!(names(&to.join(folder)), ["a", "b"], "{link} leads there");
    }
}

/// The folder it is in stays whole, as with a socket in it.
#[test]
fn a_move_to_another_disk_keeps_the_folder_of_what_it_skipped() {
    let three = Three::new();
    two_twos_deep(&three);
    let from = three.at("one/d");
    let mut copies = Copies::of(&[&from], Apart::default(), "move");
    let _ = move_by_copying(&from, &three.at("to/d"), &mut copies);
    assert_one_of_each(&three);
    assert_eq!(names(&three.at("one/d/deep")), ["m", "n", "z"]);
    assert_eq!(three.held("one/d/z"), "z");
}

/// Out of a folder that has both names, onto the disk the tests run on, one that ignores
/// case. The folder is on another disk, so a move there is a copy and a removal.
#[test]
#[ignore = "needs a folder on a disk that tells case apart, named by SPYC_TEST_CASE_DISK"]
fn from_a_disk_that_tells_case_apart_the_first_of_each_comes() {
    let disk = std::env::var_os("SPYC_TEST_CASE_DISK").expect("a folder to work in");
    for (verb, bring) in BOTH {
        let (from, to) = (tempfile::tempdir_in(&disk).unwrap(), tempdir().unwrap());
        let d = from.path().join("d");
        fs::create_dir_all(d.join("deep/Case")).unwrap();
        fs::create_dir(d.join("deep/case")).unwrap();
        for (at, held) in [
            ("deep/Case/x", "upper"),
            ("deep/Case/upper-only", ""),
            ("deep/case/x", "lower"),
            ("deep/case/lower-only", ""),
            ("deep/README", "upper"),
            ("deep/readme", "lower"),
            ("deep/EMPTY", ""),
            ("deep/empty", "not"),
            ("deep/caf\u{e9}", "one"),
            ("deep/CAFE\u{301}", "two"),
            ("deep/z", "z"),
        ] {
            fs::write(d.join(at), held).unwrap();
        }
        let after = from.path().join("after");
        fs::write(&after, "after").unwrap();
        let why = bring(&[&d, &after], to.path()).expect_err(verb);
        assert!(why.to_string().contains("d/deep/"), "{verb}: {why}");
        let deep = to.path().join("d/deep");
        assert_eq!(names(&deep).len(), 5, "{verb}: {:?}", names(&deep));
        let of = fs::read_to_string(deep.join("case/x")).unwrap();
        let held = names(&deep.join("case"));
        assert_eq!(held, [format!("{of}-only"), "x".to_owned()], "{verb}");
        let empty_first = names(&deep).contains(&"EMPTY".to_owned());
        let held = fs::read_to_string(deep.join("empty")).unwrap();
        assert_eq!(held, if empty_first { "" } else { "not" }, "{verb}");
        assert_eq!(fs::read(to.path().join("after")).unwrap(), b"after");
        assert_eq!(names(&d.join("deep")).len(), 9, "{verb}: all stay");
        assert_eq!(after.exists(), verb == "copy", "{verb}");
    }
}
