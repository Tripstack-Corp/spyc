//! Ordinary steps in an archive that went wrong without a word: a removal
//! undone, a save dropped, a member read or written as another (#2612, #2546).

use super::put_again::{copy_in, members, outside, remove, rename};
use super::replaced::{NAMES, OPENED, entered, opened, packed};
use super::resaved::{SAVED, badge, noticed, save, save_in_a_new_folder, text, write_back};
use super::*;
use crate::app::archive_ops::MaterializeThen;
use std::os::unix::fs::{MetadataExt, PermissionsExt, chown, symlink};
use std::time::Duration;

const AGAIN: &str = "and saved again\n";

/// Run `check` on each format, its staging folder watched or not.
pub(super) fn each_way(check: impl Fn(&mut App, &Path, &str)) {
    for name in NAMES {
        for watched in [false, true] {
            entered(name, false, |app, archive, _| {
                let (wake, _woken) = std::sync::mpsc::channel();
                if watched {
                    watch(app, archive, wake);
                }
                check(app, archive, &format!("{name}, watched {watched}"));
            });
        }
    }
}

/// Watch `archive`'s staging folder, as the loop does from the mount on.
fn watch(app: &mut App, archive: &Path, wake: std::sync::mpsc::Sender<crate::app::Message>) {
    app.runtime.pane_wake_tx = Some(wake.clone());
    let root = &app.state.mounts.get(archive).expect("mounted").staging_root;
    let watch = crate::app::archive::StagingWatch::start(root, wake).expect("a watch");
    let watches = &mut app.runtime.staging_watches;
    watches.insert(archive.to_path_buf(), watch);
}

/// The names in the archive on disk, by the mount that read it again.
fn names(app: &App, archive: &Path) -> Vec<String> {
    let mount = app.state.mounts.get(archive).expect("mounted");
    let mut names: Vec<String> = (mount.index.entries.iter())
        .map(|entry| entry.inner.clone())
        .collect();
    names.sort();
    names
}

fn changed(app: &mut App, archive: &Path, member: &str, how: &str) {
    let at = opened(app, archive, member);
    save(&at, SAVED, false);
    noticed(app, archive, how);
}

// ── after a discard ──────────────────────────────────────────────────────────

#[test]
fn a_member_removed_after_a_discard_stays_removed() {
    each_way(|app, archive, how| {
        changed(app, archive, "a.txt", how);
        changed(app, archive, "b.txt", how);
        let _ = app.cmd_archive("discard");
        remove(app, archive, "a.txt");
        write_back(app);
        app.scan_archive_edits();
        let said = app.flash_text().unwrap_or_default().to_string();
        assert_eq!(badge(app, archive), "", "{how}: {said}");
        assert_eq!(names(app, archive), ["b.txt", "c.txt"], "{how}: {said}");
        let _ = opened(app, archive, "b.txt");
        assert_eq!(text(app, archive, "b.txt"), "original b\n", "{how}");
    });
}

#[test]
fn a_member_opens_as_the_archive_has_it_once_its_change_is_discarded() {
    each_way(|app, archive, how| {
        changed(app, archive, "b.txt", how);
        let _ = app.cmd_archive("discard");
        let b = opened(app, archive, "b.txt");
        let said = app.flash_text().unwrap_or_default().to_string();
        assert_eq!(text(app, archive, "b.txt"), "original b\n", "{how}: {said}");
        app.scan_archive_edits();
        assert_eq!(
            badge(app, archive),
            "",
            "{how}: read, and taken for a change"
        );
        save(&b, AGAIN, false);
        noticed(app, archive, how);
        assert_eq!(badge(app, archive), "~1", "{how}");
    });
}

// ── a save after `R` ─────────────────────────────────────────────────────────

