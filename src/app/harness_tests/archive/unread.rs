//! An extracted copy that another program saves as spyc reads its archive
//! again after a write, before that read has come to the member. The read puts
//! the archived text at the same path, so the save must be out of its way
//! first, and pending once the archive is open.

use super::kept::it_has_gone;
use super::replaced::{NAMES, OPENED, entered, opened};
use super::*;
use crate::app::archive_ops::moments::once_at;

const SAVED: &str = "saved during the read\n";

/// Before the read empties the staging tree, and once it has.
const MOMENTS: &[&str] = &["archive.held", "archive.read-back"];

/// The archive `name` is entered, `a.txt` changed and `before` done to its
/// mount; it is written, and `save` gets its staging tree at `moment` of the
/// re-read.
fn written(
    name: &str,
    nested: bool,
    before: impl FnOnce(&mut App, &Path),
    (moment, save): (&'static str, fn(&Path)),
    check: impl FnOnce(&mut App, &Path),
) {
    entered(name, nested, |app, archive, _| {
        let copy = opened(app, archive, "a.txt");
        std::fs::write(copy, "changed by an agent\n").unwrap();
        app.scan_archive_edits();
        before(app, archive);
        let tree = tree_of(app, archive);
        once_at(moment, move || {
            std::fs::create_dir_all(&tree).unwrap();
            save(&tree);
        });
        let fx = app.cmd_archive("write");
        settle(app, fx);
        check(app, archive);
    });
}

fn tree_of(app: &App, archive: &Path) -> PathBuf {
    let mount = app.state.mounts.get(archive).expect("mounted");
    mount.staging_root.clone()
}

fn save_b(tree: &Path) {
    std::fs::write(tree.join("b.txt"), SAVED).unwrap();
}

/// What a reader of `member` gets, extracted by now or not.
fn text(app: &mut App, archive: &Path, member: &str) -> String {
    let copy = opened(app, archive, member);
    std::fs::read_to_string(&copy).unwrap_or_else(|e| format!("{}: {e}", copy.display()))
}

/// `member` is all that is pending, as `badge` has it, with the save in it.
fn assert_pending(app: &mut App, archive: &Path, member: &str, badge: &str, how: &str) {
    let said = app.flash_text().unwrap_or_default().to_string();
    assert_eq!(text(app, archive, member), SAVED, "{how}: {said:?}");
    let mount = app.state.mounts.get(archive).expect("mounted");
    assert_eq!(mount.journal.counts().badge(), badge, "{how}: {said:?}");
    assert!(said.contains(member), "{how}: nothing said of it: {said:?}");
}

/// The folders of changes kept from this archive.
fn kept(archive_tree: &Path) -> Vec<PathBuf> {
    let beside = std::fs::read_dir(archive_tree.parent().unwrap()).unwrap();
    (beside.map(|e| e.unwrap().path()))
        .filter(|at| {
            let name = at.file_name().unwrap().to_string_lossy();
            name.starts_with("unwritten-")
        })
        .collect()
}

#[test]
fn a_member_saved_before_the_read_comes_to_it_is_pending() {
    for nested in [false, true] {
        for name in NAMES {
            for moment in MOMENTS {
                let how = format!("{name}, nested {nested}, {moment}");
                let nothing = |_: &mut App, _: &Path| {};
                written(name, nested, nothing, (moment, save_b), |app, archive| {
                    assert_pending(app, archive, "b.txt", "~1", &how);
                });
            }
        }
    }
}

/// The member the write took, saved again: the save is pending, and what was
/// written isn't kept as though the archive didn't have it.
#[test]
fn a_written_member_saved_before_the_read_comes_to_it_is_pending() {
    for name in NAMES {
        for moment in MOMENTS {
            let save: fn(&Path) = |tree| std::fs::write(tree.join("a.txt"), SAVED).unwrap();
            let nothing = |_: &mut App, _: &Path| {};
            written(name, false, nothing, (moment, save), |app, archive| {
                let how = format!("{name}, {moment}");
                assert_pending(app, archive, "a.txt", "~1", &how);
                assert_eq!(kept(&tree_of(app, archive)), [] as [PathBuf; 0], "{how}");
            });
        }
    }
}

/// Until the archive is open again another program knows a member's copy by
/// the name it had before the write.
#[test]
fn a_renamed_member_saved_before_the_read_comes_to_it_is_pending_under_its_new_name() {
    for name in NAMES {
        for moment in MOMENTS {
            let rename = |app: &mut App, archive: &Path| {
                let mount = app.state.mounts.get_mut(archive).unwrap();
                mount.journal.rename("b.txt", "z.txt");
            };
            written(name, false, rename, (moment, save_b), |app, archive| {
                let how = format!("{name}, {moment}");
                assert_pending(app, archive, "z.txt", "~1", &how);
            });
        }
    }
}

#[test]
fn a_removed_member_saved_before_the_read_comes_to_it_is_a_file_to_add() {
    for name in NAMES {
        for moment in MOMENTS {
            let remove = |app: &mut App, archive: &Path| {
                let mount = app.state.mounts.get_mut(archive).unwrap();
                mount.journal.delete("b.txt");
            };
            written(name, false, remove, (moment, save_b), |app, archive| {
                let how = format!("{name}, {moment}");
                assert_pending(app, archive, "b.txt", "+1", &how);
            });
        }
    }
}

/// A member saved while the write ran, and then as the archive has it: the
/// last save leaves nothing pending, and the one before it is kept.
#[test]
fn a_save_undone_before_the_read_comes_to_it_isnt_pending() {
    for name in NAMES {
        let while_written = |app: &mut App, archive: &Path| {
            let tree = tree_of(app, archive);
            crate::archive::write::once_packed(move || save_b(&tree));
        };
        let undo: fn(&Path) = |tree| std::fs::write(tree.join("b.txt"), OPENED[1].1).unwrap();
        let undone = ("archive.read-back", undo);
        written(name, false, while_written, undone, |app, archive| {
            let said = app.flash_text().unwrap_or_default().to_string();
            assert_eq!(text(app, archive, "b.txt"), OPENED[1].1, "{name}: {said:?}");
            let mount = app.state.mounts.get(archive).expect("mounted");
            assert_eq!(mount.journal.counts().badge(), "", "{name}: {said:?}");
            let kept = kept(&tree_of(app, archive));
            let [folder] = &kept[..] else {
                panic!("{name}: not one folder for the first save: {kept:?}");
            };
            let first = folder.join("files/b.txt.earlier");
            assert_eq!(std::fs::read_to_string(first).unwrap(), SAVED, "{name}");
        });
    }
}

/// An editor's own file beside a member is no change to the archive.
#[test]
fn a_file_of_no_member_saved_during_the_read_isnt_pending_and_stays() {
    for name in NAMES {
        let save: fn(&Path) = |tree| std::fs::write(tree.join(".b.txt.swp"), SAVED).unwrap();
        let nothing = |_: &mut App, _: &Path| {};
        let stray = ("archive.read-back", save);
        written(name, false, nothing, stray, |app, archive| {
            let mount = app.state.mounts.get(archive).expect("mounted");
            assert_eq!(mount.journal.counts().badge(), "", "{name}");
            let stray = mount.staging_root.join(".b.txt.swp");
            assert_eq!(std::fs::read_to_string(stray).unwrap(), SAVED, "{name}");
        });
    }
}

/// The re-read fails, and the archive is opened later: that read puts nothing
/// over the save either.
#[test]
fn a_save_made_during_a_read_that_fails_is_pending_once_the_archive_opens() {
    for name in NAMES {
        entered(name, false, |app, archive, _| {
            let copy = opened(app, archive, "a.txt");
            std::fs::write(copy, "changed by an agent\n").unwrap();
            let (tree, at) = (tree_of(app, archive), archive.to_path_buf());
            once_at("archive.read-back", move || {
                std::fs::create_dir_all(&tree).unwrap();
                save_b(&tree);
                std::fs::copy(&at, at.with_extension("was")).unwrap();
                std::fs::write(at, "no archive\n").unwrap();
            });
            let fx = app.cmd_archive("write");
            settle(app, fx);
            assert!(app.state.mounts.is_empty(), "premise: the read failed");
            std::fs::copy(archive.with_extension("was"), archive).unwrap();
            let fx = app.request_mount(archive, false);
            settle(app, fx);
            assert_eq!(text(app, archive, "b.txt"), SAVED, "{name}");
            let mount = app.state.mounts.get(archive).expect("mounted");
            assert!(mount.journal.is_replaced("b.txt"), "{name}: not pending");
        });
    }
}

/// spyc is killed at `kill_at` of the re-read, an agent having saved `b.txt` in
/// its staging tree just before: the next start keeps the save, and only that.
fn a_save_just_before_a_kill_is_kept(name: &str, how: &str, kill_at: fn(PathBuf)) {
    entered(name, false, |app, archive, _| {
        let copy = opened(app, archive, "a.txt");
        std::fs::write(copy, "changed by an agent\n").unwrap();
        kill_at(tree_of(app, archive));
        let write = app.cmd_archive("write");
        let killed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| settle(app, write)));
        assert!(killed.is_err(), "premise: {name}, {how}: it was killed");
        let archives = archive.with_file_name("state").join("archives");
        it_has_gone(&archives);
        crate::app::archive::sweep_orphan_staging();
        let left: Vec<PathBuf> = (std::fs::read_dir(&archives).unwrap())
            .map(|e| e.unwrap().path())
            .collect();
        let [kept] = &left[..] else {
            panic!("{name}, {how}: not one folder of kept changes: {left:?}");
        };
        let files = kept.join("files");
        let save = std::fs::read_to_string(files.join("b.txt")).unwrap_or_default();
        assert_eq!(save, SAVED, "{name}, {how}: the save is gone");
        assert_eq!(
            std::fs::read_dir(files).unwrap().count(),
            1,
            "{name}, {how}"
        );
    });
}

