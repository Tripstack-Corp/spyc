//! A program's save of a member the archive no longer has: it is a file to add,
//! said, and no other member is touched, whatever has the member's name or its
//! path by then.

use super::put_again::{NEW, copy_in, members, outside, remove, rename};
use super::replaced::{NAMES, entered, opened};
use super::resaved::{SAVED, badge, noticed, save, save_in_a_new_folder, write_back};
use super::unsaid::each_way;
use super::*;
use crate::app::file_ops::FileOp;

const AGAIN: &str = "and saved again\n";
const B: &str = "original b\n";
const C: &str = "original c\n";

/// `setup` returns a path given out for a member and removes the member. A
/// program saves there: after a write the archive has `others` and the save as
/// `name`, and after another save and write the later text there.
fn is_added(setup: fn(&mut App, &Path) -> PathBuf, others: &[(&str, &str)], name: &str) {
    each_way(|app, archive, how| {
        let at = setup(app, archive);
        for saved in [SAVED, AGAIN] {
            save(&at, saved, false);
            noticed(app, archive, how);
            write_back(app);
            app.scan_archive_edits();
            let said = app.flash_text().unwrap_or_default().to_string();
            assert_eq!(badge(app, archive), "", "{how}: {said}");
            let found = members(app, archive);
            let found: Vec<(&str, &str)> = (found.iter())
                .map(|(name, text)| (name.as_str(), text.as_str()))
                .collect();
            let mut all = others.to_vec();
            all.push((name, saved));
            all.sort_unstable();
            assert_eq!(found, all, "{how}: {said}");
        }
    });
}

/// `a.txt` read, then removed by a write.
fn a_gone(app: &mut App, archive: &Path) -> PathBuf {
    let a = opened(app, archive, "a.txt");
    remove(app, archive, "a.txt");
    write_back(app);
    a
}

#[test]
fn a_late_save_isnt_that_of_a_member_renamed_through_its_name() {
    let setup: fn(&mut App, &Path) -> PathBuf = |app, archive| {
        let a = a_gone(app, archive);
        rename(app, archive, "b.txt", "a.txt");
        rename(app, archive, "a.txt", "y.txt");
        write_back(app);
        a
    };
    is_added(setup, &[("c.txt", C), ("y.txt", B)], "a.txt");
}

#[test]
fn a_late_save_isnt_that_of_a_member_with_its_last_name() {
    let setup: fn(&mut App, &Path) -> PathBuf = |app, archive| {
        let a = opened(app, archive, "a.txt");
        rename(app, archive, "a.txt", "n.txt");
        write_back(app);
        remove(app, archive, "n.txt");
        write_back(app);
        rename(app, archive, "c.txt", "n.txt");
        write_back(app);
        a
    };
    is_added(setup, &[("b.txt", B), ("n.txt", C)], "n-2.txt");
}

/// The path is the other member's by its name too.
#[test]
fn a_late_save_isnt_that_of_a_member_with_its_name_and_path() {
    let setup: fn(&mut App, &Path) -> PathBuf = |app, archive| {
        let a = a_gone(app, archive);
        rename(app, archive, "b.txt", "a.txt");
        write_back(app);
        a
    };
    is_added(setup, &[("a.txt", B), ("c.txt", C)], "a-2.txt");
}

/// Removed and its name given away by one write.
#[test]
fn a_late_save_isnt_that_of_a_member_given_its_name_as_it_went() {
    let setup: fn(&mut App, &Path) -> PathBuf = |app, archive| {
        let a = opened(app, archive, "a.txt");
        remove(app, archive, "a.txt");
        rename(app, archive, "b.txt", "a.txt");
        write_back(app);
        a
    };
    is_added(setup, &[("a.txt", B), ("c.txt", C)], "a-2.txt");
}

/// The renames are still pending as it is saved.
#[test]
fn a_late_save_has_a_name_of_its_own_while_another_is_renamed_through_it() {
    let setup: fn(&mut App, &Path) -> PathBuf = |app, archive| {
        let a = a_gone(app, archive);
        rename(app, archive, "b.txt", "a.txt");
        rename(app, archive, "a.txt", "y.txt");
        a
    };
    is_added(setup, &[("c.txt", C), ("y.txt", B)], "a.txt");
}

