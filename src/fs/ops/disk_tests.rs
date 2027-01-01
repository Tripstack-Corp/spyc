//! Disks and folders that answer in ways most don't. exFAT lists an accent in another form
//! than it was given and, until it is mounted anew, removes a file only by the name it was
//! made with. A folder may be one to write to and not to list.
//!
//! The ignored ones need a real disk: run them on an exFAT one and on an HFS+ one.

use super::one_name_tests::{Three, refs};
use super::other_name_tests::ways;
use super::tests::names;
use super::*;
use std::os::unix::fs::PermissionsExt as _;
use tempfile::{TempDir, tempdir, tempdir_in};

const ACCENTED: [&str; 2] = ["caf\u{e9}", "cafe\u{301}"];

fn on_the_disk() -> TempDir {
    let disk = std::env::var_os("SPYC_TEST_FOLDING_DISK").expect("a folder to work in");
    tempdir_in(disk).unwrap()
}

/// The names in `dir`, but for where macOS keeps a file's attributes on a disk with none.
pub(super) fn plain_names(dir: &Path) -> Vec<String> {
    let mut names = names(dir);
    names.retain(|name| !name.starts_with("._"));
    names
}

fn set_mode(at: &Path, mode: u32) {
    fs::set_permissions(at, fs::Permissions::from_mode(mode)).unwrap();
}

#[test]
#[ignore = "needs a folder on a disk that folds accents, named by SPYC_TEST_FOLDING_DISK"]
fn on_a_real_disk_an_accented_file_is_replaced_each_time_and_nothing_is_left() {
    for (how, bring) in ways() {
        for name in ACCENTED {
            let (from, to) = (tempdir().unwrap(), on_the_disk());
            let picked = [from.path().join(name), from.path().join("z")];
            for held in ["1", "2", "3"] {
                for at in &picked {
                    fs::write(at, held).unwrap();
                }
                let done = bring(&refs(&picked), to.path());
                done.unwrap_or_else(|e| panic!("{how}, {name:?}, {held}: {e}"));
                assert_eq!(plain_names(to.path()), [ACCENTED[1], "z"], "{how}");
                for at in [name, "z"] {
                    let there = fs::read_to_string(to.path().join(at)).unwrap();
                    assert_eq!(there, held, "{how}, {at:?}");
                }
            }
        }
    }
}

/// By the names the disk lists, as spyc picks them, and in a folder.
#[test]
#[ignore = "needs a folder on a disk that folds accents, named by SPYC_TEST_FOLDING_DISK"]
fn on_a_real_disk_a_move_says_which_file_stays_at_the_source() {
    let far = ways()[2].1;
    for name in ACCENTED {
        for in_a_folder in [true, false] {
            let how = format!("{name:?}, in a folder: {in_a_folder}");
            let (from, to) = (on_the_disk(), tempdir().unwrap());
            let d = from.path().join("d");
            fs::create_dir(&d).unwrap();
            for name in [name, "a", "z"] {
                fs::write(d.join(name), "1").unwrap();
            }
            let listed: Vec<_> = plain_names(&d).iter().map(|name| d.join(name)).collect();
            let done = if in_a_folder {
                far(&[&d], to.path())
            } else {
                far(&refs(&listed), to.path())
            };
            let at = if in_a_folder { "d" } else { "" };
            assert_eq!(plain_names(&to.path().join(at)), ["a", ACCENTED[1], "z"]);
            let stays = d.exists() && !plain_names(&d).is_empty();
            if stays {
                assert_eq!(plain_names(&d), [ACCENTED[1]], "{how}: the rest goes");
                let why = done.expect_err(&how).to_string();
                assert!(why.contains(ACCENTED[1]), "{how}: {why}");
                assert!(
                    why.contains("the original couldn't be removed"),
                    "{how}: {why}"
                );
            } else {
                done.unwrap_or_else(|e| panic!("{how}: {e}"));
                assert_eq!(d.exists(), !in_a_folder, "{how}");
            }
        }
    }
}

