//! A copy into an archive that fails, or that the user takes back while it
//! runs: what it didn't bring isn't pending. The copies run on their own
//! worker; one from a FIFO waits there until it is opened, and then fails, as
//! a FIFO isn't copied.

use super::put_again::{NEW, copy_in, outside, remove, rename};
use super::replaced::{NAMES, entered, opened};
use super::resaved::{SAVED, badge, noticed, save, text, write_back};
use super::*;
use crate::app::archive::CopyIn;
use crate::app::file_ops::{FileOp, FileOutcome};
use crate::fork_lock::Fork as _;

const FIFO: &str = "fifo.txt";

/// A FIFO `name` in a folder of its own beside the archive.
fn fifo(archive: &Path, name: &str) -> PathBuf {
    let folder = archive.with_file_name("fifos");
    std::fs::create_dir_all(&folder).unwrap();
    let at = folder.join(name);
    let made = std::process::Command::new(crate::fork_lock::tool("mkfifo"))
        .arg(&at)
        .fork_status();
    assert!(made.unwrap().success(), "mkfifo");
    at
}

/// Copy `paths` into the archive on the worker, one of them the FIFO `held`,
/// and do `meanwhile` while it waits there.
fn fails(
    app: &mut App,
    archive: &Path,
    paths: Vec<PathBuf>,
    held: &Path,
    meanwhile: impl FnOnce(&mut App),
) {
    let dest = archive.to_path_buf();
    let op = Effect::FileOp(FileOp::Copy { paths, dest });
    let Some(Effect::FileOp(op)) = app.screen_archive_effect(op) else {
        panic!("not copied: {:?}", app.flash_text());
    };
    app.spawn_file_op(op);
    meanwhile(app);
    // Open for both, it waits for no reader.
    let mut both = std::fs::File::options();
    let _open = both.read(true).write(true).open(held).unwrap();
    app.runtime.file_results.wait_for_one();
    app.apply_file_outcomes();
}

fn in_staging(app: &App, archive: &Path, name: &str) -> bool {
    let mount = app.state.mounts.get(archive).expect("mounted");
    mount.staging_root.join(name).exists()
}

fn each(check: impl Fn(&mut App, &Path, &str)) {
    for name in NAMES {
        entered(name, false, |app, archive, _| check(app, archive, name));
    }
}

#[test]
fn of_several_files_those_that_arrived_are_pending() {
    each(|app, archive, how| {
        let held = fifo(archive, FIFO);
        let paths = vec![
            outside(archive, "one.txt"),
            held.clone(),
            outside(archive, "three.txt"),
        ];
        fails(app, archive, paths, &held, |_| {});
        let said = app.flash_text().unwrap_or_default();
        assert!(
            said.contains(&format!("fifo.txt and 1 more not copied into {how}")),
            "{said}"
        );
        assert_eq!(badge(app, archive), "+1", "{how}");
        assert_eq!(text(app, archive, "one.txt"), NEW, "{how}");
        let mount = app.state.mounts.get(archive).expect("mounted");
        let left = std::fs::read_dir(mount.staging_root.join(".spyc")).map(Iterator::count);
        assert_eq!(left.unwrap(), 0, "{how}");
        write_back(app);
        assert_eq!(badge(app, archive), "", "{how}");
        // The name is free again.
        copy_in(app, outside(archive, FIFO), archive.to_path_buf());
        assert_eq!(text(app, archive, FIFO), NEW, "{how}");
    });
}

/// A copy over a member that is changed, over one that isn't and over a file
/// brought in before.
#[test]
fn a_file_it_was_to_go_over_is_as_it_was() {
    each(|app, archive, how| {
        copy_in(app, outside(archive, "new.txt"), archive.to_path_buf());
        let a = opened(app, archive, "a.txt");
        save(&a, SAVED, false);
        noticed(app, archive, how);
        let _ = opened(app, archive, "b.txt");
        for (member, had) in [
            ("a.txt", SAVED),
            ("b.txt", "original b\n"),
            ("c.txt", "original c\n"),
            ("new.txt", NEW),
        ] {
            let held = fifo(archive, member);
            fails(app, archive, vec![held.clone()], &held, |_| {});
            assert_eq!(badge(app, archive), "+1 ~1", "{how}, {member}");
            let _ = opened(app, archive, member);
            assert_eq!(text(app, archive, member), had, "{how}");
        }
        app.scan_archive_edits();
        assert_eq!(badge(app, archive), "+1 ~1", "{how}");
    });
}