/// Its removal is still pending as it is saved.
#[test]
fn a_save_after_a_removal_isnt_that_of_a_member_given_the_name_since() {
    let setup: fn(&mut App, &Path) -> PathBuf = |app, archive| {
        let a = opened(app, archive, "a.txt");
        remove(app, archive, "a.txt");
        rename(app, archive, "b.txt", "a.txt");
        a
    };
    is_added_once_written(setup, "a-2.txt", "a.txt");
    let on: fn(&mut App, &Path) -> PathBuf = |app, archive| {
        let a = opened(app, archive, "a.txt");
        remove(app, archive, "a.txt");
        rename(app, archive, "b.txt", "a.txt");
        rename(app, archive, "a.txt", "y.txt");
        a
    };
    is_added_once_written(on, "a.txt", "y.txt");
}

/// The write removes the member, and the save is pending again after it as
/// `name`; `b` has the bytes of `b.txt`.
fn is_added_once_written(setup: fn(&mut App, &Path) -> PathBuf, name: &str, b: &str) {
    each_way(|app, archive, how| {
        let at = setup(app, archive);
        save(&at, SAVED, false);
        noticed(app, archive, how);
        write_back(app);
        let said = app.flash_text().unwrap_or_default().to_string();
        assert_eq!(badge(app, archive), "+1", "{how}: {said}");
        assert!(said.contains(name), "{how}: {said}");
        write_back(app);
        let found = members(app, archive);
        let text = |of: &str| {
            let found = found.iter().find(|(member, _)| member == of);
            found.map(|(_, text)| text.as_str())
        };
        assert_eq!(text(name), Some(SAVED), "{how}: {found:?}");
        assert_eq!(text(b), Some(B), "{how}: {found:?}");
        assert_eq!(found.len(), 3, "{how}: {found:?}");
    });
}

/// Two programs have the two paths a member had, and it goes. It is one file
/// to add.
#[test]
fn saves_at_two_paths_of_one_member_are_one_file_to_add() {
    each_way(|app, archive, how| {
        let first = opened(app, archive, "a.txt");
        rename(app, archive, "a.txt", "n.txt");
        write_back(app);
        let second = opened(app, archive, "n.txt");
        remove(app, archive, "n.txt");
        write_back(app);
        save(&first, SAVED, false);
        noticed(app, archive, how);
        save(&second, SAVED, false);
        app.scan_archive_edits();
        assert_eq!(badge(app, archive), "+1", "{how}: {:?}", app.flash_text());
        let _ = app.cmd_archive("discard");
        save(&first, AGAIN, false);
        noticed(app, archive, how);
        assert_eq!(badge(app, archive), "+1", "{how}: {:?}", app.flash_text());
    });
}

#[test]
fn a_late_save_of_a_file_brought_in_and_taken_out_is_no_members() {
    let setup: fn(&mut App, &Path) -> PathBuf = |app, archive| {
        copy_in(app, outside(archive, "k.txt"), archive.to_path_buf());
        let k = opened(app, archive, "k.txt");
        rename(app, archive, "k.txt", "m.txt");
        remove(app, archive, "m.txt");
        rename(app, archive, "a.txt", "m.txt");
        k
    };
    is_added(
        setup,
        &[("b.txt", B), ("c.txt", C), ("m.txt", "original a\n")],
        "m-2.txt",
    );
}

/// A member that is only renamed keeps the paths it had, though another has its
/// old name.
#[test]
fn a_save_at_an_old_path_is_that_members_though_another_has_the_name() {
    each_way(|app, archive, how| {
        let b = opened(app, archive, "b.txt");
        rename(app, archive, "b.txt", "old.txt");
        rename(app, archive, "c.txt", "b.txt");
        write_back(app);
        save(&b, SAVED, false);
        noticed(app, archive, how);
        assert_eq!(badge(app, archive), "~1", "{how}: {:?}", app.flash_text());
        write_back(app);
        let all = [("a.txt", "original a\n"), ("b.txt", C), ("old.txt", SAVED)];
        let all = all.map(|(name, text)| (name.to_string(), text.to_string()));
        assert_eq!(members(app, archive), all, "{how}");
    });
}

/// An editor open on a member since removed by a write.
#[test]
fn an_editors_late_save_is_no_other_members() {
    each_way(|app, archive, how| {
        let a = opened(app, archive, "a.txt");
        let copy = app.editor_file(&a).expect("a copy for the editor");
        let _ = a_gone(app, archive);
        rename(app, archive, "b.txt", "a.txt");
        write_back(app);
        for saved in [SAVED, AGAIN] {
            std::fs::write(&copy, saved).unwrap();
            noticed(app, archive, how);
            let said = app.flash_text().unwrap_or_default().to_string();
            assert_eq!(badge(app, archive), "+1", "{how}: {said}");
        }
        write_back(app);
        let all = [("a-2.txt", AGAIN), ("a.txt", B), ("c.txt", C)];
        let all = all.map(|(name, text)| (name.to_string(), text.to_string()));
        assert_eq!(members(app, archive), all, "{how}");
    });
}

