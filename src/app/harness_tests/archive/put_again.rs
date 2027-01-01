//! A file spyc itself puts where a path was once given out is no save of the
//! member that had it: only the member meant changes (#2591). Each way there is
//! to put one, after a write that renamed `b.txt` to `old.txt`.

use super::replaced::{NAMES, entered, opened, packed};
use super::resaved::{SAVED, badge, noticed, save, text, write_back};
use super::*;
use crate::app::file_ops::FileOp;
use crate::app::graveyard_ops::GraveyardOp;
use crate::archive::index::ArchiveEntryKind;

pub(super) const NEW: &str = "a new file\n";

/// Run `check` on each format, watched or not, and with `b.txt` read or not
/// before `first` is done to the mount and written.
fn after_a_write(first: fn(&mut App, &Path), check: impl Fn(&mut App, &Path, &str)) {
    for name in NAMES {
        for watched in [false, true] {
            for read in [false, true] {
                entered(name, false, |app, archive, _| {
                    if read {
                        let _ = opened(app, archive, "b.txt");
                    }
                    first(app, archive);
                    let (wake, _woken) = std::sync::mpsc::channel();
                    if watched {
                        app.runtime.pane_wake_tx = Some(wake);
                    }
                    write_back(app);
                    let how = format!("{name}, watched {watched}, read before {read}");
                    check(app, archive, &how);
                });
            }
        }
    }
}

fn b_to_old(app: &mut App, archive: &Path) {
    rename(app, archive, "b.txt", "old.txt");
}

pub(super) fn rename(app: &mut App, archive: &Path, from: &str, to: &str) {
    let op = FileOp::Move {
        paths: vec![archive.join(from)],
        dest: archive.join(to),
    };
    settle(app, vec![Effect::FileOp(op)]);
}

pub(super) fn remove(app: &mut App, archive: &Path, member: &str) {
    let paths = vec![archive.join(member)];
    settle(app, vec![Effect::Graveyard(GraveyardOp::Archive { paths })]);
}

/// A new file `name` beside the archive.
pub(super) fn outside(archive: &Path, name: &str) -> PathBuf {
    let at = archive.with_file_name(name);
    std::fs::write(&at, NEW).unwrap();
    at
}

pub(super) fn copy_in(app: &mut App, from: PathBuf, dest: PathBuf) {
    let paths = vec![from];
    settle(app, vec![Effect::FileOp(FileOp::Copy { paths, dest })]);
}

/// What is pending, `a.txt` saved by an agent once all else is done: a watch
/// has named every file before that one.
fn pending_with_a(app: &mut App, archive: &Path, how: &str) -> String {
    let a = opened(app, archive, "a.txt");
    save(&a, SAVED, false);
    let has_a = |app: &App| {
        let mount = app.state.mounts.get(archive).expect("mounted");
        mount.journal.is_replaced("a.txt")
    };
    while !has_a(app) {
        noticed(app, archive, how);
    }
    badge(app, archive)
}

/// Each file in the archive and its text.
pub(super) fn members(app: &mut App, archive: &Path) -> Vec<(String, String)> {
    let mount = app.state.mounts.get(archive).expect("mounted");
    let index = mount.index.clone();
    let mut all: Vec<(String, String)> = (index.entries.iter())
        .filter(|entry| entry.kind != ArchiveEntryKind::Dir)
        .map(|entry| {
            let _ = opened(app, archive, &entry.inner);
            (entry.inner.clone(), text(app, archive, &entry.inner))
        })
        .collect();
    all.sort();
    all
}

/// `does` leaves `pending`, and once written the archive has `a.txt` as saved
/// and `then`. Nothing is pending after that, each member read.
fn only_what_was_meant(does: fn(&mut App, &Path), pending: &str, then: &[(&str, &str)]) {
    after_a_write(b_to_old, |app, archive, how| {
        does(app, archive);
        let said = app.flash_text().unwrap_or_default().to_string();
        assert_eq!(pending_with_a(app, archive, how), pending, "{how}: {said}");
        write_back(app);
        let mut all = vec![("a.txt", SAVED)];
        all.extend(then);
        all.sort_unstable();
        let found = members(app, archive);
        let found: Vec<(&str, &str)> = (found.iter())
            .map(|(name, text)| (name.as_str(), text.as_str()))
            .collect();
        assert_eq!(found, all, "{how}");
        app.scan_archive_edits();
        assert_eq!(badge(app, archive), "", "{how}, written and read");
    });
}

#[test]
fn a_file_copied_in_under_a_members_old_name_is_only_itself() {
    let copy: fn(&mut App, &Path) = |app, archive| {
        copy_in(app, outside(archive, "b.txt"), archive.to_path_buf());
    };
    let then = [
        ("b.txt", NEW),
        ("c.txt", "original c\n"),
        ("old.txt", "original b\n"),
    ];
    only_what_was_meant(copy, "+1 ~1", &then);
}

