//! The mode of a folder that a copy makes: its source's, less the umask, and never more
//! than that while the files come in.

use super::*;
use std::cell::Cell;
use std::os::unix::fs::{DirBuilderExt as _, MetadataExt as _, PermissionsExt as _};
use std::rc::Rc;
use tempfile::{TempDir, tempdir};

/// A folder `from` with `a` and `sub/b`, both folders of the mode `mode`, and `dest`.
pub(super) fn from_and_dest(mode: u32) -> (TempDir, PathBuf, PathBuf) {
    let tmp = tempdir().unwrap();
    let (from, dest) = (tmp.path().join("from"), tmp.path().join("dest"));
    fs::create_dir_all(from.join("sub")).unwrap();
    fs::create_dir(&dest).unwrap();
    for name in ["a", "sub/b"] {
        fs::write(from.join(name), name).unwrap();
    }
    for folder in ["sub", ""] {
        set_mode(&from.join(folder), mode);
    }
    (tmp, from, dest)
}

pub(super) fn mode(at: &Path) -> u32 {
    fs::symlink_metadata(at).unwrap().mode() & 0o7777
}

pub(super) fn set_mode(at: &Path, mode: u32) {
    fs::set_permissions(at, fs::Permissions::from_mode(mode)).unwrap();
}

/// What a folder made in `beside` with `mode` has: less the umask this process has.
fn less_the_umask(beside: &Path, mode_: u32) -> u32 {
    let made = beside.join("control");
    fs::DirBuilder::new().mode(mode_).create(&made).unwrap();
    let has = mode(&made);
    fs::remove_dir(&made).unwrap();
    has
}

/// `c` on a folder closed to others: so is its copy, from its first file on.
#[test]
fn a_copy_of_a_closed_folder_is_closed_from_the_start() {
    let (_tmp, from, dest) = from_and_dest(0o700);
    let to = dest.join("from");
    let during = Rc::new(Cell::new(0));
    apart::meanwhile("copy.looked", {
        let (during, to) = (Rc::clone(&during), to.clone());
        move || during.set(mode(&to))
    });
    copy_selection_to(&[&from], &dest).unwrap();
    assert_eq!((mode(&to), mode(&to.join("sub"))), (0o700, 0o700));
    assert_eq!(during.get(), 0o700, "while the files came in");
}

/// Each mode as it is, less the umask: neither wider nor tighter than `cp -R` makes it.
#[test]
fn a_copied_folder_has_its_sources_mode_less_the_umask() {
    for of in [0o700, 0o750, 0o711, 0o755, 0o777] {
        let (tmp, from, dest) = from_and_dest(of);
        copy_selection_to(&[&from], &dest).unwrap();
        let want = less_the_umask(tmp.path(), of);
        for folder in ["from", "from/sub"] {
            assert_eq!(mode(&dest.join(folder)), want, "{folder} of {of:o}");
        }
    }
}

/// One its owner can't write in takes its files first, and is as its source then.
#[test]
fn a_copy_of_a_read_only_folder_is_whole_and_read_only() {
    let (tmp, from, dest) = from_and_dest(0o555);
    let copied = copy_selection_to(&[&from], &dest);
    let to = dest.join("from");
    let modes = [mode(&to), mode(&to.join("sub"))];
    let held = ["a", "sub/b"].map(|name| fs::read_to_string(to.join(name)).ok());
    // So that the temporary folder can go.
    for folder in [&from, &from.join("sub"), &to, &to.join("sub")] {
        set_mode(folder, 0o755);
    }
    copied.unwrap();
    assert_eq!(held.map(Option::unwrap), ["a", "sub/b"]);
    assert_eq!(modes, [less_the_umask(tmp.path(), 0o755) & !0o200; 2]);
}

/// A folder that was there keeps its own mode, whichever its source has.
#[test]
fn a_folder_that_was_there_keeps_its_mode() {
    for (of, had) in [(0o700, 0o755), (0o755, 0o700), (0o500, 0o750)] {
        let (_tmp, from, dest) = from_and_dest(of);
        let to = dest.join("from");
        fs::create_dir(&to).unwrap();
        set_mode(&to, had);
        let copied = copy_selection_to(&[&from], &dest);
        let has = mode(&to);
        for folder in [&from, &from.join("sub"), &to.join("sub")] {
            set_mode(folder, 0o755);
        }
        copied.unwrap();
        assert_eq!(has, had, "{of:o} onto {had:o}");
    }
}

/// Copies that spyc goes on to change or remove stay open to it.
#[test]
fn a_copy_for_spycs_own_use_can_be_removed() {
    for unlocked in [true, false] {
        let (_tmp, from, dest) = from_and_dest(0o555);
        let to = dest.join("from");
        let copied = if unlocked {
            copy_tree_by(
                &from,
                &to,
                &mut Copies::of(&[&from], Apart::unlocked(), "copy"),
            )
        } else {
            copy_tree(&from, &to)
        };
        for folder in [&from, &from.join("sub")] {
            set_mode(folder, 0o755);
        }
        copied.unwrap();
        fs::remove_dir_all(&to).unwrap();
    }
}

/// A link that another put in the copy's place has nothing it leads to closed.
#[test]
fn what_took_the_place_of_a_copy_keeps_its_mode() {
    let (tmp, from, dest) = from_and_dest(0o555);
    let was = fs::metadata(&from).unwrap();
    for folder in [&from, &from.join("sub")] {
        set_mode(folder, 0o755);
    }
    let other = tmp.path().join("other");
    fs::create_dir(&other).unwrap();
    set_mode(&other, 0o700);
    let to = dest.join("from");
    std::os::unix::fs::symlink(&other, &to).unwrap();
    moved::close_as(&was, &to);
    assert_eq!(mode(&other), 0o700);
}