/// Saved in the moment the archive is written, or read again.
#[test]
fn a_save_while_the_archive_is_written_or_read_again_is_no_other_members() {
    for name in NAMES {
        for reading in [false, true] {
            entered(name, false, |app, archive, _| {
                let how = format!("{name}, reading {reading}");
                let a = a_gone(app, archive);
                rename(app, archive, "b.txt", "a.txt");
                let saved = move || save(&a, SAVED, false);
                if reading {
                    crate::app::archive_ops::moments::once_at("archive.read-back", saved);
                } else {
                    crate::archive::write::once_packed(saved);
                }
                write_back(app);
                let said = app.flash_text().unwrap_or_default().to_string();
                assert_eq!(badge(app, archive), "+1", "{how}: {said}");
                let size = size_shown(app, "a-2.txt");
                assert_eq!(size, Some(SAVED.len() as u64), "{how}: {said}");
                write_back(app);
                let all = [("a-2.txt", SAVED), ("a.txt", B), ("c.txt", C)];
                let all = all.map(|(name, text)| (name.to_string(), text.to_string()));
                assert_eq!(members(app, archive), all, "{how}: {said}");
            });
        }
    }
}

/// The size the listing has for `name`; `None` when it has no such row.
fn size_shown(app: &App, name: &str) -> Option<u64> {
    let rows = &app.state.cur().listing.entries;
    rows.iter().find(|row| row.name == name).map(|row| row.size)
}

/// The file to add is a member like any other: listed with its size, and a program
/// that opened it at its own path saves there once it was renamed and written.
#[test]
fn a_file_a_late_save_adds_is_known_by_its_own_path_too() {
    each_way(|app, archive, how| {
        let a = a_gone(app, archive);
        rename(app, archive, "b.txt", "a.txt");
        write_back(app);
        save(&a, SAVED, false);
        noticed(app, archive, how);
        assert_eq!(
            size_shown(app, "a-2.txt"),
            Some(SAVED.len() as u64),
            "{how}"
        );
        let at = opened(app, archive, "a-2.txt");
        rename(app, archive, "a-2.txt", "z.txt");
        write_back(app);
        save(&at, AGAIN, false);
        noticed(app, archive, how);
        write_back(app);
        let all = [("a.txt", B), ("c.txt", C), ("z.txt", AGAIN)];
        let all = all.map(|(name, text)| (name.to_string(), text.to_string()));
        assert_eq!(members(app, archive), all, "{how}");
    });
}

/// `a.txt` as `notes`, written and read.
fn notes(app: &mut App, archive: &Path) -> PathBuf {
    rename(app, archive, "a.txt", "notes");
    write_back(app);
    opened(app, archive, "notes")
}

/// A folder has the name the member had, whose program still saves there.
#[test]
fn a_late_save_where_a_folder_is_now_is_the_members() {
    let into_it: fn(&mut App, &Path) -> PathBuf = |app, archive| {
        let at = notes(app, archive);
        rename(app, archive, "notes", "tmp");
        rename(app, archive, "tmp", "notes/old.txt");
        write_back(app);
        at
    };
    is_added(into_it, &[("b.txt", B), ("c.txt", C)], "notes/old.txt");
    let anothers: fn(&mut App, &Path) -> PathBuf = |app, archive| {
        let at = notes(app, archive);
        rename(app, archive, "notes", "n.txt");
        write_back(app);
        rename(app, archive, "b.txt", "notes/b.txt");
        write_back(app);
        at
    };
    is_added(anothers, &[("c.txt", C), ("notes/b.txt", B)], "n.txt");
    let gone: fn(&mut App, &Path) -> PathBuf = |app, archive| {
        let at = notes(app, archive);
        remove(app, archive, "notes");
        write_back(app);
        rename(app, archive, "b.txt", "notes/b.txt");
        write_back(app);
        at
    };
    is_added(gone, &[("c.txt", C), ("notes/b.txt", B)], "notes-2");
}

/// The same, saved in the moment the archive is written.
#[test]
fn a_save_during_a_write_where_a_folder_is_now_is_the_members() {
    for name in NAMES {
        entered(name, false, |app, archive, _| {
            let at = notes(app, archive);
            rename(app, archive, "notes", "n.txt");
            write_back(app);
            rename(app, archive, "b.txt", "notes/b.txt");
            write_back(app);
            rename(app, archive, "c.txt", "d.txt");
            crate::archive::write::once_packed(move || save(&at, SAVED, false));
            write_back(app);
            let said = app.flash_text().unwrap_or_default().to_string();
            assert_eq!(badge(app, archive), "~1", "{name}: {said}");
            write_back(app);
            let all = [("d.txt", C), ("n.txt", SAVED), ("notes/b.txt", B)];
            let all = all.map(|(name, text)| (name.to_string(), text.to_string()));
            assert_eq!(members(app, archive), all, "{name}: {said}");
        });
    }
}

