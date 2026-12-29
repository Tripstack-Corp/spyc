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

/// The names of both are in one folder. The flush that fails is that folder's, asked for
/// `a`: the system says so once, and the next one that is asked for would go well.
#[test]
fn a_folder_that_cant_be_flushed_keeps_all_that_went_into_it() {
    let mut told = 0;
    for n in 0.. {
        let two = Two::new();
        let mut copies = both_copied(&two);
        fail_a_sync_after(Some(n));
        let steps = steps_of(|| {
            let _ = copies.finish_moves();
        });
        if fail_a_sync_after(None).is_some() {
            break;
        }
        let synced = steps.iter().filter(|step| **step == Step::DirSynced);
        // The folders of `d` are its own; the third is `to`, in which both are.
        let to_was_flushed = synced.count() == 3;
        for name in ["a", "d"] {
            let gone = !two.at("from").join(name).exists();
            assert!(
                !gone || to_was_flushed || cfg!(target_os = "linux"),
                "{n}: {name} went, and its name isn't on the disk: {steps:?}"
            );
            told += usize::from(!gone);
        }
    }
    assert!(told > 0, "premise: some flush kept something");
}

/// Two hard links of one file, and a folder: as spyc ends there, nothing has gone and all
/// is on the other disk.
#[test]
fn between_the_copies_and_the_removal_both_are_whole() {
    let two = Two::new();
    fs::remove_file(two.at("from/b")).unwrap();
    fs::hard_link(two.at("from/a"), two.at("from/b")).unwrap();
    let picks = ["a", "b", "d"].map(|name| two.at("from").join(name));
    let mut copies = Copies::of(&picks.each_ref().map(|at| &**at), Apart::default(), "move");
    for at in &picks {
        copy_to_move(at, &two.at("to").join(at.file_name().unwrap()), &mut copies).unwrap();
    }
    let (from, to) = (two.at("from"), two.at("to"));
    let (told, seen) = std::sync::mpsc::channel();
    apart::meanwhile("move.arrived", move || {
        for at in [&from, &to] {
            let held = ["a", "b", "d/c", "d/sub/e"].map(|name| fs::read_to_string(at.join(name)));
            told.send(held.map(Result::unwrap)).unwrap();
        }
    });
    copies.finish_moves().unwrap();
    let whole = ["a", "a", "d/c", "d/sub/e"].map(str::to_owned);
    assert_eq!(seen.try_iter().collect::<Vec<_>>(), [whole.clone(), whole]);
    assert_eq!(names(&two.at("from")), [""; 0]);
}

/// Their folder takes no change, so neither can go: both are on the other disk by then.
#[test]
fn a_removal_that_is_refused_says_that_the_copies_are_there() {
    use std::os::unix::fs::PermissionsExt as _;
    let two = Two::new();
    let mut copies = both_copied(&two);
    let from = two.at("from");
    fs::set_permissions(&from, fs::Permissions::from_mode(0o500)).unwrap();
    let why = copies.finish_moves();
    fs::set_permissions(&from, fs::Permissions::from_mode(0o700)).unwrap();
    let why = why.expect_err("premise: it is refused").to_string();
    assert_eq!(fs::read_to_string(two.at("from/a")).unwrap(), "a");
    assert_eq!(fs::read_to_string(two.at("to/a")).unwrap(), "a");
    for part in ["from/a", "to/a", "copied", "Permission denied", "1 more"] {
        assert!(why.contains(part), "{part}: {why}");
    }
}

/// The disk has none of them, not only the one that is named.
#[test]
fn a_disk_that_cant_be_flushed_says_how_many_stay() {
    let two = Two::new();
    let mut copies = both_copied(&two);
    let all = steps_of(|| {
        fail_a_sync_after(Some(usize::MAX));
        copies.finish_moves().unwrap();
    });
    fail_a_sync_after(None);
    let two = Two::new();
    let mut copies = both_copied(&two);
    fail_a_sync_after(Some(all.len() - 1));
    let why = copies.finish_moves().expect_err("it fails").to_string();
    assert_eq!(names(&two.at("from")), ["a", "b", "d"]);
    assert!(why.contains("from/a' is kept"), "{why}");
    assert!(why.contains("1 more"), "{why}");
}

/// The bytes that fill a batch come in the middle of a folder: it is flushed once that is
/// whole, with what came before it, and what fails after that changes nothing of it.
#[cfg(target_os = "macos")]
#[test]
fn a_batch_that_fills_within_a_folder_goes_with_all_of_it() {
    use std::os::unix::fs::PermissionsExt as _;
    let two = Two::new();
    // A file with no bytes written, which this disk clones.
    let big = fs::File::create(two.at("from/d/big")).unwrap();
    big.set_len(256 * 1024 * 1024).unwrap();
    fs::set_permissions(two.at("from/b"), fs::Permissions::from_mode(0)).unwrap();
    let picks = ["a", "d", "b"].map(|name| two.at("from").join(name));
    let mut copies = Copies::of(&picks.each_ref().map(|at| &**at), Apart::default(), "move");
    let mut left = Vec::new();
    for at in &picks {
        let to = two.at("to").join(at.file_name().unwrap());
        left.push((copy_to_move(at, &to, &mut copies).is_ok(), names(&two.at("from"))));
    }
    let named = |names: &[&str]| names.iter().map(|&name| name.to_owned()).collect::<Vec<_>>();
    let want = [
        (true, named(&["a", "b", "d"])),
        (true, named(&["b"])),
        (false, named(&["b"])),
    ];
    assert_eq!(left, want);
    assert_eq!(names(&two.at("to/d")), ["big", "c", "sub"]);
}