/// As `a_member_saved_between_its_removal_and_the_write_is_a_file_to_add`, the
/// member having a change pending before its `R` too. That one goes with it.
#[test]
fn a_changed_member_saved_again_after_its_removal_is_a_file_to_add() {
    each_way(|app, archive, how| {
        changed(app, archive, "b.txt", how);
        let b = opened(app, archive, "b.txt");
        remove(app, archive, "b.txt");
        app.scan_archive_edits();
        save(&b, AGAIN, false);
        noticed(app, archive, how);
        write_back(app);
        let said = app.flash_text().unwrap_or_default().to_string();
        assert_eq!(badge(app, archive), "+1", "{how}: {said}");
        assert_eq!(text(app, archive, "b.txt"), AGAIN, "{how}");
        assert!(said.contains("b.txt"), "{how}: nothing said: {said}");
    });
}

#[test]
fn a_member_an_editor_saves_again_after_its_removal_is_a_file_to_add() {
    each_way(|app, archive, how| {
        let b = opened(app, archive, "b.txt");
        let copy = app.editor_file(&b).expect("a copy for the editor");
        std::fs::write(&copy, SAVED).unwrap();
        noticed(app, archive, how);
        remove(app, archive, "b.txt");
        std::fs::write(&copy, AGAIN).unwrap();
        noticed(app, archive, how);
        write_back(app);
        let said = app.flash_text().unwrap_or_default().to_string();
        assert_eq!(badge(app, archive), "+1", "{how}: {said}");
        assert_eq!(text(app, archive, "b.txt"), AGAIN, "{how}");
    });
}

/// The change goes with its member, and a discard brings back what the archive
/// has.
#[test]
fn a_changed_member_that_is_removed_goes_with_its_change() {
    for discarded in [false, true] {
        each_way(|app, archive, how| {
            changed(app, archive, "b.txt", how);
            remove(app, archive, "b.txt");
            app.scan_archive_edits();
            if discarded {
                let _ = app.cmd_archive("discard");
                let _ = opened(app, archive, "b.txt");
                assert_eq!(text(app, archive, "b.txt"), "original b\n", "{how}");
            } else {
                write_back(app);
                assert_eq!(names(app, archive), ["a.txt", "c.txt"], "{how}");
            }
            app.scan_archive_edits();
            assert_eq!(badge(app, archive), "", "{how}, discarded {discarded}");
        });
    }
}

// ── a name another member had ────────────────────────────────────────────────

/// A file brought in under the name a rename gave a member since removed.
#[test]
fn a_file_copied_in_under_a_removed_members_new_name_is_read_and_removed_as_itself() {
    each_way(|app, archive, how| {
        rename(app, archive, "b.txt", "d.txt");
        remove(app, archive, "d.txt");
        let new = outside(archive, "d.txt");
        let own = std::fs::read_to_string(&new).unwrap();
        copy_in(app, new, archive.to_path_buf());
        let d = opened(app, archive, "d.txt");
        assert_eq!(std::fs::read_to_string(&d).unwrap(), own, "{how}: read");
        remove(app, archive, "d.txt");
        write_back(app);
        assert_eq!(names(app, archive), ["a.txt", "c.txt"], "{how}: removed");
    });
}

/// `c.txt` is renamed and `b.txt` given its name: a save to the first is a change
/// to it, not to the member that has its name now.
#[test]
fn a_save_to_a_member_whose_old_name_another_has_now_is_its_own() {
    each_way(|app, archive, how| {
        rename(app, archive, "c.txt", "x.txt");
        rename(app, archive, "b.txt", "c.txt");
        changed(app, archive, "x.txt", how);
        write_back(app);
        let said = app.flash_text().unwrap_or_default().to_string();
        assert_eq!(badge(app, archive), "", "{how}: {said}");
        for (member, own) in [("x.txt", SAVED), ("c.txt", "original b\n")] {
            let _ = opened(app, archive, member);
            assert_eq!(text(app, archive, member), own, "{how}: {member}: {said}");
        }
    });
}

