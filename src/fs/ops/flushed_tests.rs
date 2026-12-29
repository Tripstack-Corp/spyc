//! A move to another disk removes its source only once the copy is on that disk (#2792).

use super::tests::names;
use super::*;
use crate::fs::atomic::{Step, did, fail_a_sync_after, steps_of};
use tempfile::{TempDir, tempdir};

/// Folders `from` and `to`; `from` has the files `a` and `b` and the folder `d`, which has
/// `c` and `sub/e`, each file holding its name.
struct Two(TempDir);

impl Two {
    fn new() -> Self {
        let two = Self(tempdir().unwrap());
        fs::create_dir_all(two.at("from/d/sub")).unwrap();
        fs::create_dir(two.at("to")).unwrap();
        for name in ["a", "b", "d/c", "d/sub/e"] {
            fs::write(two.at("from").join(name), name).unwrap();
        }
        two
    }

    fn at(&self, name: &str) -> PathBuf {
        self.0.path().join(name)
    }

    /// Move `name` into `to` as to another disk.
    fn move_far(&self, name: &str) -> io::Result<()> {
        let from = self.at("from").join(name);
        let mut copies = Copies::of(&[&from], Apart::default(), "move");
        move_by_copying(&from, &self.at("to").join(name), &mut copies)?;
        copies.whole()
    }
}

/// The steps of a move of `name` up to where its source goes.
fn before_the_source_goes(name: &str) -> Vec<Step> {
    let two = Two::new();
    let from = two.at("from").join(name);
    let mut steps = steps_of(|| {
        // A rename as the mark: the last one, as nothing is renamed once the copy is there.
        apart::meanwhile("move.arrived", || did(Step::Renamed));
        two.move_far(name).unwrap();
    });
    assert!(!from.exists());
    let mark = steps.iter().rposition(|step| *step == Step::Renamed);
    steps.truncate(mark.expect("the mark"));
    steps
}

#[test]
fn a_copy_is_on_the_disk_before_its_source_goes() {
    for name in ["a", "d"] {
        let steps = before_the_source_goes(name);
        let put = steps.iter().rposition(|step| *step == Step::Renamed);
        let after = &steps[put.expect("premise: a file was put in place") + 1..];
        assert!(!after.is_empty(), "{name}: nothing was flushed: {steps:?}");
    }
}

/// Whichever flush it is, the source stays whole and spyc says so. The copy stays too: it
/// may be all there.
#[test]
fn a_flush_that_fails_keeps_the_source_and_says_so() {
    let mut failed = 0;
    for name in ["a", "d"] {
        for n in 0.. {
            let two = Two::new();
            let before = fail_a_sync_after(Some(n));
            assert_eq!(before, None, "premise");
            let moved = two.move_far(name);
            if fail_a_sync_after(None).is_some() {
                moved.unwrap();
                break;
            }
            failed += 1;
            let why = moved.expect_err("the flush failed").to_string();
            assert!(why.contains("is kept"), "{name}, {n}: {why}");
            assert!(why.contains("flushed"), "{name}, {n}: {why}");
            assert_eq!(names(&two.at("from")), ["a", "b", "d"], "{name}, {n}");
            assert_eq!(names(&two.at("from/d")), ["c", "sub"], "{name}, {n}");
            assert_eq!(names(&two.at("from/d/sub")), ["e"], "{name}, {n}");
        }
    }
    assert!(
        failed >= 2,
        "a flush for the file and one for the folder: {failed}"
    );
}

/// Two that are copied one after the other, `a` and `d`, for one removal.
fn both_copied(two: &Two) -> Copies {
    let (a, d) = (two.at("from/a"), two.at("from/d"));
    let mut copies = Copies::of(&[&a, &d], Apart::default(), "move");
    copy_to_move(&a, &two.at("to/a"), &mut copies).unwrap();
    copy_to_move(&d, &two.at("to/d"), &mut copies).unwrap();
    assert_eq!(names(&two.at("from")), ["a", "b", "d"], "none goes yet");
    copies
}

#[test]
fn a_disk_is_flushed_once_for_all_that_is_moved_to_it() {
    let two = Two::new();
    let mut copies = both_copied(&two);
    let steps = steps_of(|| copies.finish_moves().unwrap());
    let whole = steps.iter().filter(|step| **step == Step::DiskSynced);
    assert_eq!(whole.count(), 1, "{steps:?}");
    assert_eq!(
        steps.last(),
        Some(&Step::DiskSynced),
        "it keeps all before it"
    );
    assert_eq!(names(&two.at("from")), ["b"]);
}

/// One that changed since its copy stays, and the other goes.
#[test]
fn one_that_stays_keeps_no_other() {
    let two = Two::new();
    let mut copies = both_copied(&two);
    fs::write(two.at("from/a"), "changed since").unwrap();
    let why = copies.finish_moves().unwrap_err().to_string();
    assert!(why.contains("from/a' is kept"), "{why}");
    assert_eq!(names(&two.at("from")), ["a", "b"]);
}
