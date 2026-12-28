//! A folder closed to its owner is opened for a second copy onto its copy and for its
//! removal, and keeps the folder's mode whatever comes in between. How it keeps that as
//! spyc ends is in [`super::ending_tests`].

use super::folder_mode_tests::{from_and_dest, mode, set_mode};
use super::tests::names;
use super::*;
use std::cell::Cell;
use std::rc::Rc;
use tempfile::TempDir;

/// `from` and its copy in `dest`, each with `sub`, the inner ones first.
fn all_folders(tmp: &TempDir) -> [PathBuf; 4] {
    ["from/sub", "from", "dest/from/sub", "dest/from"].map(|at| tmp.path().join(at))
}

/// So that the temporary folder can go.
fn open_up(tmp: &TempDir) {
    for folder in all_folders(tmp).iter().rev() {
        if folder.is_dir() {
            set_mode(folder, 0o755);
        }
    }
}

/// `from`, `dest` with a copy of it, and that copy. All four folders have the mode `of`,
/// and the files of `from` other text than the copy's.
fn copied_once(of: u32) -> (TempDir, PathBuf, PathBuf, PathBuf) {
    let (tmp, from, dest) = from_and_dest(0o755);
    copy_selection_to(&[&from], &dest).unwrap();
    for name in ["a", "sub/b"] {
        fs::write(from.join(name), "new").unwrap();
    }
    for folder in all_folders(&tmp) {
        set_mode(&folder, of);
    }
    let to = dest.join("from");
    (tmp, from, dest, to)
}

/// The mode that `at` has half way through the next file copied, once it is.
fn mode_during(at: &Path) -> Rc<Cell<u32>> {
    let during = Rc::new(Cell::new(0));
    halfway({
        let (during, at) = (Rc::clone(&during), at.to_path_buf());
        move || {
            during.set(mode(&at));
            Ok(())
        }
    });
    during
}

/// Copied again to where its copy is, to bring that up to date: with what has changed and
/// with what has come since.
#[test]
fn a_read_only_folder_copied_again_keeps_the_folders_mode() {
    let (tmp, from, dest, to) = copied_once(0o555);
    set_mode(&from, 0o755);
    fs::write(from.join("came"), "new").unwrap();
    set_mode(&from, 0o555);
    let copied = copy_selection_to(&[&from], &dest);
    let modes = [mode(&to), mode(&to.join("sub"))];
    let held = ["a", "sub/b", "came"].map(|name| fs::read_to_string(to.join(name)).ok());
    let there = names(&to);
    open_up(&tmp);
    copied.unwrap();
    assert_eq!(held.map(Option::unwrap), ["new"; 3]);
    assert_eq!(modes, [0o555; 2]);
    assert_eq!(there, ["a", "came", "sub"]);
}

/// Meanwhile it has what its owner lacked, and nothing else.
#[test]
fn a_folder_copied_again_is_opened_to_its_owner_alone() {
    for of in [0o500, 0o550, 0o555, 0o511] {
        let (tmp, from, dest, to) = copied_once(of);
        // The one of its two folders that a file comes into first.
        let during = [&to, &to.join("sub")].map(|at| at.clone());
        let seen = Rc::new(Cell::new([0; 2]));
        halfway({
            let seen = Rc::clone(&seen);
            move || {
                seen.set([mode(&during[0]), mode(&during[1])]);
                Ok(())
            }
        });
        let copied = copy_selection_to(&[&from], &dest);
        let has = [mode(&to), mode(&to.join("sub"))];
        open_up(&tmp);
        copied.unwrap();
        assert_eq!(seen.get()[0], of | 0o700, "{of:o}");
        assert!([of, of | 0o700].contains(&seen.get()[1]), "{of:o}");
        assert_eq!(has, [of; 2]);
    }
}