/// The same with an editor's copy.
#[test]
fn an_editors_save_to_a_member_whose_old_name_another_has_now_is_its_own() {
    each_way(|app, archive, how| {
        rename(app, archive, "c.txt", "x.txt");
        rename(app, archive, "b.txt", "c.txt");
        let x = opened(app, archive, "x.txt");
        let copy = app.editor_file(&x).expect("a copy for the editor");
        std::fs::write(&copy, SAVED).unwrap();
        noticed(app, archive, how);
        write_back(app);
        let said = app.flash_text().unwrap_or_default().to_string();
        assert_eq!(badge(app, archive), "", "{how}: {said}");
        let _ = opened(app, archive, "x.txt");
        assert_eq!(text(app, archive, "x.txt"), SAVED, "{how}: {said}");
    });
}

// ── where the archive is ─────────────────────────────────────────────────────

/// Writing an archive inside another changes a file in that one's folder, which
/// the watch names while the inner one is still open.
#[test]
fn a_write_of_an_archive_inside_a_watched_one_is_a_change_to_that_one() {
    for name in NAMES {
        entered(name, true, |app, inner, _| {
            let outer = inner.parent().unwrap().to_path_buf();
            let (wake, woken) = std::sync::mpsc::channel();
            watch(app, &outer, wake);
            let a = opened(app, inner, "a.txt");
            save(&a, SAVED, false);
            app.scan_archive_edits();
            app.state.change_dir(inner, None, None, "");
            for effect in app.cmd_archive("write") {
                let Effect::Archive(op) = effect else {
                    continue;
                };
                let written = run_archive_op(op);
                // Each wake of the watch, before the write's own.
                while (woken.recv_timeout(Duration::from_millis(300))).is_ok() {
                    app.settle_archive_edits();
                }
                app.file_archive_outcome(written);
                let (_, more) = app.apply_archive_outcomes();
                settle(app, more);
            }
            app.scan_archive_edits();
            // The watch may name it later still, and spyc settles that wake too.
            let mut late = crate::patience::Patience::new("the watch to name the write");
            while badge(app, &outer) != "~1" {
                late.tick(|| format!("{name}: {:?}", app.flash_text()));
                if woken.try_recv().is_ok() {
                    app.settle_archive_edits();
                } else {
                    std::thread::sleep(Duration::from_millis(10));
                }
            }
            assert_eq!(badge(app, &outer), "~1", "{name}: {:?}", app.flash_text());
        });
    }
}

/// The archive is entered by a link to it.
#[test]
fn an_archive_opened_by_a_link_is_written_where_it_is() {
    for name in NAMES {
        entered(name, false, |app, archive, _| {
            let folder = archive.with_file_name("elsewhere");
            std::fs::create_dir(&folder).unwrap();
            let real = folder.join("the-archive");
            std::fs::rename(archive, &real).unwrap();
            symlink("elsewhere/the-archive", archive).unwrap();
            changed(app, archive, "a.txt", name);
            write_back(app);
            let said = app.flash_text().unwrap_or_default().to_string();
            let link = std::fs::symlink_metadata(archive).unwrap();
            assert!(link.is_symlink(), "{name}: the link is gone: {said}");
            assert!(
                std::fs::read(&real).unwrap() != packed(name, OPENED),
                "{name}: the archive is as it was: {said}"
            );
            let _ = opened(app, archive, "a.txt");
            assert_eq!(text(app, archive, "a.txt"), SAVED, "{name}: {said}");
            assert_eq!(badge(app, archive), "", "{name}: {said}");
            let left = std::fs::read_dir(&folder).unwrap().count();
            assert_eq!(left, 1, "{name}: something is left beside it");
        });
    }
}

