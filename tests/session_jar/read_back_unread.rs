//! An agent saves a member's extracted copy while spyc reads its archive again
//! after `:archive write`, before that read has come to the member. The read
//! puts what the archive has at the same path: the save must not be under it.

use super::archives::{archives, files_named};
use super::read_back::{LATER, a_next_start, kept_folders, says_or_ends};
use super::read_back_saves::{
    LATEST, NAME, ZIP, copies_of_b, emptied_tree, extracted, listed, open_again, written,
};
use super::*;

/// spyc stops as a write has landed on its worker, and as the re-read is
/// about to start.
const POINTS: &str = "archive.written,archive.read-back";

/// How an agent saves a file.
#[derive(Clone, Copy)]
enum Save {
    InPlace,
    /// Another file, moved over it.
    ByRename,
}

/// A spyc about to read the archive `name` again, `b.txt` saved in its emptied
/// staging tree. It goes on once the gate is dropped.
fn saved_early(dirs: &Dirs, name: &str, how: Save) -> (Attached, spyc_jar::pause::Gate) {
    let mut a = None;
    let (spyc, pauses) = written(dirs, name, POINTS, || a = extracted(dirs, "a.txt"));
    let held = held_at(pauses.join("archive.read-back"));
    let at = emptied_tree(dirs, a).join("b.txt");
    match how {
        Save::InPlace => std::fs::write(at, LATEST).unwrap(),
        Save::ByRename => {
            let new = at.with_file_name("b.txt.tmp");
            std::fs::write(&new, LATEST).unwrap();
            std::fs::rename(new, at).unwrap();
        }
    }
    (spyc, held)
}

fn the_save_is_pending(dirs: &Dirs) {
    let now = extracted(dirs, "b.txt").map(|at| std::fs::read_to_string(at).unwrap());
    assert_eq!(now.as_deref(), Some(LATEST), "the save is gone");
    let list = listed(dirs);
    assert!(list.contains("changed b.txt\n"), "not pending: {list}");
    assert_eq!(
        copies_of_b(&archives(dirs), LATEST),
        1,
        "it is there more than once"
    );
}

fn a_save_before_the_read_comes_to_it_is_pending(name: &str, how: Save) {
    let dirs = Dirs::new();
    let (mut spyc, held) = saved_early(&dirs, name, how);
    assert!(
        says_or_ends(&mut spyc, b":q\r", LATER),
        ":q asked nothing"
    );
    spyc.type_keys(b"n");
    open_again(&dirs, held);
    the_save_is_pending(&dirs);
    spyc.type_keys(b":q\ry");
    let _ = spyc.exit();
}

#[test]
fn a_save_before_the_read_of_a_tar_gz_comes_to_it_is_pending() {
    a_save_before_the_read_comes_to_it_is_pending(NAME, Save::InPlace);
}

#[test]
fn a_save_by_rename_before_the_read_of_a_tar_gz_comes_to_it_is_pending() {
    a_save_before_the_read_comes_to_it_is_pending(NAME, Save::ByRename);
}

#[test]
fn a_save_before_the_read_of_a_tar_zst_comes_to_it_is_pending() {
    a_save_before_the_read_comes_to_it_is_pending("pkg.tar.zst", Save::InPlace);
}

#[test]
fn a_save_before_the_read_of_a_tar_comes_to_it_is_pending() {
    a_save_before_the_read_comes_to_it_is_pending("pkg.tar", Save::InPlace);
}

#[test]
fn a_save_before_the_read_of_a_zip_comes_to_it_is_pending() {
    a_save_before_the_read_comes_to_it_is_pending(ZIP, Save::InPlace);
}

/// The next spyc keeps the save, and only that.
#[test]
fn a_spyc_killed_before_the_read_comes_to_a_save_leaves_it_to_the_next() {
    for name in [NAME, ZIP] {
        let dirs = Dirs::new();
        let (mut spyc, held) = saved_early(&dirs, name, Save::InPlace);
        send_signal(
            spyc.child.process_id().expect("its pid"),
            rustix::process::Signal::KILL,
        );
        let _ = spyc.exit();
        drop(held);
        let said = a_next_start(&dirs);
        let kept = kept_folders(&dirs);
        let [folder] = &kept[..] else {
            panic!("{name}: not one folder of kept changes: {kept:?}");
        };
        assert_eq!(copies_of_b(folder, LATEST), 1, "{name}: the save is gone");
        assert!(
            files_named(folder, "a.txt").is_empty(),
            "{name}: what the archive has is kept as unwritten"
        );
        assert!(said.contains("unwritten changes"), "it doesn't say so");
    }
}

/// The agent saves after spyc has held the changed copies aside, and before it
/// has emptied the tree they were in.
#[test]
fn a_save_as_the_old_copies_go_is_pending() {
    let dirs = Dirs::new();
    let points = "archive.written,archive.held";
    let (mut spyc, pauses) = written(&dirs, NAME, points, || {});
    let held = held_at(pauses.join("archive.held"));
    let at = extracted(&dirs, "b.txt").expect("the old copy");
    std::fs::write(at, LATEST).unwrap();
    open_again(&dirs, held);
    the_save_is_pending(&dirs);
    spyc.type_keys(b":q\ry");
    let _ = spyc.exit();
}