/// Two files copied in at once, one over a member whose copy is not at its name:
/// the other is listed with its size, and known by its path from then on.
#[test]
fn a_file_copied_in_beside_one_over_a_member_is_known_by_its_path() {
    each_way(|app, archive, how| {
        let _ = a_gone(app, archive);
        rename(app, archive, "b.txt", "a.txt");
        write_back(app);
        let paths = ["a.txt", "k.txt"]
            .map(|file| outside(archive, file))
            .to_vec();
        let dest = archive.to_path_buf();
        settle(app, vec![Effect::FileOp(FileOp::Copy { paths, dest })]);
        let size = size_shown(app, "k.txt");
        assert_eq!(size, Some(NEW.len() as u64), "{how}");
        let k = opened(app, archive, "k.txt");
        rename(app, archive, "k.txt", "z.txt");
        write_back(app);
        save(&k, SAVED, false);
        noticed(app, archive, how);
        write_back(app);
        let all = [("a.txt", NEW), ("c.txt", C), ("z.txt", SAVED)];
        let all = all.map(|(name, text)| (name.to_string(), text.to_string()));
        assert_eq!(members(app, archive), all, "{how}");
    });
}

/// The first name after it is a member's in another case, which many disks take for
/// the same.
#[test]
fn a_late_save_gets_no_name_that_differs_from_a_members_in_case_only() {
    let setup: fn(&mut App, &Path) -> PathBuf = |app, archive| {
        let a = a_gone(app, archive);
        rename(app, archive, "b.txt", "a.txt");
        rename(app, archive, "c.txt", "A-2.TXT");
        write_back(app);
        a
    };
    is_added(setup, &[("a.txt", B), ("A-2.TXT", C)], "a-3.txt");
}

/// A member whose name and path were another's is changed like any other: read,
/// saved and copied over.
#[test]
fn a_member_with_the_name_of_one_that_went_is_changed_as_itself() {
    each_way(|app, archive, how| {
        let _ = a_gone(app, archive);
        rename(app, archive, "b.txt", "a.txt");
        write_back(app);
        let new = opened(app, archive, "a.txt");
        save_in_a_new_folder(app, archive, &new, how);
        write_back(app);
        let all = [("a.txt", SAVED), ("c.txt", C)];
        let all = all.map(|(name, text)| (name.to_string(), text.to_string()));
        assert_eq!(members(app, archive), all, "{how}");
        copy_in(app, outside(archive, "a.txt"), archive.to_path_buf());
        assert_eq!(badge(app, archive), "~1", "{how}: {:?}", app.flash_text());
        write_back(app);
        let all = [("a.txt", NEW), ("c.txt", C)];
        let all = all.map(|(name, text)| (name.to_string(), text.to_string()));
        assert_eq!(members(app, archive), all, "{how}");
        let paths = ["a.txt", "c.txt"].map(|file| outside(archive, file));
        for path in &paths {
            std::fs::write(path, AGAIN).unwrap();
        }
        let (paths, dest) = (paths.to_vec(), archive.to_path_buf());
        settle(app, vec![Effect::FileOp(FileOp::Copy { paths, dest })]);
        assert_eq!(badge(app, archive), "~2", "{how}: {:?}", app.flash_text());
        write_back(app);
        let all = [("a.txt", AGAIN), ("c.txt", AGAIN)];
        let all = all.map(|(name, text)| (name.to_string(), text.to_string()));
        assert_eq!(members(app, archive), all, "{how}");
    });
}

/// An agent asks spyc for a member by its name, and is told where its copy is.
#[test]
fn the_context_says_where_a_member_with_the_name_of_another_is() {
    entered("pkg.tar.gz", false, |app, archive, _| {
        let _ = a_gone(app, archive);
        rename(app, archive, "b.txt", "a.txt");
        write_back(app);
        let mounts = app.snapshot_context().archive_mounts;
        let apart = &mounts[0].apart;
        assert_eq!(apart.len(), 1, "{apart:?}");
        assert_eq!(apart[0].0, "a.txt");
        let at = mounts[0].staging.join(&apart[0].1);
        assert_eq!(std::fs::read_to_string(at).unwrap(), B);
    });
}
