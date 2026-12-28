//! What counts as replaced, and that a copy or a move replaces nothing else.

use super::*;
use crate::fork_lock::Fork as _;
use std::os::unix::fs::{PermissionsExt as _, symlink};
use tempfile::TempDir;

/// `from/d` and `to`, with a file each of `from` and `to`.
fn both(from: &[&str], to: &[&str]) -> (TempDir, PathBuf, PathBuf) {
    let work = tempfile::tempdir().unwrap();
    let root = fs::canonicalize(work.path()).unwrap();
    let (src, dest) = (root.join("from/d"), root.join("to"));
    for (folder, names) in [(&src, from), (&dest, to)] {
        fs::create_dir_all(folder).unwrap();
        for name in names {
            let at = folder.join(name);
            fs::create_dir_all(at.parent().unwrap()).unwrap();
            fs::write(at, folder.file_name().unwrap().to_str().unwrap()).unwrap();
        }
    }
    (work, src, dest)
}

fn found(src: &Path, dest: &Path, moves: bool) -> May {
    let mut look = Look::new(&|| true);
    look.at(src, dest, moves).unwrap();
    look.found()
}

fn text(at: impl AsRef<Path>) -> String {
    fs::read_to_string(at).unwrap()
}

#[test]
fn only_a_file_that_would_be_written_over_counts() {
    let there = [
        "d/same",
        "d/other/in",
        "d/kept",
        "d/mine",
        "d/led",
        "d/link",
    ];
    let from = ["same", "other", "kept", "new", "led", "pipe", "folder/in"];
    let (_work, src, dest) = both(&from, &there);
    let read_only = fs::Permissions::from_mode(0o400);
    fs::set_permissions(dest.join("d/kept"), read_only).unwrap();
    fs::remove_file(dest.join("d/led")).unwrap();
    symlink("mine", dest.join("d/led")).unwrap();
    symlink("same", src.join("link")).unwrap();
    let pipe = std::process::Command::new("mkfifo")
        .arg(dest.join("d/pipe"))
        .fork_status();
    assert!(pipe.unwrap().success());
    fs::write(dest.join("d/folder"), "").unwrap();

    let may = found(&src, &dest, false);
    let mut all: Vec<_> = may.files.keys().collect();
    all.sort();
    // `led` leads to `mine`, which is what is written over.
    assert_eq!(all, [&dest.join("d/mine"), &dest.join("d/same")]);
    assert_eq!(may.count(), 2);
    assert_eq!(may.one_folder(), Some(&*dest.join("d")));
}

/// A rename onto a folder is refused, or takes the place of an empty one.
#[test]
fn a_move_on_one_disk_replaces_what_is_at_the_name_itself() {
    let (_work, src, dest) = both(&["same"], &["d/same", "same"]);
    assert!(found(&src, &dest, true).is_empty());
    let file = src.join("same");
    assert_eq!(found(&file, &dest, true).only(), Some(&*dest.join("same")));
    fs::remove_file(dest.join("same")).unwrap();
    symlink("nowhere", dest.join("same")).unwrap();
    assert_eq!(found(&file, &dest, true).count(), 1);
    assert!(found(&file, &dest, false).is_empty(), "it leads to nothing");
}

/// Another file on a disk that ignores case, which the copy skips.
#[test]
fn one_there_by_another_name_doesnt_count() {
    let (_work, src, dest) = both(&["Case"], &["d/case"]);
    assert!(found(&src, &dest, false).is_empty());
}

#[test]
fn a_look_ends_as_it_is_stopped() {
    let (_work, src, dest) = both(&["a", "b", "c"], &["d/a", "d/b", "d/c"]);
    let left = std::cell::Cell::new(2);
    let goes_on = || left.replace(left.get().max(1) - 1) > 0;
    let mut look = Look::new(&goes_on);
    assert!(look.at(&src, &dest, false).is_err());
}

fn bring(src: &Path, dest: &Path, may: May, verb: &'static str) -> Vec<Skipped> {
    let mut copies = Copies::begin(&[(src, dest)], &[], verb).unwrap().only(may);
    let by = if verb == "move" {
        super::super::move_selection_by
    } else {
        super::super::copy_selection_by
    };
    by(&[src], dest, &mut copies).unwrap();
    copies.take_skipped()
}