/// How many times `to` is listed for the names of 30 files that are there already, a third
/// of them empty and a third accented, with as many new ones among them.
fn listings_of(to: &Path, bring: super::one_name_tests::Brings) -> usize {
    let from = tempdir().unwrap();
    let mut picked = Vec::new();
    for i in 0..30 {
        let (name, held) = [("f", "1"), ("empty", ""), (ACCENTED[0], "1")][i % 3];
        fs::write(to.join(format!("{name}{i}")), held).unwrap();
        for name in [format!("{name}{i}"), format!("new{i}")] {
            picked.push(from.path().join(name));
            fs::write(picked.last().unwrap(), held).unwrap();
        }
    }
    let before = super::one_name::LISTINGS.get();
    bring(&refs(&picked), to).unwrap();
    super::one_name::LISTINGS.get() - before
}

/// However many files are there.
#[test]
fn a_folder_is_listed_once_for_the_names_in_it() {
    for (how, bring) in ways() {
        assert_eq!(listings_of(tempdir().unwrap().path(), bring), 1, "{how}");
    }
}

/// Once more on a disk that lists an empty file by a number it hasn't.
#[test]
#[ignore = "needs a folder on a disk that folds accents, named by SPYC_TEST_FOLDING_DISK"]
fn on_a_real_disk_a_folder_is_listed_twice_at_most_for_the_names_in_it() {
    for (how, bring) in ways() {
        let listings = listings_of(on_the_disk().path(), bring);
        assert!((1..=2).contains(&listings), "{how}: {listings}");
    }
}

/// A spyc killed as it asked the disk of a name, or as it unpacked such a one.
#[test]
#[ignore = "needs a folder on a disk that folds accents, named by SPYC_TEST_FOLDING_DISK"]
fn on_a_real_disk_a_killed_spycs_accented_tree_goes_with_the_next_copy() {
    for name in ACCENTED {
        let (from, to) = (tempdir().unwrap(), on_the_disk());
        let left = to.path().join(".spyc-copy-abc123");
        fs::create_dir_all(left.join("tree").join(name)).unwrap();
        fs::write(left.join("tree").join(name).join(name), "1").unwrap();
        fs::write(left.join("spyc-copies-here"), apart::what_a_mark_says()).unwrap();
        let picked = from.path().join("z");
        fs::write(&picked, "1").unwrap();
        copy_selection_to(&[&picked], to.path()).unwrap();
        assert_eq!(plain_names(to.path()), ["z"], "{name:?}");
    }
}

/// What a look at a name left in the copy's own folder, on any disk.
#[test]
fn a_tree_left_in_a_copys_folder_is_no_error_of_the_next_look() {
    let to = tempdir().unwrap();
    let name = std::ffi::OsStr::new("a");
    let mut apart = Apart::default();
    assert_eq!(apart.given_back(to.path(), name).unwrap(), name);
    let own = to.path().join(&names(to.path())[0]);
    fs::create_dir(own.join("tree")).unwrap();
    fs::write(own.join("tree/left"), "1").unwrap();
    let given = apart.given_back(to.path(), name);
    assert_eq!(given.expect("the look is made"), name);
    drop(apart);
    assert_eq!(names(to.path()), Vec::<String>::new());
}

/// A drop box: what is there has a name that can't be compared, so it is kept, and all
/// else is brought.
#[test]
fn a_file_in_a_folder_that_cant_be_listed_is_skipped_and_the_rest_is_brought() {
    for (how, bring) in ways() {
        let three = Three::new();
        three.write("to/a", "1");
        three.write("to/sub/x", "1");
        three.write("one/sub/x", "2");
        let picked = [
            three.write("one/a", "2"),
            three.at("one/sub"),
            three.write("one/z", "3"),
        ];
        set_mode(&three.at("to"), 0o333);
        let done = bring(&refs(&picked), &three.at("to"));
        set_mode(&three.at("to"), 0o755);
        let why = done.expect_err(how).to_string();
        assert!(why.contains("one/a"), "{how}: {why}");
        assert!(why.contains("in a folder you can't list"), "{how}: {why}");
        assert!(why.contains("and 1 more"), "{how}: {why}");
        assert_eq!(names(&three.at("to")), ["a", "sub", "z"], "{how}");
        assert_eq!(three.held("to/a"), "1", "{how}");
        assert_eq!(three.held("to/sub/x"), "1", "{how}");
        assert_eq!(three.held("to/z"), "3", "{how}");
        assert_eq!(three.held("one/a"), "2", "{how}");
        assert_eq!(three.held("one/sub/x"), "2", "{how}");
        assert_eq!(picked[2].exists(), how == "copy", "{how}");
    }
}