/// Given the old name as it is copied, not the name it had outside.
#[test]
fn a_file_copied_to_a_members_old_name_is_only_itself() {
    let copy: fn(&mut App, &Path) = |app, archive| {
        copy_in(app, outside(archive, "other.txt"), archive.join("b.txt"));
    };
    let then = [
        ("b.txt", NEW),
        ("c.txt", "original c\n"),
        ("old.txt", "original b\n"),
    ];
    only_what_was_meant(copy, "+1 ~1", &then);
}

#[test]
fn a_file_put_in_from_the_inventory_under_a_members_old_name_is_only_itself() {
    use crate::app::inventory_ops::{InventoryOp, YankSource};
    let put: fn(&mut App, &Path) = |app, archive| {
        let sources = vec![YankSource::plain(outside(archive, "b.txt"))];
        settle(app, vec![Effect::Inventory(InventoryOp::Yank { sources })]);
        let ids = app.state.inventory.items().map(|i| i.id.clone()).collect();
        let dest_dir = archive.to_path_buf();
        settle(
            app,
            vec![Effect::Inventory(InventoryOp::put(dest_dir, ids))],
        );
    };
    let then = [
        ("b.txt", NEW),
        ("c.txt", "original c\n"),
        ("old.txt", "original b\n"),
    ];
    only_what_was_meant(put, "+1 ~1", &then);
}

/// A file from outside isn't moved in: the move is refused, and nothing of it
/// is pending.
#[test]
fn a_move_into_an_archive_changes_no_member() {
    let mv: fn(&mut App, &Path) = |app, archive| {
        let paths = vec![outside(archive, "b.txt")];
        let dest = archive.to_path_buf();
        settle(app, vec![Effect::FileOp(FileOp::Move { paths, dest })]);
    };
    let then = [("c.txt", "original c\n"), ("old.txt", "original b\n")];
    only_what_was_meant(mv, "~1", &then);
}

#[test]
fn a_file_copied_over_a_renamed_member_is_only_that_members() {
    let copy: fn(&mut App, &Path) = |app, archive| {
        copy_in(app, outside(archive, "old.txt"), archive.to_path_buf());
    };
    let then = [("c.txt", "original c\n"), ("old.txt", NEW)];
    only_what_was_meant(copy, "~2", &then);
}

#[test]
fn a_member_renamed_back_is_as_it_was() {
    let back: fn(&mut App, &Path) = |app, archive| rename(app, archive, "old.txt", "b.txt");
    let then = [("b.txt", "original b\n"), ("c.txt", "original c\n")];
    only_what_was_meant(back, "~2", &then);
}

#[test]
fn another_member_given_the_old_name_is_as_it_was() {
    let other: fn(&mut App, &Path) = |app, archive| rename(app, archive, "c.txt", "b.txt");
    let then = [("b.txt", "original c\n"), ("old.txt", "original b\n")];
    only_what_was_meant(other, "~2", &then);
}

#[test]
fn two_members_that_swap_names_keep_their_text() {
    let swap: fn(&mut App, &Path) = |app, archive| {
        rename(app, archive, "old.txt", "between.txt");
        rename(app, archive, "c.txt", "old.txt");
        rename(app, archive, "between.txt", "c.txt");
    };
    let then = [("c.txt", "original b\n"), ("old.txt", "original c\n")];
    only_what_was_meant(swap, "~4", &then);
}

/// `R` takes the file out again, and so does a discard; brought in once more it
/// is itself.
#[test]
fn a_file_taken_out_and_brought_in_again_is_only_itself() {
    let again: fn(&mut App, &Path) = |app, archive| {
        copy_in(app, outside(archive, "b.txt"), archive.to_path_buf());
        remove(app, archive, "b.txt");
        app.scan_archive_edits();
        assert_eq!(badge(app, archive), "", "taken out");
        copy_in(app, outside(archive, "b.txt"), archive.to_path_buf());
        app.scan_archive_edits();
        let _ = app.cmd_archive("discard");
        app.scan_archive_edits();
        assert_eq!(badge(app, archive), "", "discarded");
        copy_in(app, outside(archive, "b.txt"), archive.to_path_buf());
    };
    let then = [
        ("b.txt", NEW),
        ("c.txt", "original c\n"),
        ("old.txt", "original b\n"),
    ];
    only_what_was_meant(again, "+1 ~1", &then);
}

/// A file brought in under the name of a member the write removed.
#[test]
fn a_file_copied_in_under_a_removed_members_name_is_itself() {
    let removed: fn(&mut App, &Path) = |app, archive| remove(app, archive, "b.txt");
    after_a_write(removed, |app, archive, how| {
        copy_in(app, outside(archive, "b.txt"), archive.to_path_buf());
        assert_eq!(pending_with_a(app, archive, how), "+1 ~1", "{how}");
        write_back(app);
        let found = members(app, archive);
        let b = found.iter().find(|(name, _)| name == "b.txt");
        assert_eq!(b.map(|(_, text)| text.as_str()), Some(NEW), "{how}");
        assert_eq!(found.len(), 3, "{how}: {found:?}");
    });
}

