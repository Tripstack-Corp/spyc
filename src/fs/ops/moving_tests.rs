//! A move to another disk is a copy and a removal: what goes from its source is what
//! arrived, whatever is done to the source meanwhile.

use super::{apart, halfway, move_selection_to};
use std::fs::{self, File};
use std::io;
use std::os::unix::fs::symlink;
use std::path::PathBuf;
use std::time::{Duration, SystemTime};
use tempfile::TempDir;

/// Folders `from/d` and `to`, on two disks. `d` has the files `a`, `b` and `sub/c`,
/// each holding its name and none new.
struct Two(TempDir, TempDir);

impl Two {
    fn new() -> Self {
        let near = tempfile::tempdir().unwrap();
        let two = Self(near, tempfile::tempdir_in("/dev/shm").unwrap());
        fs::create_dir_all(two.from("sub")).unwrap();
        for name in ["a", "b", "sub/c"] {
            fs::write(two.from(name), name).unwrap();
            let file = File::options().write(true).open(two.from(name)).unwrap();
            let then = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000_000);
            file.set_modified(then).unwrap();
        }
        two
    }

    fn from(&self, name: &str) -> PathBuf {
        self.0.path().join("from/d").join(name)
    }

    fn to(&self, name: &str) -> PathBuf {
        self.1.path().join("d").join(name)
    }

    fn move_it(&self) -> io::Result<()> {
        move_selection_to(&[&self.0.path().join("from/d")], self.1.path())
    }

    /// Whether `name` holds `text` at one end or the other.
    fn has(&self, name: &str, text: &str) -> bool {
        [self.from(name), self.to(name)]
            .iter()
            .any(|at| fs::read_to_string(at).is_ok_and(|held| held == text))
    }
}

#[test]
fn a_file_changed_once_it_was_copied_keeps_its_change() {
    let two = Two::new();
    let (from, to) = (two.from(""), two.to(""));
    fs::remove_dir_all(two.from("sub")).unwrap();
    // As the second is copied, the first is there. The change is as long as what
    // it replaces.
    halfway(move || {
        halfway(move || {
            let copied = ["a", "b"].into_iter().find(|name| to.join(name).exists());
            fs::write(from.join(copied.expect("one is there")), "!")
        });
        Ok(())
    });
    let moved = two.move_it();
    assert!(two.has("a", "!") || two.has("b", "!"), "{moved:?}");
    let why = moved.expect_err("one was kept").to_string();
    assert!(why.contains("changed"), "{why}");
}

#[test]
fn what_comes_as_the_source_goes_stays() {
    let two = Two::new();
    let (late, edited) = (two.from("sub/late"), two.from("a"));
    apart::meanwhile("move.arrived", move || {
        fs::write(late, "late").unwrap();
        fs::write(edited, "!").unwrap();
    });
    let moved = two.move_it();
    assert!(two.has("sub/late", "late"), "{moved:?}");
    assert!(two.has("a", "!"), "{moved:?}");
    for name in ["b", "sub/c"] {
        assert!(two.has(name, name), "{name}: {moved:?}");
    }
    assert!(moved.is_err());
}

/// One that another program removed is gone, as it was to be.
#[test]
fn what_goes_as_the_source_goes_is_no_error() {
    let two = Two::new();
    let gone = two.from("sub");
    apart::meanwhile("move.arrived", move || fs::remove_dir_all(gone).unwrap());
    two.move_it().unwrap();
    assert!(!two.from("").exists());
    assert!(two.has("sub/c", "sub/c"));
}

/// macOS gives every empty file on a FAT disk one number, as the two here have.
#[test]
fn empty_files_need_no_file_of_their_own() {
    let two = Two::new();
    fs::create_dir(two.to("")).unwrap();
    fs::write(two.1.path().join("one"), "").unwrap();
    for name in ["a", "b"] {
        fs::write(two.from(name), "").unwrap();
        symlink("../one", two.to(name)).unwrap();
    }
    two.move_it().unwrap();
    assert!(!two.from("").exists());
}