/// One link over a member spyc extracted, and one over a member it didn't.
#[test]
fn a_link_that_went_over_a_member_is_pending() {
    each(|app, archive, how| {
        let _ = opened(app, archive, "a.txt");
        for name in ["a.txt", "b.txt"] {
            let folder = archive.with_file_name("links");
            std::fs::create_dir_all(&folder).unwrap();
            std::os::unix::fs::symlink("nowhere", folder.join(name)).unwrap();
            let op = FileOp::Copy {
                paths: vec![folder.join(name)],
                dest: archive.to_path_buf(),
            };
            let op = app.screen_archive_effect(Effect::FileOp(op));
            let Some(Effect::FileOp(op)) = op else {
                panic!("not copied: {:?}", app.flash_text());
            };
            app.spawn_file_op(op);
            app.runtime.file_results.wait_for_one();
            app.apply_file_outcomes();
        }
        assert_eq!(badge(app, archive), "~2", "{how}: {:?}", app.flash_text());
    });
}

#[test]
fn a_change_made_while_it_ran_stays() {
    each(|app, archive, how| {
        let held = fifo(archive, "b.txt");
        fails(app, archive, vec![held.clone()], &held, |app| {
            rename(app, archive, "a.txt", "old.txt");
            remove(app, archive, "c.txt");
            let b = app.state.mounts.get(archive).unwrap().staging_root.clone();
            save(&b.join("b.txt"), SAVED, true);
        });
        assert_eq!(badge(app, archive), "~2 -1", "{how}");
        assert_eq!(text(app, archive, "b.txt"), SAVED, "{how}");
    });
}

/// It lands in the project it started in, and the archive is every project's.
#[test]
fn it_fails_while_another_project_is_in_view() {
    each(|app, archive, how| {
        let other = archive.with_file_name("other");
        std::fs::create_dir(&other).unwrap();
        let other = app.add_test_project(&other);
        let held = fifo(archive, FIFO);
        fails(app, archive, vec![held.clone()], &held, |app| {
            app.make_active(other);
        });
        assert_eq!(badge(app, archive), "", "{how}");
        let said = app.flash_text().unwrap_or_default();
        assert!(said.contains("fifo.txt not copied into"), "{how}: {said}");
    });
}

/// A copy of `k.txt` into the archive as `App::spawn_file_op` starts one, and what
/// it copies.
fn started(app: &mut App, archive: &Path) -> (CopyIn, [(PathBuf, PathBuf); 1]) {
    let from = outside(archive, "k.txt");
    let op = Effect::FileOp(FileOp::Copy {
        paths: vec![from.clone()],
        dest: archive.to_path_buf(),
    });
    assert!(app.screen_archive_effect(op).is_some(), "copied");
    let staging = &app.state.mounts.get(archive).unwrap().staging_root;
    let (dest, at) = (staging.clone(), staging.join("k.txt"));
    let copy = app.copy_in(&dest, || vec![at.clone()]).expect("in it");
    (copy, [(from, at)])
}

#[test]
fn a_file_taken_back_while_it_is_copied_doesnt_arrive() {
    let discard: fn(&mut App, &Path) = |app, _| drop(app.cmd_archive("discard"));
    let take_back: fn(&mut App, &Path) = |app, archive| remove(app, archive, "k.txt");
    for how in [discard, take_back] {
        each(|app, archive, name| {
            app.state.change_dir(archive, None, None, "cd");
            let (copy, files) = started(app, archive);
            how(app, archive);
            assert_eq!(copy.copy(&files), Ok(()), "{name}");
            drop(copy);
            app.settle_copies_in();
            assert_eq!(badge(app, archive), "", "{name}");
            assert!(!in_staging(app, archive, "k.txt"), "{name}");
        });
    }
}

#[test]
fn an_archive_closed_while_a_file_is_copied_gets_no_folder_back() {
    each(|app, archive, how| {
        let (copy, files) = started(app, archive);
        let staging = app.state.mounts.remove(archive).expect("mounted");
        std::fs::remove_dir_all(&staging).unwrap();
        assert!(copy.copy(&files).is_err(), "{how}");
        drop(copy);
        app.settle_copies_in();
        assert!(!staging.exists(), "{how}");
    });
}

#[test]
fn a_copy_whose_worker_panics_leaves_nothing_pending() {
    each(|app, archive, how| {
        let (copy, _) = started(app, archive);
        assert_eq!(badge(app, archive), "+1", "{how}");
        let worker = std::thread::spawn(move || {
            let _copy = copy;
            panic!("the copy went wrong");
        });
        assert!(worker.join().is_err());
        let stopped = FileOutcome::Stopped("the copy went wrong".to_string());
        app.runtime.file_results.land((app.state.active, stopped));
        app.apply_file_outcomes();
        assert_eq!(badge(app, archive), "", "{how}");
    });
}