/// An archive inside the archive, put in under the old name of one there, is
/// entered, changed and written: that puts a file in the outer one's tree.
#[test]
fn an_archive_written_under_the_old_name_of_another_is_only_itself() {
    for name in NAMES {
        entered(name, true, |app, inner, _| {
            let outer = inner.parent().unwrap().to_path_buf();
            let _ = app.cmd_archive("unmount");
            app.state.mounts.remove(inner);
            rename(app, &outer, name, "was");
            write_back(app);
            let new = outer.with_file_name(name);
            std::fs::write(&new, packed(name, &[("a.txt", "another a\n")])).unwrap();
            copy_in(app, new, outer.clone());
            let then = crate::app::archive_ops::MaterializeThen::Mount {
                at: inner.to_path_buf(),
                then: None,
            };
            let fx = app.open_member(inner, then);
            settle(app, fx);
            let a = opened(app, inner, "a.txt");
            save(&a, SAVED, false);
            app.scan_archive_edits();
            app.state.change_dir(inner, None, None, "");
            write_back(app);
            app.scan_archive_edits();
            assert_eq!(badge(app, &outer), "+1", "{name}: {:?}", app.flash_text());
            let _ = opened(app, inner, "a.txt");
            assert_eq!(text(app, inner, "a.txt"), SAVED, "{name}: it was written");
        });
    }
}

/// On a disk that ignores case spyc's copy of `B.TXT` is found at `b.txt` too.
/// On one that doesn't, a link stands in for that.
fn found_at_both(copy: &Path, old: &Path) {
    if std::fs::symlink_metadata(old).is_err() {
        std::fs::hard_link(copy, old).unwrap();
    }
}

/// Nothing of the old name is pending, nor said to be.
fn no_save_of_b(app: &mut App, archive: &Path, pending: &str, how: &str) {
    app.scan_archive_edits();
    let said = app.flash_text().unwrap_or_default().to_string();
    assert!(
        !said.contains("won't be written to the archive"),
        "{how}: {said}"
    );
    assert_eq!(badge(app, archive), pending, "{how}: {said}");
}

#[test]
fn a_member_whose_name_changed_only_in_case_is_no_edit_when_it_is_read() {
    let upper: fn(&mut App, &Path) = |app, archive| rename(app, archive, "b.txt", "B.TXT");
    after_a_write(upper, |app, archive, how| {
        let copy = opened(app, archive, "B.TXT");
        found_at_both(&copy, &copy.with_file_name("b.txt"));
        no_save_of_b(app, archive, "", how);
    });
}

/// A program that knows it by the old name saves it there, before spyc has a copy
/// of it again or after: the disk has one file for both names.
#[test]
fn a_member_whose_name_changed_only_in_case_is_changed_by_a_save_at_the_old_one() {
    let upper: fn(&mut App, &Path) = |app, archive| {
        let _ = opened(app, archive, "b.txt");
        rename(app, archive, "b.txt", "B.TXT");
    };
    for read_again in [false, true] {
        after_a_write(upper, |app, archive, how| {
            let how = format!("{how}, read again {read_again}");
            let mount = app.state.mounts.get(archive).expect("mounted");
            let copy = mount.staging_root.join("B.TXT");
            let old = copy.with_file_name("b.txt");
            // One in a compressed tar is there from the read on.
            if read_again || copy.exists() {
                let _ = opened(app, archive, "B.TXT");
                found_at_both(&copy, &old);
                save(&old, SAVED, false);
            } else {
                save(&old, SAVED, false);
                found_at_both(&old, &copy);
            }
            noticed(app, archive, &how);
            assert_eq!(badge(app, archive), "~1", "{how}");
            assert_eq!(text(app, archive, "B.TXT"), SAVED, "{how}");
        });
    }
}

#[test]
fn a_file_copied_in_under_an_old_name_in_another_case_is_only_itself() {
    after_a_write(b_to_old, |app, archive, how| {
        // A path no program was given may hold `B.TXT`: a disk that ignores case
        // has it at both spellings then, and no one saves at the old one.
        let mount = app.state.mounts.get(archive).expect("mounted");
        let given = mount.given.contains_key(Path::new("b.txt"));
        assert!(given || !how.ends_with("read before true"), "{how}: given");
        copy_in(app, outside(archive, "B.TXT"), archive.to_path_buf());
        let mount = app.state.mounts.get(archive).expect("mounted");
        let found = mount.staging_root.join("b.txt").exists();
        assert!(!(given && found), "{how}");
        no_save_of_b(app, archive, "+1", how);
    });
}