#[test]
fn a_file_that_may_not_be_replaced_is_skipped_and_the_rest_goes() {
    for verb in ["copy", "move"] {
        let (_work, src, dest) = both(&["f"], &["f", "changed"]);
        let file = src.join("f");
        let skipped = bring(&file, &dest, May::default(), verb);
        let (at, because) = (file.clone(), Why::Came);
        assert_eq!(skipped, [Skipped { at, because }], "{verb}");
        assert_eq!(
            (text(&file), text(dest.join("f"))),
            ("d".into(), "to".into())
        );

        let may = found(&file, &dest, verb == "move");
        fs::write(dest.join("f"), "changed since").unwrap();
        let skipped = bring(&file, &dest, may, verb);
        assert_eq!(skipped[0].because, Why::Changed, "{verb}");
        assert_eq!(text(dest.join("f")), "changed since");

        let may = found(&file, &dest, verb == "move");
        assert_eq!(bring(&file, &dest, may, verb), [], "{verb}");
        assert_eq!(text(dest.join("f")), "d");
    }
}

/// Another program makes the file, or writes it, while the bytes are on their way.
#[test]
fn what_comes_or_changes_while_a_file_is_copied_stays() {
    for there in [false, true] {
        let to: &[&str] = if there { &["f"] } else { &[] };
        let (_work, src, dest) = both(&["f"], to);
        let (file, at) = (src.join("f"), dest.join("f"));
        let may = found(&file, &dest, false);
        assert_eq!(may.count(), usize::from(there));
        super::super::halfway({
            let at = at.clone();
            move || fs::write(at, "theirs, meanwhile")
        });
        let skipped = bring(&file, &dest, may, "copy");
        let because = if there { Why::Changed } else { Why::Came };
        assert_eq!(skipped, [Skipped { at: file, because }]);
        assert_eq!(text(at), "theirs, meanwhile");
        let left = fs::read_dir(&dest).unwrap().count();
        assert_eq!(left, 1, "the copy's own folder stays");
    }
}

/// Two folders of one name out of two others: the second is skipped with all it holds.
#[test]
fn a_folder_that_is_skipped_whole_counts_nothing() {
    let (_work, src, dest) = both(&["a"], &["d/a", "d/b", "D2/x"]);
    let second = src.parent().unwrap().join("second/d");
    fs::create_dir_all(&second).unwrap();
    fs::write(second.join("b"), "").unwrap();
    let mut look = Look::new(&|| true);
    look.at(&src, &dest, false).unwrap();
    look.at(&second, &dest, false).unwrap();
    assert_eq!(look.found().only(), Some(&*dest.join("d/a")));

    let other_case = src.with_file_name("d2");
    fs::create_dir(&other_case).unwrap();
    fs::write(other_case.join("x"), "").unwrap();
    assert!(found(&other_case, &dest, false).is_empty());
}

/// Nothing is lost with it, and nothing is asked.
#[test]
fn a_link_moves_onto_one_that_is_the_same() {
    for to in ["same", "nowhere"] {
        let (_work, src, dest) = both(&["same"], &[]);
        let link = src.join("link");
        let to = src.join(to);
        for at in [&link, &dest.join("link")] {
            symlink(&to, at).unwrap();
        }
        assert!(found(&link, &dest, true).is_empty());
        assert_eq!(bring(&link, &dest, May::default(), "move"), []);
        assert!(!link.is_symlink());
        assert_eq!(fs::read_link(dest.join("link")).unwrap(), to);
    }
}

/// Another file of the same time and length was put there since.
#[test]
fn a_yes_is_for_the_file_itself() {
    let (_work, src, dest) = both(&["f"], &["f"]);
    let (file, at) = (src.join("f"), dest.join("f"));
    let may = found(&file, &dest, false);
    let time = fs::metadata(&at).unwrap().modified().unwrap();
    let other = dest.join("other");
    fs::write(&other, "ot").unwrap();
    fs::File::options()
        .write(true)
        .open(&other)
        .unwrap()
        .set_modified(time)
        .unwrap();
    fs::rename(&other, &at).unwrap();
    assert_eq!(bring(&file, &dest, may, "copy")[0].because, Why::Changed);
    assert_eq!(text(at), "ot");
}

/// Where macOS keeps attributes in a file beside it, that one stays with the file.
#[test]
fn what_is_beside_a_file_that_stays_stays_too() {
    let (_work, src, dest) = both(&["._f", "f"], &["d/._f", "d/f"]);
    let may = found(&src, &dest, false);
    assert_eq!(may.count(), 1);
    fs::write(dest.join("d/f"), "changed since").unwrap();
    assert_eq!(bring(&src, &dest, may, "copy").len(), 2);
    assert_eq!(text(dest.join("d/._f")), "to");
}