/// The link leads to another, by way of a second folder: each stays one.
#[test]
fn an_archive_opened_by_a_link_to_a_link_is_written_where_it_is() {
    for name in NAMES {
        entered(name, false, |app, archive, _| {
            let [one, two] = ["one", "two"].map(|folder| archive.with_file_name(folder));
            std::fs::create_dir(&one).unwrap();
            std::fs::create_dir(&two).unwrap();
            let real = two.join("the-archive");
            std::fs::rename(archive, &real).unwrap();
            symlink("../two/the-archive", one.join("a-link")).unwrap();
            symlink("one/a-link", archive).unwrap();
            changed(app, archive, "a.txt", name);
            write_back(app);
            let said = app.flash_text().unwrap_or_default().to_string();
            for link in [archive, &one.join("a-link")] {
                let found = std::fs::symlink_metadata(link).unwrap();
                assert!(
                    found.is_symlink(),
                    "{name}: {} is gone: {said}",
                    link.display()
                );
            }
            assert!(
                std::fs::read(&real).unwrap() != packed(name, OPENED),
                "{name}: the archive is as it was: {said}"
            );
            let _ = opened(app, archive, "a.txt");
            assert_eq!(text(app, archive, "a.txt"), SAVED, "{name}: {said}");
        });
    }
}

/// Enter `at`, an archive in the one `app` has open.
fn enter(app: &mut App, at: &Path) {
    let then = MaterializeThen::Mount {
        at: at.to_path_buf(),
        then: None,
    };
    let fx = app.open_member(at, then);
    settle(app, fx);
    app.state.change_dir(at, None, None, "");
}

/// A link to an archive is copied into another: what is written in there is
/// that archive's, not the file the link leads to.
#[test]
fn an_archive_copied_in_as_a_link_is_written_there_and_not_where_it_leads() {
    for name in NAMES {
        for inner in NAMES {
            entered(name, false, |app, archive, _| {
                let how = format!("{inner} in {name}");
                let real = archive.with_file_name(format!("outside-{inner}"));
                std::fs::write(&real, packed(inner, OPENED)).unwrap();
                let link = archive.with_file_name(format!("linked-{inner}"));
                symlink(&real, &link).unwrap();
                copy_in(app, link, archive.to_path_buf());
                let at = archive.join(format!("linked-{inner}"));
                enter(app, &at);
                let a = opened(app, &at, "a.txt");
                save(&a, SAVED, false);
                app.scan_archive_edits();
                write_back(app);
                let said = app.flash_text().unwrap_or_default().to_string();
                assert!(
                    std::fs::read(&real).unwrap() == packed(inner, OPENED),
                    "{how}: the file outside was written: {said}"
                );
                assert_eq!(badge(app, &at), "", "{how}: {said}");
                app.state.change_dir(archive, None, None, "");
                let _ = app.state.mounts.remove(&at);
                write_back(app);
                enter(app, &at);
                let _ = opened(app, &at, "a.txt");
                assert_eq!(text(app, &at, "a.txt"), SAVED, "{how}: {said}");
            });
        }
    }
}

/// `archive` moved to another name, and a link to it left in its place: where it
/// is now.
fn behind_a_link(archive: &Path) -> PathBuf {
    let real = archive.with_file_name("the-archive");
    std::fs::rename(archive, &real).unwrap();
    symlink("the-archive", archive).unwrap();
    real
}

/// Save `text` as `a.txt` of `archive`, where the user is, and write that.
fn saved_and_written(app: &mut App, archive: &Path, text: &str, how: &str) {
    let a = opened(app, archive, "a.txt");
    save(&a, text, false);
    app.scan_archive_edits();
    assert_eq!(badge(app, archive), "~1", "{how}: premise: a change");
    write_back(app);
    let said = app.flash_text().unwrap_or_default().to_string();
    assert_eq!(badge(app, archive), "", "{how}: {said}");
}

/// A write went to `real`, which had `was`, and `link` still leads there.
fn went_through(link: &Path, real: &Path, was: &[u8], how: &str) {
    let found = std::fs::symlink_metadata(link).unwrap();
    assert!(found.is_symlink(), "{how}: the link is gone");
    let now = std::fs::read(real).unwrap();
    assert!(now != was, "{how}: the archive it leads to is as it was");
}