/// The folder a staging tree is in once it is moved out of its place.
fn set_aside_tree(tree: &Path) -> PathBuf {
    let own = tree.file_name().unwrap().to_string_lossy().into_owned() + ".gone-";
    let mut all = std::fs::read_dir(tree.parent().unwrap()).unwrap().flatten();
    let aside =
        all.find(|e| e.path().is_dir() && e.file_name().to_string_lossy().starts_with(&own));
    aside.expect("a tree set aside").path()
}

/// #2590: the old tree, or the one the archive was read into, is out of its
/// place, and spyc hasn't looked in it again yet.
#[test]
fn a_save_as_a_tree_is_set_aside_outlives_a_kill_just_then() {
    fn as_it_goes(tree: PathBuf) {
        once_at("archive.aside", move || {
            save_b(&set_aside_tree(&tree));
            panic!("killed");
        });
    }
    for name in NAMES {
        a_save_just_before_a_kill_is_kept(name, "the old tree", as_it_goes);
        a_save_just_before_a_kill_is_kept(name, "the new tree", |tree| {
            once_at("archive.read-back", move || as_it_goes(tree));
        });
    }
}

/// The changed copies are held, and the old tree is still in its place.
#[test]
fn a_save_before_the_old_tree_is_set_aside_outlives_a_kill_just_then() {
    for name in NAMES {
        a_save_just_before_a_kill_is_kept(name, "before it goes", |tree| {
            once_at("archive.held", move || {
                save_b(&tree);
                panic!("killed");
            });
        });
    }
}
