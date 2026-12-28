//! What a copy does for each file in a folder it has made itself, and what it doesn't: a
//! disk that clones makes the whole file at its place in one step.

use super::tests::names;
use super::*;
use crate::fs::atomic::steps_of;
use std::cell::Cell;
use std::rc::Rc;
use tempfile::{TempDir, tempdir};

/// A folder `from` with three files in two folders, and an empty one, `dest`.
fn from_and_dest() -> (TempDir, PathBuf, PathBuf) {
    let tmp = tempdir().unwrap();
    let (from, dest) = (tmp.path().join("from"), tmp.path().join("dest"));
    fs::create_dir_all(from.join("sub")).unwrap();
    fs::create_dir(&dest).unwrap();
    for name in ["a.txt", "b.txt", "sub/c.txt"] {
        fs::write(from.join(name), name).unwrap();
    }
    let clones = kept::clone(&from.join("a.txt"), &tmp.path().join("clone"));
    clones.expect("premise: the disk clones");
    (tmp, from, dest)
}

/// Neither a rename for each file nor a folder of spyc's own to make them in.
#[test]
fn a_file_in_a_new_folder_is_made_at_its_place_in_one_step() {
    let (_tmp, from, dest) = from_and_dest();
    let apart = Rc::new(Cell::new(false));
    apart::meanwhile("copy.folder-made", {
        let apart = Rc::clone(&apart);
        move || apart.set(true)
    });
    let steps = steps_of(|| copy_selection_to(&[&from], &dest).unwrap());
    assert_eq!((steps, apart.get()), (vec![], false));
    for name in ["a.txt", "b.txt", "sub/c.txt"] {
        let held = fs::read_to_string(dest.join("from").join(name));
        assert_eq!(held.unwrap(), name);
    }
    assert_eq!(names(&dest.join("from")), ["a.txt", "b.txt", "sub"]);
}

/// What another program puts in the new folder, once spyc has looked and found nothing
/// there, is looked at as if it had been there first.
#[test]
fn what_comes_under_another_name_meanwhile_isnt_replaced() {
    let (_tmp, from, dest) = from_and_dest();
    let theirs = dest.join("from/sub/C.TXT");
    fs::remove_file(from.join("a.txt")).unwrap();
    fs::remove_file(from.join("b.txt")).unwrap();
    apart::meanwhile("copy.looked", {
        let theirs = theirs.clone();
        move || fs::write(theirs, "another's").unwrap()
    });
    let copied = copy_selection_to(&[&from], &dest);
    assert!(
        dest.join("from/sub/c.txt").exists() && theirs.exists(),
        "the disk has them as two: run this on one that doesn't"
    );
    assert_eq!(fs::read_to_string(&theirs).unwrap(), "another's");
    let why = copied.unwrap_err().to_string();
    assert!(why.contains("c.txt") && why.contains("C.TXT"), "{why}");
}