/// The mount is read again after each write, and the next one still goes where
/// the link leads.
#[test]
fn an_archive_opened_by_a_link_is_written_where_it_is_each_time() {
    for name in NAMES {
        entered(name, false, |app, archive, _| {
            let real = behind_a_link(archive);
            for n in 1..=3 {
                let how = format!("{name}, write {n}");
                let was = std::fs::read(&real).unwrap();
                saved_and_written(app, archive, &SAVED.repeat(n), &how);
                went_through(archive, &real, &was, &how);
            }
            let fx = app.cmd_archive("unmount");
            settle(app, fx);
            assert!(app.state.mounts.get(archive).is_none(), "{name}");
            let fx = app.request_mount(archive, false);
            settle(app, fx);
            let _ = opened(app, archive, "a.txt");
            assert_eq!(text(app, archive, "a.txt"), SAVED.repeat(3), "{name}");
        });
    }
}

/// The same for the archive around another, that one a file in it or copied in as
/// a link, whose own file stays as it was.
#[test]
fn an_archive_inside_one_opened_by_a_link_is_written_there_each_time() {
    let pairs = NAMES
        .iter()
        .flat_map(|name| NAMES.iter().map(move |inner| (name, inner)));
    for (name, inner) in pairs {
        for as_link in [false, true] {
            entered(name, false, |app, archive, _| {
                let real = behind_a_link(archive);
                let new = archive.with_file_name(format!("new-{inner}"));
                let outside = archive.with_file_name(format!("outside-{inner}"));
                std::fs::write(&outside, packed(inner, OPENED)).unwrap();
                if as_link {
                    symlink(&outside, &new).unwrap();
                } else {
                    std::fs::copy(&outside, &new).unwrap();
                }
                copy_in(app, new, archive.to_path_buf());
                let at = archive.join(format!("new-{inner}"));
                for n in 1..=3 {
                    let how = format!("{inner} in {name}, a link {as_link}, write {n}");
                    let was = std::fs::read(&real).unwrap();
                    enter(app, &at);
                    for text in [SAVED.repeat(2 * n), AGAIN.repeat(n)] {
                        saved_and_written(app, &at, &text, &how);
                    }
                    app.state.change_dir(archive, None, None, "");
                    let _ = app.state.mounts.remove(&at);
                    write_back(app);
                    went_through(archive, &real, &was, &how);
                    enter(app, &at);
                    let _ = opened(app, &at, "a.txt");
                    assert_eq!(text(app, &at, "a.txt"), AGAIN.repeat(n), "{how}");
                    app.state.change_dir(archive, None, None, "");
                    let _ = app.state.mounts.remove(&at);
                    assert!(
                        std::fs::read(&outside).unwrap() == packed(inner, OPENED),
                        "{how}: the file outside was written"
                    );
                }
            });
        }
    }
}

/// Whoever could read or change the archive before a write still can.
#[test]
fn a_write_keeps_the_archives_mode() {
    for name in NAMES {
        for linked in [false, true] {
            for mode in [0o644, 0o664, 0o600, 0o640, 0o444, 0o755] {
                entered(name, false, |app, archive, _| {
                    let mut real = archive.to_path_buf();
                    if linked {
                        real = archive.with_file_name("the-archive");
                        std::fs::rename(archive, &real).unwrap();
                        symlink("the-archive", archive).unwrap();
                    }
                    let given = std::fs::Permissions::from_mode(mode);
                    std::fs::set_permissions(&real, given).unwrap();
                    changed(app, archive, "a.txt", name);
                    write_back(app);
                    let now = real.metadata().unwrap().mode() & 0o7777;
                    let said = app.flash_text().unwrap_or_default().to_string();
                    assert_eq!(badge(app, archive), "", "{name}: {said}");
                    assert_eq!(now, mode, "{name}, linked {linked}: {now:o} for {mode:o}");
                });
            }
        }
    }
}