/// A second copy that fails, or whose thread panics, half way through a file.
#[test]
fn a_second_copy_that_stops_keeps_the_folders_mode() {
    for panics in [false, true] {
        let (tmp, from, dest, to) = copied_once(0o555);
        let reached = Rc::new(Cell::new(false));
        halfway({
            let reached = Rc::clone(&reached);
            move || {
                reached.set(true);
                assert!(!panics, "on purpose");
                Err(io::Error::other("on purpose"))
            }
        });
        let copy = || copy_selection_to(&[&from], &dest);
        let copied = std::panic::catch_unwind(std::panic::AssertUnwindSafe(copy));
        let modes = [mode(&to), mode(&to.join("sub"))];
        let there = names(&to);
        open_up(&tmp);
        assert!(reached.get(), "premise, panics {panics}: {copied:?}");
        assert!(!copied.is_ok_and(|copied| copied.is_ok()));
        assert_eq!(modes, [0o555; 2], "panics {panics}");
        if !panics {
            assert_eq!(there, ["a", "sub"]);
        }
    }
}

/// What another program gives it meanwhile stays, but for what the copy added.
#[test]
fn a_mode_given_during_a_second_copy_stays() {
    let (tmp, from, dest, to) = copied_once(0o555);
    halfway({
        let to = to.clone();
        move || {
            set_mode(&to, 0o700);
            Ok(())
        }
    });
    let copied = copy_selection_to(&[&from], &dest);
    let has = mode(&to);
    open_up(&tmp);
    copied.unwrap();
    assert_eq!(has, 0o500);
}

/// One that is closed though its source isn't takes nothing.
#[test]
fn a_folder_closed_on_its_own_takes_no_copy() {
    let (tmp, from, dest, to) = copied_once(0o755);
    set_mode(&to, 0o555);
    let during = mode_during(&to);
    let copied = copy_selection_to(&[&from], &dest);
    let has = mode(&to);
    let held = fs::read_to_string(to.join("a")).unwrap();
    open_up(&tmp);
    assert_eq!(copied.unwrap_err().kind(), io::ErrorKind::PermissionDenied);
    assert_eq!((has, &held[..]), (0o555, "a"));
    assert!([0, 0o555].contains(&during.get()));
}

/// `R` on a copy of a read-only folder. What a link in it leads to stays.
#[test]
fn a_read_only_folder_can_be_removed() {
    let (tmp, _, _, to) = copied_once(0o555);
    let other = tmp.path().join("other");
    fs::create_dir(&other).unwrap();
    fs::write(other.join("c"), "c").unwrap();
    set_mode(&to, 0o755);
    std::os::unix::fs::symlink(&other, to.join("link")).unwrap();
    set_mode(&to, 0o555);
    let removed = remove_tree(&to);
    let there = to.exists();
    open_up(&tmp);
    removed.unwrap();
    assert!(!there);
    assert_eq!(names(&other), ["c"]);
}

/// A folder in it can't be listed, so it can't go whole.
#[test]
fn a_removal_that_fails_keeps_the_folders_mode() {
    let (tmp, _, _, to) = copied_once(0o555);
    set_mode(&to.join("sub"), 0o311);
    let removed = remove_tree(&to);
    let modes = [mode(&to), mode(&to.join("sub"))];
    open_up(&tmp);
    assert_eq!(removed.unwrap_err().kind(), io::ErrorKind::PermissionDenied);
    assert_eq!(modes, [0o555, 0o311]);
}

/// It can't go from a folder that lets nothing go, so it keeps what it holds.
#[test]
fn a_read_only_folder_in_another_keeps_what_it_holds() {
    let (tmp, _, dest, to) = copied_once(0o555);
    set_mode(&dest, 0o555);
    let removed = remove_tree(&to);
    set_mode(&dest, 0o755);
    let (has, held) = (mode(&to), names(&to));
    open_up(&tmp);
    assert_eq!(removed.unwrap_err().kind(), io::ErrorKind::PermissionDenied);
    assert_eq!((has, held), (0o555, vec!["a".to_string(), "sub".into()]));
}