/// The same for the group it is of, and for the owner where that is allowed: an
/// administrator may give a file to anyone, and others one of their groups.
#[test]
fn a_write_keeps_the_archives_owner_and_group() {
    entered("pkg.zip", false, |app, archive, _| {
        let own = archive.metadata().unwrap().gid();
        let groups = rustix::process::getgroups().unwrap_or_default();
        let given = chown(archive, Some(4242), Some(4243)).is_ok()
            || (groups.iter().map(|group| group.as_raw()))
                .any(|group| group != own && chown(archive, None, Some(group)).is_ok());
        if !given {
            return;
        }
        let was = archive.metadata().unwrap();
        changed(app, archive, "a.txt", "pkg.zip");
        write_back(app);
        let now = archive.metadata().unwrap();
        assert_ne!(now.ino(), was.ino(), "premise: another file");
        assert_eq!((now.uid(), now.gid()), (was.uid(), was.gid()));
    });
}

/// An archive in another one is a member with a mode too.
#[test]
fn a_write_of_an_archive_inside_another_keeps_the_mode_it_has_there() {
    for name in NAMES {
        entered(name, false, |app, archive, _| {
            let new = archive.with_file_name("new.zip");
            std::fs::write(&new, packed("pkg.zip", OPENED)).unwrap();
            std::fs::set_permissions(&new, std::fs::Permissions::from_mode(0o644)).unwrap();
            copy_in(app, new, archive.to_path_buf());
            let at = archive.join("new.zip");
            enter(app, &at);
            let a = opened(app, &at, "a.txt");
            save(&a, SAVED, false);
            app.scan_archive_edits();
            write_back(app);
            app.state.change_dir(archive, None, None, "");
            let _ = app.state.mounts.remove(&at);
            write_back(app);
            let mount = app.state.mounts.get(archive).expect("mounted");
            let mode = mount.index.get("new.zip").expect("a member").mode;
            assert_eq!(mode.map(|mode| mode & 0o777), Some(0o644), "{name}");
        });
    }
}

// ── a file brought in and taken out ──────────────────────────────────────────

/// A member is renamed through the name the file came in under, once that was
/// renamed on.
#[test]
fn a_file_taken_out_again_takes_no_members_rename_with_it() {
    each_way(|app, archive, how| {
        copy_in(app, outside(archive, "k.txt"), archive.to_path_buf());
        rename(app, archive, "k.txt", "m.txt");
        rename(app, archive, "a.txt", "k.txt");
        rename(app, archive, "k.txt", "y.txt");
        remove(app, archive, "m.txt");
        assert_eq!(
            names_shown(app, archive),
            ["b.txt", "c.txt", "y.txt"],
            "{how}"
        );
        write_back(app);
        let all = [("b.txt", "b"), ("c.txt", "c"), ("y.txt", "a")];
        let all = all.map(|(name, own)| (name.to_string(), format!("original {own}\n")));
        assert_eq!(members(app, archive), all, "{how}");
    });
}

/// Each member of `archive` by the name it is to have.
fn names_shown(app: &App, archive: &Path) -> Vec<String> {
    let mount = app.state.mounts.get(archive).expect("mounted");
    let all = mount.index.entries.iter().map(|entry| entry.inner.as_str());
    let all = all.chain(mount.journal.additions());
    let mut names: Vec<String> = all.map(|inner| mount.journal.effective(inner)).collect();
    names.sort();
    names
}

/// A change to a member goes with the folder it is in: nobody saved it since.
#[test]
fn a_changed_member_goes_with_its_folder_when_that_is_removed() {
    each_way(|app, archive, how| {
        rename(app, archive, "a.txt", "d/a.txt");
        write_back(app);
        let at = opened(app, archive, "d/a.txt");
        save_in_a_new_folder(app, archive, &at, how);
        remove(app, archive, "d");
        app.scan_archive_edits();
        write_back(app);
        let said = app.flash_text().unwrap_or_default().to_string();
        assert_eq!(names(app, archive), ["b.txt", "c.txt"], "{how}: {said}");
        app.scan_archive_edits();
        assert_eq!(badge(app, archive), "", "{how}: {said}");
    });
}
